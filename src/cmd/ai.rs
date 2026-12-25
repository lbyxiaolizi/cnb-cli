//! `cnb ai` — repository-aware AI chat completions (with Knowledge Base RAG)
//! and build pipeline AI usage/cost auditing.
//!
//! Endpoints:
//! * `GET  /{repo}/-/knowledge/base/query`                  — retrieve repo docs/context
//! * `POST /{repo}/-/ai/chat/completions`                   — OpenAI-compatible chat completion
//! * `GET  /{repo}/-/build/status/{sn}`                     — discover pipeline IDs for a build
//! * `GET  /{repo}/-/build/logs/ai-audit/{sn}/{pipelineId}` — per-model token & credit audit

use std::collections::BTreeMap;
use std::env;

use clap::{Args, Subcommand};
use comfy_table::{Cell, Table};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::model::BuildStatus;
use crate::cli::OutputArgs;
use crate::cmd::run::{self, BUILD_SN_ENV, PipelineStatus};
use crate::cmd::util;
use crate::config::Config;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output;
use crate::repo::RepoRef;

#[derive(Debug, Clone, Args)]
pub struct AiArgs {
    #[command(subcommand)]
    pub command: AiCommand,
}

#[derive(Debug, Clone, Subcommand)]
pub enum AiCommand {
    /// Send a chat prompt to CNB AI, optionally grounded in the repository knowledge base
    #[command(visible_alias = "ask")]
    Chat(AiChatArgs),

    /// Display AI model token consumption and credit usage for a pipeline build
    #[command(visible_alias = "usage")]
    Audit(AiAuditArgs),
}

#[derive(Debug, Clone, Args)]
pub struct AiChatArgs {
    /// Prompt text to send (reads from `--prompt-file` or piped stdin when omitted)
    #[arg(value_name = "PROMPT")]
    pub prompt: Option<String>,

    /// Read the prompt from a file (`-` for stdin)
    #[arg(short = 'f', long, value_name = "FILE")]
    pub prompt_file: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// AI model identifier to request
    #[arg(short = 'm', long, value_name = "MODEL")]
    pub model: Option<String>,

    /// System prompt prepended to the conversation
    #[arg(short = 's', long, value_name = "TEXT")]
    pub system: Option<String>,

    /// Query `/{repo}/-/knowledge/base/query` first and prepend retrieved repo context
    #[arg(long)]
    pub kb: bool,

    /// Number of knowledge-base chunks to retrieve when `--kb` is enabled
    #[arg(long, value_name = "N")]
    pub top_k: Option<i64>,

    /// Minimum similarity score threshold for `--kb` retrieval
    #[arg(long, value_name = "SCORE")]
    pub score_threshold: Option<f64>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Clone, Args)]
pub struct AiAuditArgs {
    /// Build serial number, e.g. `cnb-1qa-1i3f5ecau` (falls back to `CNB_BUILD_ID`)
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Specific pipeline ID or name (auto-discovered from `build/status/{sn}` when omitted)
    #[arg(short = 'p', long, value_name = "ID")]
    pub pipeline: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

/// Chat message (`dto.Message`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AiMessage {
    pub role: String,
    pub content: String,
}

/// Request body for `POST /{repo}/-/ai/chat/completions` (`dto.AiChatCompletionsReq`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiChatCompletionsReq {
    pub messages: Vec<AiMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub stream: bool,
}

/// Choice item in `dto.AiChatCompletionsResult` (`dto.AiChatCompletionsChoice`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AiChatChoice {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<AiMessage>,
}

/// Response from `POST /{repo}/-/ai/chat/completions` (`dto.AiChatCompletionsResult`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AiChatCompletionsResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub choices: Vec<AiChatChoice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Value>,
}

impl AiChatCompletionsResult {
    /// Extract assistant text across returned choices.
    pub fn assistant_text(&self) -> String {
        let parts: Vec<&str> = self
            .choices
            .iter()
            .filter_map(|c| c.message.as_ref())
            .map(|m| m.content.as_str())
            .filter(|s| !s.is_empty())
            .collect();
        parts.join("\n")
    }
}

/// Retrieved knowledge-base chunk (`dto.QueryKnowledgeBaseRes`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct KnowledgeChunk {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chunk: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

