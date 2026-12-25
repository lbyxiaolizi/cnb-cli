//! Embedded searchable CNB platform & CLI reference (`cnb_guide`).

use std::cmp::Reverse;
use std::sync::OnceLock;

use memchr::memmem;
use rustc_hash::FxHashMap;

struct GuideTopic {
    key: &'static str,
    aliases: &'static [&'static str],
    title: &'static str,
    summary: &'static str,
    body: &'static str,
}

const GUIDE_TOPICS: &[GuideTopic] = &[
    GuideTopic {
        key: "pipeline",
        aliases: &[
            "cnb-pipeline",
            ".cnb.yml",
            "cnb.yml",
            "ci",
            "build",
            "runner",
        ],
        title: "CNB `.cnb.yml` Pipelines & Compute Runners",
        summary: "Branch/event triggers, `runner.cpus` & GPU/ARM64 tags, `services: [docker, vscode]`, stages, and `api_trigger`.",
        body: r#"# CNB `.cnb.yml` Pipelines & Compute Runners

## Structure
`.cnb.yml` maps `<branch-glob>` -> `<event>` -> array of pipeline definitions:
```yaml
main:
  push:
    - runner:
        cpus: 16
        tags: cnb:arch:amd64
      docker:
        image: rust:1.85
        volumes:
          - /usr/local/cargo/registry:copy-on-write
      services:
        - docker
      stages:
        - name: test
          script: cargo test --all-targets
```

## Compute Tags & Dynamic Specs (`runner`)
- `cnb:arch:amd64` — x86_64 CPU runners (`cpus`: 1..64, memory = `cpus * 2 GiB`)
- `cnb:arch:arm64:v8` — ARM64 runners (`cpus`: 1..16)
- `cnb:arch:amd64:gpu` — GPU runner (default 16 vCPU / 48 GB VRAM)
- `cnb:arch:amd64:gpu:L40` — NVIDIA L40 GPU runner (16 vCPU / 48 GB VRAM)

## Built-in Services (`services`)
- `services: [vscode]` — turns a pipeline into an interactive Cloud-Native Dev Workspace (SSH + WebIDE + 16 desktop/web IDE targets)
- `services: [docker]` — injects a Docker-in-Docker daemon for `docker build` / `buildx` / `compose`

## Common Events
- `push`, `pull_request`, `pull_request.target`, `tag_push`
- `vscode` (under `$:`) — Cloud-Native Workspace launch template
- `api_trigger` / `api_trigger_*` — triggered on demand via `cnb run rerun -e api_trigger_...` or `POST /{repo}/-/build/start`
- `crontab: "0 2 * * *"` — scheduled cron pipelines"#,
    },
    GuideTopic {
        key: "workspace",
        aliases: &[
            "ws",
            "cs",
            "codespace",
            "dev",
            "vscode",
            "ssh",
            "ports",
            "preview",
        ],
        title: "Cloud-Native Workspaces (`services: [vscode]`, SSH & Port Preview)",
        summary: "Lifecycle (`up`/`stop`/`delete`), dynamic CPU/GPU launch, SSH host key fingerprint, remote `exec`/`sync`, and `.cnb.run` previews.",
        body: r#"# CNB Cloud-Native Workspaces (`cnb workspace` / `cnb ws`)

## Custom Workspace Pipeline (`$: vscode:`)
```yaml
$:
  vscode:
    - runner:
        cpus: 16
      docker:
        build:
          dockerfile: .ide/Dockerfile
          by:
            - Cargo.lock
      services:
        - vscode
        - docker
      stages:
        - name: init
          script: rustc --version
```
Note: Custom `.ide/Dockerfile` images MUST install `openssh-server` if you connect via SSH or desktop IDEs (`cnb ws ssh`, `cnb ws exec`, `cnb ws code`).

## Dynamic Zero-YAML Compute Scaling
Launch temporary high-CPU/ARM64/GPU workspaces without modifying `.cnb.yml`:
- `cnb ws up --cpus 32 --dind --wait`
- `cnb ws up --gpu-l40 --image docker.cnb.cool/org/repo/dev-env:cuda`
- `cnb ws exec --auto-start --sync -- cargo test`

## SSH & Official Host Key Fingerprint
- CNB workspace SSH gateway fingerprint: `SHA256:fnWZvpqd+VAIRJxaZdV1KVMFfDgcCjYrP2VSWQ68T/E`
- `cnb ws ssh` automatically manages `~/.cnb/known_hosts` so container rebuilds never fail with stale host key warnings.
- Generate OpenSSH config stanza: `cnb ws ssh --config`

## Port Forwarding & Public `.cnb.run` Business Preview
- Local SSH tunnel: `cnb ws ports forward 3000 8080:80`
- Public HTTPS preview URL: inside the workspace, `CNB_VSCODE_PROXY_URI` (`https://<id>-{{port}}.cnb.run`) exposes any listening dev port; query it directly with `cnb ws ports preview 3000`.

## Automatic Uncommitted File Backup
When a workspace stops/recycles, uncommitted changes in `/workspace` are backed up automatically (`file_count`, `commit_count`, `remote_stash_count`) and restored on next start. `cnb ws delete` refuses to delete un-restored backups unless `--force` is passed."#,
    },
    GuideTopic {
        key: "image-reuse",
        aliases: &[
            "image", "images", "docker", "cache", "profile", "profiles", "cow",
        ],
        title: "4-Layer Docker Image Reuse System",
        summary: "Auto-inherited `.ide/Dockerfile` content-hashed `docker.build`, CNB Docker registry `@repo` shorthand, cloud `image build`, and `profile` presets.",
        body: r#"# 4-Layer Docker Image Reuse for CNB Workspaces

1. **Layer 1 — Auto-Inheritance & Content-Addressed Build Cache**
   - When `cnb ws up --cpus 32` dynamically overrides compute, it automatically inherits your repo's `.cnb.yml` (`vscode.docker`), `.ide/Dockerfile`, `.devcontainer/devcontainer.json`, and dependency lockfiles (`Cargo.lock`, `pnpm-lock.yaml`, `package-lock.json`, `uv.lock`, `go.sum`).
   - CNB caches `docker.build` images by content hash of `dockerfile` + `by` / `versionBy` files, and overlays node cache volumes (`--cache-volume /root/.cargo:copy-on-write`).

2. **Layer 2 — Artifact Registry Discovery & Shorthand (`cnb ws image list`)**
   - Discover reusable team images via `cnb ws image list`.
   - Use shorthands `--image @repo:latest` (`docker.cnb.cool/<owner>/<repo>/dev-env:latest`) or `--image @org/pkg:tag` (`docker.cnb.cool/<org>/<pkg>:tag`). CNB injects registry pull credentials automatically with zero `docker login`.

3. **Layer 3 — Cloud Pre-Build & Solidification (`cnb ws image build`)**
   - Pre-build `.ide/Dockerfile` in the cloud and push to `docker.cnb.cool/<repo>/dev-env:<tag>`:
     `cnb ws image build --dockerfile .ide/Dockerfile --tag latest --wait`

4. **Layer 4 — Reusable Compute + Image Profiles (`cnb ws profile`)**
   - Save named presets in `~/.cnb/config.yml`:
     `cnb ws profile save rust-fast --image @cnb/dev:rust --cpus 32 --cache-volume /root/.cargo:cow --dind`
   - Reuse across any repository:
     `cnb ws up -P rust-fast` or `cnb ws exec -P rust-fast -- cargo bench`"#,
    },
    GuideTopic {
        key: "npc",
        aliases: &["agent", "codebuddy", "npc-start", "observability"],
        title: "CNB AI NPCs (`cnb npc` & `api@npc`)",
        summary: "Triggering `@CodeBuddy` or custom `@group/repo(role)` NPCs via API, `--work-mode` write permissions, `--watch`, and observability.",
        body: r#"# CNB AI NPC Automation (`cnb npc`)

## Triggering an NPC (`POST /{repo}/-/npc/start`)
Run built-in `@CodeBuddy` or custom repository NPCs (`@group/repo(role)`) without posting Issue/PR comments:
- Read-only analysis:
  `cnb npc run @CodeBuddy -p "Analyze recent CI failure and comment summary on Issue #12"`
- Write/Work Mode (`workMode: true` — allows pushing branches and opening PRs; requires `repo-npc-start:rw` scope and Developer+ role):
  `cnb npc run @CodeBuddy -p "Fix the panic in src/parser.rs and open a PR" --work-mode --watch`
- Override system prompt or ref:
  `cnb npc run @org/agents(reviewer) -p "Audit diff" -b feat/auth --system-prompt "Focus on security"`

## Observability & Discovery
- `cnb npc prs` — list PRs opened by NPCs (`GET /{repo}/-/npc-observability/prs`)
- `cnb npc commits` — list branch pushes by NPCs (`GET /{repo}/-/npc-observability/commits`)
- `cnb npc actions` — audit `@NPC` comment dispatch/ignore/error records
- `cnb npc search "rust security"` — semantic search across public & accessible NPCs (`GET /search/npc`)"#,
    },
    GuideTopic {
        key: "ai",
        aliases: &["kb", "rag", "knowledge-base", "chat", "audit"],
        title: "Repository Knowledge Base RAG & AI Usage Audit (`cnb ai`)",
        summary: "`cnb ai chat --kb` grounded completions, `cnb search kb`, and `cnb ai audit <SN>` token/credit breakdown.",
        body: r#"# CNB AI Chat, Knowledge Base RAG & Build Usage Audit (`cnb ai`)

## Grounded AI Chat (`cnb ai chat`)
- Direct completion (`POST /{repo}/-/ai/chat/completions`):
  `cnb ai chat "Summarize recommended error handling"`
- RAG mode with Repository Knowledge Base (`GET /{repo}/-/knowledge/base/query` prepended automatically):
  `cnb ai chat "How are workspace SSH host keys verified?" --kb --top-k 5`
- Standalone KB chunk search:
  `cnb search kb "docker cache volume" -R owner/repo --json`

## Pipeline AI Token & Credit Audit (`cnb ai audit`)
Inspect per-model prompt/cached/completion/thinking tokens and credit cost for any build `SN`:
- `cnb ai audit cnb-1qa-1i3f5ecau`
- `cnb ai audit cnb-1qa-1i3f5ecau --pipeline pipeline-0 --json`"#,
    },
    GuideTopic {
        key: "cli",
        aliases: &["cheatsheet", "commands", "jq", "template", "json", "help"],
        title: "CNB CLI Command Cheatsheet & Output Engine",
        summary: "Quick reference for `status`, `ws`, `pr`/`co`, `issue`, `label`, `repo`, `release`, `run`, `npc`, `ai`, `api`, `--json`, `--jq`, and `--template`.",
        body: r#"# CNB CLI Cheatsheet (`cnb`)

## Structured Output Flags (supported on all read/list/view commands)
- `--json` or `--json number,title,author.username` (use `-field` to exclude fields; omits `null` fields; compact JSON when non-TTY; set `CNB_FORMAT=json` or `config set format json` to default to JSON)
- `-q / --jq '<expr>'` — embedded pure-Rust jq filter (e.g. `--json -q '.[] | select(.state=="open") | .number'`)
- `-t / --template '<go-tpl>'` — Go template (`{{range .}}{{.number}}{{"\n"}}{{end}}`, `autocolor`, `color`, `timeago`, `pluck`, `join`, `tablerow`)
- `-L / --limit <N>` and `--paginate`
- Non-TTY table output defaults to header + TSV without box borders

## Core Commands
- Dashboard & Auth:
  `cnb auth status`, `cnb auth login`, `cnb status`, `cnb status --json`
- Cloud-Native Workspaces (`workspace` | `ws` | `cs` | `dev`):
  `cnb ws list`, `cnb ws up [--cpus 32] [--gpu] [-P profile]`, `cnb ws ssh [--config]`, `cnb ws exec [--sync] -- <cmd>`, `cnb ws sync`, `cnb ws cp`, `cnb ws open`, `cnb ws code`, `cnb ws ports forward|preview`, `cnb ws image list|build`, `cnb ws profile list|save|show|delete`, `cnb ws stop`, `cnb ws delete`
- Merge Requests & Issues:
  `cnb pr list|view|create|merge|checkout|diff|checks [--log-failed] [--tail N]|review|comment` (`cnb co <num>`)
  `cnb issue list|view|create|edit|close|reopen|comment|comments` (`cnb label list|create|delete`)
- Pipelines, Releases & Repos:
  `cnb run list|view [--log|--log-failed] [--tail N]|watch|logs [--failed] [--tail N]|rerun|cancel|delete`
  `cnb release list|view|create|upload|download`
  `cnb repo view|list|clone|create|contents` (note: CNB has no fork OpenAPI endpoint; fork in the web UI)
- AI, NPC, Search & Raw API:
  `cnb npc run|prs|commits|actions|search`
  `cnb ai chat|audit`
  `cnb search repos|npc|trending|kb`
  `cnb api /user -i -q '.username'` (`-Q key=val` for query params, `-o file` for raw/binary downloads, supports `/{repo}/...` and `/-/...`)"#,
    },
];

fn topic_index() -> &'static FxHashMap<&'static str, &'static GuideTopic> {
    static INDEX: OnceLock<FxHashMap<&'static str, &'static GuideTopic>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut map = FxHashMap::default();
        for topic in GUIDE_TOPICS {
            map.insert(topic.key, topic);
            for alias in topic.aliases {
                map.insert(*alias, topic);
            }
        }
        map
    })
}

/// Look up an embedded guide topic by name/alias or rank topics by search query.
/// Returns `(text, is_error)`.
pub(super) fn lookup_guide(topic: Option<&str>, query: Option<&str>) -> (String, bool) {
    if let Some(t) = super::clean_opt(topic) {
        let lower = t.to_ascii_lowercase();
        let found = topic_index()
            .get(lower.as_str())
            .copied()
            .or_else(|| GUIDE_TOPICS.iter().find(|g| g.key.contains(&lower)));
        if let Some(found) = found {
            return (found.body.to_string(), false);
        }
        return (
            format!("Unknown guide topic {t:?}.\n\n{}", render_guide_directory()),
            true,
        );
    }

    if let Some(q) = super::clean_opt(query) {
        let q_lower = q.to_lowercase();
        let terms = tokenize_query(&q_lower);
        let mut scored: Vec<(usize, &GuideTopic)> = GUIDE_TOPICS
            .iter()
            .filter_map(|g| {
                let score = score_topic(g, &q_lower, &terms);
                (score > 0).then_some((score, g))
            })
            .collect();
        scored.sort_by_key(|a| Reverse(a.0));

        if scored.is_empty() {
            return (
                format!(
                    "No exact guide section matched {q:?}. Available topics:\n\n{}",
                    render_guide_directory()
                ),
                false,
            );
        }

        let sections: Vec<String> = scored
            .into_iter()
            .take(2)
            .map(|(_, g)| format!("[topic: {}]\n{}", g.key, g.body))
            .collect();
        return (sections.join("\n\n---\n\n"), false);
    }

    (render_guide_directory(), false)
}