impl KnowledgeChunk {
    pub fn source_label(&self) -> Option<String> {
        let meta = self.metadata.as_ref()?;
        for key in ["path", "source", "file", "file_path", "url", "title"] {
            if let Some(val) = meta
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(val.to_string());
            }
        }
        None
    }
}

/// Combined `cnb ai chat` output emitted in `--json` / `--jq` / `--template` modes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AiChatOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub choices: Vec<AiChatChoice>,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub kb_chunks: Vec<KnowledgeChunk>,
}

/// Per-model or aggregate AI token & credit usage (`dto.BuildAiUsageMetric`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct BuildAiUsageMetric {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_cached_tokens: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_cache_write_tokens: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_tokens: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub milli_credit: Option<i64>,
}

impl BuildAiUsageMetric {
    pub fn is_zero_or_empty(&self) -> bool {
        self.request_count.unwrap_or(0) == 0
            && self.total_tokens.unwrap_or(0) == 0
            && self.prompt_tokens.unwrap_or(0) == 0
            && self.completion_tokens.unwrap_or(0) == 0
            && self.milli_credit.unwrap_or(0) == 0
    }

    fn add_assign(&mut self, other: &Self) {
        self.request_count = sum_opt(self.request_count, other.request_count);
        self.prompt_tokens = sum_opt(self.prompt_tokens, other.prompt_tokens);
        self.prompt_cached_tokens = sum_opt(self.prompt_cached_tokens, other.prompt_cached_tokens);
        self.prompt_cache_write_tokens = sum_opt(
            self.prompt_cache_write_tokens,
            other.prompt_cache_write_tokens,
        );
        self.completion_tokens = sum_opt(self.completion_tokens, other.completion_tokens);
        self.thinking_tokens = sum_opt(self.thinking_tokens, other.thinking_tokens);
        self.total_tokens = sum_opt(self.total_tokens, other.total_tokens);
        self.milli_credit = sum_opt(self.milli_credit, other.milli_credit);
    }
}

/// Aggregated AI usage section (`dto.BuildAiUsageSection`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct BuildAiUsageSection {
    pub models: BTreeMap<String, BuildAiUsageMetric>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<BuildAiUsageMetric>,
}

/// Wire response of `GET /{repo}/-/build/logs/ai-audit/{sn}/{pipelineId}`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildAiAuditResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<BuildAiUsageSection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_log_page_size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_log_pages: Option<i64>,
}

/// Per-pipeline audit entry when a build contains multiple pipelines.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PipelineAiAudit {
    pub pipeline_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pipeline_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<i64>,
    pub content: BuildAiUsageSection,
}

/// Output emitted by `cnb ai audit`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AiAuditReport {
    pub sn: String,
    pub pipeline_id: String,
    pub code: i64,
    pub content: BuildAiUsageSection,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pipelines: Vec<PipelineAiAudit>,
}

pub async fn run(args: &AiArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        AiCommand::Chat(a) => chat(a, ctx).await,
        AiCommand::Audit(a) => audit(a, ctx).await,
    }
}

async fn chat(args: &AiChatArgs, ctx: &Context) -> Result<()> {
    let prompt = resolve_prompt(args.prompt.clone(), args.prompt_file.clone(), &ctx.cfg)?;
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;

    let mut kb_chunks = Vec::new();
    if args.kb {
        let kb_path = ctx.repo_path(&repo, "knowledge/base/query");
        let query = build_kb_query(&prompt, args.top_k, args.score_threshold);
        kb_chunks = ctx.client.get(&kb_path, &query).await?;
        if !ctx.out.is_json() && args.out.template.is_none() {
            ctx.out.note(format!(
                "Retrieved {} knowledge-base chunk(s) from {repo}",
                kb_chunks.len()
            ));
        }
    }

    let req = build_chat_request(
        &prompt,
        args.system.as_deref(),
        args.model.as_deref(),
        &kb_chunks,
    );
    let chat_path = ctx.repo_path(&repo, "ai/chat/completions");
    let resp: AiChatCompletionsResult = ctx.client.post(&chat_path, &req).await?;

    let content = resp.assistant_text();
    let output = AiChatOutput {
        id: resp.id,
        object: resp.object,
        created: resp.created,
        model: resp.model.or_else(|| clean_opt(args.model.as_deref())),
        choices: resp.choices,
        content,
        usage: resp.usage,
        kb_chunks,
    };

    let fields = args.out.fields();
    let template = args.out.template.as_deref();

    util::emit(&ctx.out, &output, &fields, template, || {
        if output.content.trim().is_empty() {
            ctx.out.note("AI returned an empty response");
        } else {
            ctx.out.line(&output.content);
        }
    })
}

async fn audit(args: &AiAuditArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let sn = resolve_sn(args.sn.as_deref())?;

    let targets = resolve_pipeline_targets(ctx, &repo, &sn, args.pipeline.as_deref()).await?;
    let mut per_pipeline = Vec::with_capacity(targets.len());

    let enc_sn = util::encode_segment(&sn);
    for (pid, pname) in &targets {
        let enc_pid = util::encode_segment(pid);
        let path = ctx.repo_path(&repo, &format!("build/logs/ai-audit/{enc_sn}/{enc_pid}"));
        let res: BuildAiAuditResult = match ctx.client.get(&path, &[]).await {
            Ok(r) => r,
            Err(Error::Api { status: 404, .. }) if args.pipeline.is_some() => {
                // Retry after resolving a display name to its pipeline ID via build/status
                if let Some(mapped_id) = lookup_pipeline_id_by_name(ctx, &repo, &sn, pid).await? {
                    let enc_mapped = util::encode_segment(&mapped_id);
                    let retry_path =
                        ctx.repo_path(&repo, &format!("build/logs/ai-audit/{enc_sn}/{enc_mapped}"));
                    ctx.client.get(&retry_path, &[]).await?
                } else {
                    return Err(Error::Api {
                        status: 404,
                        code: None,
                        message: format!("pipeline {pid:?} not found in build {sn}"),
                        url: None,
                    });
                }
            }
            Err(e) => return Err(e),
        };

        per_pipeline.push(PipelineAiAudit {
            pipeline_id: pid.clone(),
            pipeline_name: pname.clone(),
            code: res.code,
            content: res.content.unwrap_or_default(),
        });
    }

    let report = merge_audit_results(&sn, per_pipeline);
    let fields = args.out.fields();
    let template = args.out.template.as_deref();

    util::emit(&ctx.out, &report, &fields, template, || {
        ctx.out.line(format!(
            "AI Usage Audit · {} (pipeline: {})",
            report.sn, report.pipeline_id
        ));
        ctx.out.blank();

        let total_empty = report
            .content
            .total
            .as_ref()
            .is_none_or(BuildAiUsageMetric::is_zero_or_empty);
        if report.content.models.is_empty() && total_empty {
            ctx.out.note(format!(
                "no AI model usage recorded for build {}",
                report.sn
            ));
            return;
        }

        ctx.out.table(|table: &mut Table| {
            table.set_header(vec![
                "MODEL",
                "REQUESTS",
                "PROMPT",
                "CACHED",
                "COMPLETION",
                "THINKING",
                "TOTAL TOKENS",
                "CREDITS",
            ]);
            for (model_name, metric) in &report.content.models {
                table.add_row(metric_row(model_name, metric));
            }
            if let Some(ref total) = report.content.total
                && report.content.models.len() != 1
            {
                table.add_row(metric_row("TOTAL", total));
            }
        });
    })
}

fn metric_row(label: &str, m: &BuildAiUsageMetric) -> Vec<Cell> {
    vec![
        output::text_cell(label),
        util::count_cell(m.request_count),
        util::count_cell(m.prompt_tokens),
        util::count_cell(m.prompt_cached_tokens),
        util::count_cell(m.completion_tokens),
        util::count_cell(m.thinking_tokens),
        util::count_cell(m.total_tokens),
        output::num_cell(format_credits(m.milli_credit)),
    ]
}

async fn fetch_build_pipelines(
    ctx: &Context,
    repo: &RepoRef,
    sn: &str,
) -> Result<Vec<PipelineStatus>> {
    let status_path = ctx.repo_path(repo, &format!("build/status/{}", util::encode_segment(sn)));
    let status: BuildStatus = ctx.client.get(&status_path, &[]).await?;
    Ok(run::parse_pipelines(status.pipelines_status.as_ref()))
}