fn render_guide_directory() -> String {
    let mut lines = vec![
        format!("CNB Platform & CLI Guide ({} topics):", GUIDE_TOPICS.len()),
        String::new(),
    ];
    for g in GUIDE_TOPICS {
        lines.push(format!("- `{}` — {}: {}", g.key, g.title, g.summary));
    }
    lines.push(String::new());
    lines.push(
        "Usage: call `cnb_guide` with `{\"topic\": \"workspace\"}` for a full topic, or `{\"query\": \"port preview\"}` to search."
            .to_string(),
    );
    lines.join("\n")
}

fn tokenize_query(q_lower: &str) -> Vec<&str> {
    q_lower
        .split(|c: char| {
            c.is_whitespace() || matches!(c, ',' | ';' | '/' | ':' | '?' | '!' | '"' | '\'')
        })
        .filter(|s| !s.is_empty())
        .collect()
}

fn score_topic(topic: &GuideTopic, q_lower: &str, terms: &[&str]) -> usize {
    let title_lower = topic.title.to_lowercase();
    let summary_lower = topic.summary.to_lowercase();
    let body_lower = topic.body.to_lowercase();

    let mut score = 0usize;
    if topic.key == q_lower || topic.aliases.contains(&q_lower) {
        score += 50;
    }
    if memmem::find(body_lower.as_bytes(), q_lower.as_bytes()).is_some() {
        score += 15;
    }
    for term in terms {
        if topic.key.contains(term) || topic.aliases.iter().any(|a| a.contains(term)) {
            score += 12;
        }
        if title_lower.contains(term) {
            score += 8;
        }
        if summary_lower.contains(term) {
            score += 5;
        }
        score += memmem::find_iter(body_lower.as_bytes(), term.as_bytes())
            .take(10)
            .count()
            * 2;
    }
    score
}