async fn resolve_pipeline_targets(
    ctx: &Context,
    repo: &RepoRef,
    sn: &str,
    explicit: Option<&str>,
) -> Result<Vec<(String, Option<String>)>> {
    if let Some(pid) = clean_opt(explicit) {
        return Ok(vec![(pid, None)]);
    }

    let pipelines = fetch_build_pipelines(ctx, repo, sn).await?;
    let mut targets = Vec::new();
    for p in pipelines {
        if let Some(pid) = clean_opt(p.id.as_deref()).or_else(|| clean_opt(p.name.as_deref())) {
            targets.push((pid, clean_opt(p.name.as_deref())));
        }
    }

    if targets.is_empty() {
        return Err(Error::Usage {
            message: format!(
                "build {sn} has no reported pipelines yet; pass `--pipeline <ID>` explicitly"
            ),
        });
    }
    Ok(targets)
}

async fn lookup_pipeline_id_by_name(
    ctx: &Context,
    repo: &RepoRef,
    sn: &str,
    wanted: &str,
) -> Result<Option<String>> {
    let pipelines = fetch_build_pipelines(ctx, repo, sn).await?;
    let needle = wanted.trim().to_ascii_lowercase();

    for p in pipelines {
        let matches_name = p
            .name
            .as_deref()
            .is_some_and(|n| n.trim().to_ascii_lowercase() == needle);
        if matches_name
            && let Some(id) = clean_opt(p.id.as_deref())
            && id != wanted
        {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Build query parameters for `GET /{repo}/-/knowledge/base/query`.
pub fn build_kb_query(
    query: &str,
    top_k: Option<i64>,
    score_threshold: Option<f64>,
) -> Vec<(&'static str, String)> {
    vec![
        ("query", query.trim().to_string()),
        (
            "top_k",
            top_k
                .filter(|&n| n > 0)
                .map(|n| n.to_string())
                .unwrap_or_default(),
        ),
        (
            "score_threshold",
            score_threshold.map(|s| s.to_string()).unwrap_or_default(),
        ),
    ]
}

/// Build the `dto.AiChatCompletionsReq` payload, prepending retrieved KB chunks when present.
pub fn build_chat_request(
    prompt: &str,
    system: Option<&str>,
    model: Option<&str>,
    kb_chunks: &[KnowledgeChunk],
) -> AiChatCompletionsReq {
    let mut messages = Vec::new();
    if let Some(sys) = clean_opt(system) {
        messages.push(AiMessage {
            role: "system".to_string(),
            content: sys,
        });
    }

    let user_content = match format_kb_context(kb_chunks) {
        Some(ctx_block) => format!(
            "Reference context from repository knowledge base:\n{ctx_block}\n\nQuestion:\n{}",
            prompt.trim()
        ),
        None => prompt.trim().to_string(),
    };

    messages.push(AiMessage {
        role: "user".to_string(),
        content: user_content,
    });

    AiChatCompletionsReq {
        messages,
        model: clean_opt(model),
        stream: false,
    }
}

/// Format non-empty knowledge-base chunks as numbered reference sections.
pub fn format_kb_context(chunks: &[KnowledgeChunk]) -> Option<String> {
    let mut sections = Vec::new();
    for (idx, hit) in chunks.iter().enumerate() {
        let Some(text) = clean_opt(hit.chunk.as_deref()) else {
            continue;
        };
        let header = match (hit.source_label(), hit.score) {
            (Some(src), Some(score)) => format!("[{}] ({src}, score: {score:.4})", idx + 1),
            (Some(src), None) => format!("[{}] ({src})", idx + 1),
            (None, Some(score)) => format!("[{}] (score: {score:.4})", idx + 1),
            (None, None) => format!("[{}]", idx + 1),
        };
        sections.push(format!("{header}\n{text}"));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

/// Merge per-pipeline AI usage audits into a single build report.
pub fn merge_audit_results(sn: &str, pipelines: Vec<PipelineAiAudit>) -> AiAuditReport {
    if pipelines.len() == 1 {
        let single = pipelines.into_iter().next().unwrap();
        return AiAuditReport {
            sn: sn.to_string(),
            pipeline_id: single.pipeline_id,
            code: single.code.unwrap_or(0),
            content: single.content,
            pipelines: Vec::new(),
        };
    }

    let mut models: BTreeMap<String, BuildAiUsageMetric> = BTreeMap::new();
    let mut grand_total = BuildAiUsageMetric::default();
    let mut any_total = false;
    let mut ids = Vec::with_capacity(pipelines.len());

    for p in &pipelines {
        ids.push(p.pipeline_id.clone());
        for (model_name, metric) in &p.content.models {
            models
                .entry(model_name.clone())
                .or_default()
                .add_assign(metric);
        }
        if let Some(ref t) = p.content.total {
            grand_total.add_assign(t);
            any_total = true;
        } else {
            for metric in p.content.models.values() {
                grand_total.add_assign(metric);
                any_total = true;
            }
        }
    }

    AiAuditReport {
        sn: sn.to_string(),
        pipeline_id: ids.join(","),
        code: 0,
        content: BuildAiUsageSection {
            models,
            total: any_total.then_some(grand_total),
        },
        pipelines,
    }
}

/// Render milli-credits (`raw / 1000.0`) with 3 decimal places.
pub fn format_credits(milli_credit: Option<i64>) -> String {
    match milli_credit {
        Some(mc) => format!("{:.3}", mc as f64 / 1000.0),
        None => "-".to_string(),
    }
}

fn resolve_prompt(
    prompt: Option<String>,
    prompt_file: Option<String>,
    cfg: &Config,
) -> Result<String> {
    if let Some(body) = util::resolve_body(prompt, prompt_file, cfg, "", false)? {
        let trimmed = body.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    if let Some(stdin) = util::stdin_text()? {
        return Ok(stdin);
    }
    Err(Error::Usage {
        message: "a prompt is required: pass `cnb ai chat <PROMPT>` or `--prompt-file <FILE>`"
            .into(),
    })
}

fn resolve_sn(flag: Option<&str>) -> Result<String> {
    if let Some(sn) = clean_opt(flag) {
        return Ok(sn);
    }
    if let Some(sn) = clean_opt(env::var(BUILD_SN_ENV).ok().as_deref()) {
        return Ok(sn);
    }
    Err(Error::Usage {
        message: format!("no build SN specified: pass `cnb ai audit <SN>` or set {BUILD_SN_ENV}"),
    })
}

fn sum_opt(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x + y),
        (x, y) => x.or(y),
    }
}

fn clean_opt(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, Parser};
    use serde_json::json;

    use super::*;

    #[derive(Debug, Parser)]
    struct TestCli {
        #[arg(short = 'R', long, global = true)]
        repo: Option<String>,
        #[arg(long, global = true)]
        host: Option<String>,
        #[arg(long, global = true)]
        debug: bool,
        #[arg(long, global = true)]
        no_color: bool,
        #[command(flatten)]
        ai: AiArgs,
    }

    #[test]
    fn ai_subtree_has_no_clap_flag_collisions() {
        TestCli::command().debug_assert();

        let parsed = TestCli::try_parse_from([
            "cnb-ai",
            "chat",
            "explain architecture",
            "--kb",
            "--model",
            "deepseek-r1",
            "--system",
            "answer in rust terms",
            "-R",
            "cnb/cli",
            "--json",
            "content,model",
        ])
        .unwrap();
        match parsed.ai.command {
            AiCommand::Chat(c) => {
                assert_eq!(c.prompt.as_deref(), Some("explain architecture"));
                assert!(c.kb);
                assert_eq!(c.model.as_deref(), Some("deepseek-r1"));
            }
            other => panic!("expected Chat, got {other:?}"),
        }

        let audit_parsed = TestCli::try_parse_from([
            "cnb-ai",
            "audit",
            "cnb-1qa-xyz",
            "--pipeline",
            "pipeline-0",
            "--json",
        ])
        .unwrap();
        match audit_parsed.ai.command {
            AiCommand::Audit(a) => {
                assert_eq!(a.sn.as_deref(), Some("cnb-1qa-xyz"));
                assert_eq!(a.pipeline.as_deref(), Some("pipeline-0"));
            }
            other => panic!("expected Audit, got {other:?}"),
        }
    }

    #[test]
    fn build_chat_request_prepends_kb_chunks_and_sets_non_streaming() {
        let chunks = vec![
            KnowledgeChunk {
                chunk: Some("Workspaces run with services: [vscode].".into()),
                score: Some(0.9125),
                metadata: Some(json!({"path": "docs/workspaces.md"})),
            },
            KnowledgeChunk {
                chunk: Some("   ".into()),
                score: Some(0.1),
                metadata: None,
            },
        ];

        let req = build_chat_request(
            "How do workspaces start?",
            Some("You are a CNB expert."),
            Some("deepseek-v3"),
            &chunks,
        );
        assert!(!req.stream);
        assert_eq!(req.model.as_deref(), Some("deepseek-v3"));
        assert_eq!(req.messages.len(), 2);
        assert_eq!(req.messages[0].role, "system");
        assert_eq!(req.messages[1].role, "user");
        assert!(req.messages[1].content.contains("docs/workspaces.md"));
        assert!(req.messages[1].content.contains("0.9125"));
        assert!(
            req.messages[1]
                .content
                .contains("Workspaces run with services: [vscode].")
        );
        assert!(
            req.messages[1]
                .content
                .ends_with("How do workspaces start?")
        );

        let wire = serde_json::to_value(&req).unwrap();
        assert_eq!(wire["stream"], false);
        assert_eq!(wire["model"], "deepseek-v3");
    }

    #[test]
    fn chat_completions_result_extracts_assistant_text() {
        let raw = r#"{
            "id": "chatcmpl-1",
            "object": "chat.completion",
            "created": 1780000000,
            "model": "deepseek-v3",
            "choices": [
                {
                    "index": 0,
                    "finish_reason": "stop",
                    "message": {
                        "role": "assistant",
                        "content": "CNB workspaces use `.cnb.yml`."
                    }
                }
            ]
        }"#;
        let parsed: AiChatCompletionsResult = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.assistant_text(), "CNB workspaces use `.cnb.yml`.");
    }

    #[test]
    fn merge_audit_results_aggregates_multi_pipeline_metrics_and_formats_credits() {
        let mut p1_models = BTreeMap::new();
        p1_models.insert(
            "deepseek-v3".to_string(),
            BuildAiUsageMetric {
                request_count: Some(2),
                prompt_tokens: Some(1000),
                prompt_cached_tokens: Some(400),
                completion_tokens: Some(300),
                total_tokens: Some(1300),
                milli_credit: Some(1500),
                ..Default::default()
            },
        );
        let mut p2_models = BTreeMap::new();
        p2_models.insert(
            "deepseek-v3".to_string(),
            BuildAiUsageMetric {
                request_count: Some(1),
                prompt_tokens: Some(500),
                completion_tokens: Some(200),
                total_tokens: Some(700),
                milli_credit: Some(750),
                ..Default::default()
            },
        );

        let report = merge_audit_results(
            "cnb-sn-1",
            vec![
                PipelineAiAudit {
                    pipeline_id: "p1".into(),
                    pipeline_name: Some("build".into()),
                    code: Some(0),
                    content: BuildAiUsageSection {
                        total: p1_models.get("deepseek-v3").cloned(),
                        models: p1_models,
                    },
                },
                PipelineAiAudit {
                    pipeline_id: "p2".into(),
                    pipeline_name: Some("review".into()),
                    code: Some(0),
                    content: BuildAiUsageSection {
                        total: p2_models.get("deepseek-v3").cloned(),
                        models: p2_models,
                    },
                },
            ],
        );

        assert_eq!(report.pipeline_id, "p1,p2");
        assert_eq!(report.pipelines.len(), 2);
        let ds = &report.content.models["deepseek-v3"];
        assert_eq!(ds.request_count, Some(3));
        assert_eq!(ds.total_tokens, Some(2000));
        assert_eq!(ds.milli_credit, Some(2250));
        assert_eq!(format_credits(ds.milli_credit), "2.250");
        assert_eq!(format_credits(None), "-");
    }
}
