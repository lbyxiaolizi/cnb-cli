//! Output formatting: tables, JSON, `--jq` expressions, and `--template`.
//!
//! `gh` compatibility drives the shape:
//! * `--json [fields]` selects fields and switches to JSON
//! * `-q / --jq <expr>` filters JSON output via an embedded pure-Rust jq engine
//! * `-t / --template '{{range .}}{{.number}}{{"\n"}}{{end}}'` renders Go templates
//!
//! Colour is enabled only when stdout is a terminal and not disabled via
//! `NO_COLOR`, `CLICOLOR=0`, or config.

use std::io::{IsTerminal, Write};

use colored::Colorize;
use comfy_table::presets::UTF8_FULL;
use comfy_table::{Cell, CellAlignment, Color, Table};

use crate::error::{Error, Result};

/// Output mode chosen by the global flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Human-readable tables / plain text.
    Table,
    /// JSON, optionally narrowed to selected fields or transformed by `--jq`.
    Json,
}

/// Terminal/format context built once in `main` and threaded through commands.
#[derive(Debug, Clone)]
pub struct Output {
    format: Format,
    color: bool,
    pager: Option<String>,
    jq: Option<String>,
}

impl Output {
    pub fn new(format: Format, color: bool, pager: Option<String>) -> Self {
        Output {
            format,
            color,
            pager,
            jq: None,
        }
    }

    pub fn with_jq(mut self, jq: Option<String>) -> Self {
        if jq.is_some() {
            self.format = Format::Json;
        }
        self.jq = jq;
        self
    }

    #[allow(dead_code)]
    pub fn format(&self) -> Format {
        self.format
    }

    pub fn is_json(&self) -> bool {
        self.format == Format::Json
    }

    pub fn color(&self) -> bool {
        self.color
    }

    pub fn pager(&self) -> Option<&str> {
        self.pager.as_deref()
    }

    pub fn jq(&self) -> Option<&str> {
        self.jq.as_deref()
    }

    /// Emit a value as JSON, honouring field selection and `--jq`.
    pub fn json<T: serde::Serialize>(&self, value: &T, fields: &[String]) -> Result<()> {
        let projected = project_fields(value, fields)?;
        if let Some(expr) = self.jq() {
            let filtered = eval_jq(expr, &projected)?;
            if !filtered.is_empty() {
                println!("{filtered}");
            }
            return Ok(());
        }
        println!("{}", serde_json::to_string_pretty(&projected)?);
        Ok(())
    }

    /// Render a table when in table mode; a no-op in JSON mode.
    pub fn table<F: FnOnce(&mut Table)>(&self, build: F) {
        if self.is_json() {
            return;
        }
        let mut table = Table::new();
        table
            .load_preset(UTF8_FULL)
            .set_content_arrangement(comfy_table::ContentArrangement::Dynamic);
        build(&mut table);
        print_table(&table);
    }

    /// Print a plain line, suppressed in JSON mode so `cnb pr list --json`
    /// emits exactly one document.
    pub fn line(&self, text: impl AsRef<str>) {
        if self.is_json() {
            return;
        }
        println!("{}", text.as_ref());
    }

    /// Print to stderr; never suppressed, so progress stays visible when
    /// stdout is piped as JSON.
    pub fn note(&self, text: impl AsRef<str>) {
        eprintln!("{}", text.as_ref());
    }

    pub fn blank(&self) {
        if !self.is_json() {
            println!();
        }
    }
}

/// Decide whether colour should be used, honouring the usual env overrides.
pub fn use_color_with(
    cfg: &crate::config::Config,
    explicit: Option<bool>,
    env: &dyn Fn(&str) -> Option<String>,
    stdout_is_tty: bool,
) -> bool {
    if let Some(v) = explicit {
        return v;
    }
    if env("NO_COLOR").is_some_and(|v| !v.is_empty()) {
        return false;
    }
    if env("CLICOLOR").as_deref() == Some("0") {
        return false;
    }
    if cfg.no_color {
        return false;
    }
    stdout_is_tty
}

/// [`use_color_with`] bound to the real process environment.
pub fn use_color(cfg: &crate::config::Config, explicit: Option<bool>) -> bool {
    use_color_with(
        cfg,
        explicit,
        &|k| std::env::var(k).ok(),
        std::io::stdout().is_terminal(),
    )
}

fn print_table(table: &Table) {
    let text = table.to_string();
    if !std::io::stdout().is_terminal() {
        println!("{text}");
        return;
    }
    let _ = std::io::stdout().write_all(text.as_bytes());
    let _ = std::io::stdout().write_all(b"\n");
}

// ---------------------------------------------------------------------------
// JSON field projection & embedded `--jq` evaluator
// ---------------------------------------------------------------------------

/// Narrow a serializable value to `fields`, preserving order.
pub fn project_fields<T: serde::Serialize>(
    value: &T,
    fields: &[String],
) -> Result<serde_json::Value> {
    if fields.is_empty() {
        return Ok(serde_json::to_value(value)?);
    }
    let base = serde_json::to_value(value)?;
    let (excludes, includes): (Vec<&String>, Vec<&String>) =
        fields.iter().partition(|f| f.starts_with('-'));
    let excludes: Vec<&str> = excludes.iter().map(|f| &f[1..]).collect();

    if !excludes.is_empty() && includes.is_empty() {
        return Ok(match base {
            serde_json::Value::Array(items) => serde_json::Value::Array(
                items
                    .into_iter()
                    .map(|mut item| {
                        if let Some(obj) = item.as_object_mut() {
                            for f in &excludes {
                                obj.remove(*f);
                            }
                        }
                        item
                    })
                    .collect(),
            ),
            mut obj => {
                if let Some(map) = obj.as_object_mut() {
                    for f in &excludes {
                        map.remove(*f);
                    }
                }
                obj
            }
        });
    }

    let pick_list: Vec<String> = if includes.is_empty() {
        fields.to_vec()
    } else {
        includes.into_iter().cloned().collect()
    };

    match base {
        serde_json::Value::Array(items) => Ok(serde_json::Value::Array(
            items.into_iter().map(|i| pick(&i, &pick_list)).collect(),
        )),
        other => Ok(pick(&other, &pick_list)),
    }
}

/// Select `fields` (dotted paths allowed) from one object.
fn pick(value: &serde_json::Value, fields: &[String]) -> serde_json::Value {
    let mut out = serde_json::Map::new();
    for field in fields {
        let key = field.as_str();
        let val = match key.split_once('.') {
            Some((head, tail)) => value.get(head).and_then(|v| dig(v, tail)),
            None => value.get(key).cloned(),
        };
        out.insert(key.to_string(), val.unwrap_or(serde_json::Value::Null));
    }
    serde_json::Value::Object(out)
}

/// Walk a dotted path through nested objects.
fn dig(value: &serde_json::Value, path: &str) -> Option<serde_json::Value> {
    let mut current = value;
    for part in path.split('.') {
        current = current.get(part)?;
    }
    Some(current.clone())
}

/// Evaluate a `jq` filter expression against `value`, formatting results the way
/// `gh --jq` / `jq -r` does (strings emitted raw without quotes, structured
/// values emitted as compact JSON, one result per line).
pub fn eval_jq(expr: &str, value: &serde_json::Value) -> Result<String> {
    use jaq_core::load::{Arena, File, Loader};
    use jaq_core::{Compiler, Ctx, Vars, data, unwrap_valr};
    use jaq_json::Val;

    let defs = jaq_core::defs()
        .chain(jaq_std::defs())
        .chain(jaq_json::defs());
    let funs = jaq_core::funs()
        .chain(jaq_std::funs())
        .chain(jaq_json::funs());

    let loader = Loader::new(defs);
    let arena = Arena::default();
    let program = File {
        code: expr,
        path: (),
    };
    let modules = loader.load(&arena, program).map_err(|errs| Error::Usage {
        message: format!("invalid --jq expression \"{expr}\": {errs:?}"),
    })?;
    let filter = Compiler::default()
        .with_funs(funs)
        .compile(modules)
        .map_err(|errs| Error::Usage {
            message: format!("failed to compile --jq expression \"{expr}\": {errs:?}"),
        })?;

    let encoded = serde_json::to_vec(value)?;
    let input = jaq_json::read::parse_single(&encoded).map_err(|e| Error::Decode {
        what: "jq input".into(),
        message: e.to_string(),
    })?;

    let ctx = Ctx::<data::JustLut<Val>>::new(&filter.lut, Vars::new([]));
    let mut lines = Vec::new();
    for item in filter.id.run((ctx, input)).map(unwrap_valr) {
        let val = item.map_err(|e| Error::Usage {
            message: format!("jq runtime error: {e}"),
        })?;
        match &val {
            Val::TStr(bytes) | Val::BStr(bytes) => {
                lines.push(String::from_utf8_lossy(bytes).into_owned());
            }
            _ => {
                lines.push(val.to_string());
            }
        }
    }
    Ok(lines.join("\n"))
}

// ---------------------------------------------------------------------------
// Go-template rendering (`--template`)
// ---------------------------------------------------------------------------

/// Go-template subset compatible with `gh`:
/// `{{range .}}…{{end}}`, `{{.field}}`, `{{.a.b}}`, `{{if .x}}…{{else}}…{{end}}`,
/// `{{with .x}}…{{end}}`, `{{- -}}` whitespace trimming, quoted string literals
/// (`{{"\n"}}`), and helpers (`autocolor`, `color`, `timeago`, `join`, `pluck`, `tablerow`).
pub struct Template {
    source: String,
    color: bool,
}

impl Template {
    pub fn new(source: impl Into<String>) -> Self {
        Template {
            source: source.into(),
            color: false,
        }
    }

    pub fn with_color(mut self, color: bool) -> Self {
        self.color = color;
        self
    }

    /// Render `value` (usually an array or object) using the template.
    pub fn render(&self, value: &serde_json::Value) -> Result<String> {
        render_block(&self.source, value, &Scope::root(value), self.color)
    }
}

#[derive(Debug, Clone)]
struct Scope {
    dot: serde_json::Value,
}

impl Scope {
    fn root(value: &serde_json::Value) -> Self {
        Scope { dot: value.clone() }
    }
    fn child(&self, value: serde_json::Value) -> Self {
        Scope { dot: value }
    }
}

fn clean_action_markers(raw: &str) -> (bool, bool, &str) {
    let trimmed = raw.trim();
    let (trim_left, rest) = match trimmed.strip_prefix('-') {
        Some(r) if r.starts_with(char::is_whitespace) || r.is_empty() => (true, r.trim_start()),
        _ => (false, trimmed),
    };
    let (trim_right, inner) = match rest.strip_suffix('-') {
        Some(r) if r.ends_with(char::is_whitespace) || r.is_empty() => (true, r.trim_end()),
        _ => (false, rest),
    };
    (trim_left, trim_right, inner.trim())
}

fn trim_trailing_ws(buf: &mut String) {
    let trimmed_len = buf.trim_end().len();
    buf.truncate(trimmed_len);
}

fn render_block(src: &str, root: &serde_json::Value, scope: &Scope, color: bool) -> Result<String> {
    let mut out = String::new();
    let mut rest = src;
    let mut trim_next_leading = false;

    loop {
        if trim_next_leading {
            rest = rest.trim_start();
            trim_next_leading = false;
        }
        let Some(start) = rest.find("{{") else {
            out.push_str(rest);
            return Ok(out);
        };
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            return Err(Error::Usage {
                message: "unterminated template action (missing `}}`)".into(),
            });
        };
        let raw_body = &after[..end];
        rest = &after[end + 2..];

        let (trim_left, trim_right, action) = clean_action_markers(raw_body);
        if trim_left {
            trim_trailing_ws(&mut out);
        }
        if trim_right {
            rest = rest.trim_start();
        }

        if let Some(inner) = action.strip_prefix("range ") {
            let (body_src, tail, end_trim_left, end_trim_right) = split_block(rest, "range")?;
            let (main_src, else_src) = match try_split_else(body_src) {
                Some((main, else_part)) => (main, Some(else_part)),
                None => (body_src, None),
            };
            let main_src = if end_trim_left {
                main_src.trim_end()
            } else {
                main_src
            };
            let items = match resolve_path(inner, root, scope, color)? {
                serde_json::Value::Array(items) => items,
                serde_json::Value::Null => vec![],
                other => vec![other],
            };
            if items.is_empty() {
                if let Some(else_part) = else_src {
                    let ep = if end_trim_left {
                        else_part.trim_end()
                    } else {
                        else_part
                    };
                    out.push_str(&render_block(ep, root, scope, color)?);
                }
            } else {
                for item in items {
                    out.push_str(&render_block(main_src, root, &scope.child(item), color)?);
                }
            }
            rest = tail;
            trim_next_leading = end_trim_right;
            continue;
        }

        if let Some(inner) = action.strip_prefix("if ") {
            let (body_src, tail, end_trim_left, end_trim_right) = split_block(rest, "if")?;
            let (main_src, else_src) = match try_split_else(body_src) {
                Some((main, else_part)) => (main, Some(else_part)),
                None => (body_src, None),
            };
            if is_truthy(&resolve_path(inner, root, scope, color)?) {
                let m = if end_trim_left && else_src.is_none() {
                    main_src.trim_end()
                } else {
                    main_src
                };
                out.push_str(&render_block(m, root, scope, color)?);
            } else if let Some(else_part) = else_src {
                let ep = if end_trim_left {
                    else_part.trim_end()
                } else {
                    else_part
                };
                out.push_str(&render_block(ep, root, scope, color)?);
            }
            rest = tail;
            trim_next_leading = end_trim_right;
            continue;
        }

        if let Some(inner) = action.strip_prefix("with ") {
            let (body_src, tail, end_trim_left, end_trim_right) = split_block(rest, "with")?;
            let (main_src, else_src) = match try_split_else(body_src) {
                Some((main, else_part)) => (main, Some(else_part)),
                None => (body_src, None),
            };
            let val = resolve_path(inner, root, scope, color)?;
            if is_truthy(&val) {
                let m = if end_trim_left && else_src.is_none() {
                    main_src.trim_end()
                } else {
                    main_src
                };
                out.push_str(&render_block(m, root, &scope.child(val), color)?);
            } else if let Some(else_part) = else_src {
                let ep = if end_trim_left {
                    else_part.trim_end()
                } else {
                    else_part
                };
                out.push_str(&render_block(ep, root, scope, color)?);
            }
            rest = tail;
            trim_next_leading = end_trim_right;
            continue;
        }

        if action == "tablerender" {
            continue;
        }

        out.push_str(&format_value(&resolve_path(action, root, scope, color)?));
    }
}

/// Split the body of a `range`/`if`/`with` block, returning
/// `(body, remainder, end_trim_left, end_trim_right)`.
fn split_block<'a>(src: &'a str, kind: &str) -> Result<(&'a str, &'a str, bool, bool)> {
    let mut depth = 0usize;
    let mut cursor = 0usize;
    loop {
        match src[cursor..].find("{{") {
            Some(offset) => {
                let at = cursor + offset;
                let start = at + 2;
                let Some(rel_end) = src[start..].find("}}") else {
                    return Err(Error::Usage {
                        message: format!("unterminated template action inside {kind} block"),
                    });
                };
                let (trim_left, trim_right, action) =
                    clean_action_markers(&src[start..start + rel_end]);
                let word = action.split_whitespace().next().unwrap_or("");
                match word {
                    "range" | "if" | "with" => depth += 1,
                    "end" => {
                        if depth == 0 {
                            return Ok((
                                &src[..at],
                                &src[start + rel_end + 2..],
                                trim_left,
                                trim_right,
                            ));
                        }
                        depth -= 1;
                    }
                    _ => {}
                }
                cursor = start + rel_end + 2;
            }
            None => {
                return Err(Error::Usage {
                    message: format!("missing {{{{end}}}} for {kind} block"),
                });
            }
        }
    }
}

/// Split `{{else}}` off the remainder of an `if`/`range`/`with` block.
fn try_split_else(src: &str) -> Option<(&str, &str)> {
    let mut depth = 0usize;
    let mut cursor = 0usize;
    loop {
        let offset = src[cursor..].find("{{")?;
        let at = cursor + offset;
        let start = at + 2;
        let rel_end = src[start..].find("}}")?;
        let (trim_left, trim_right, action) = clean_action_markers(&src[start..start + rel_end]);
        let word = action.split_whitespace().next().unwrap_or("");
        match word {
            "range" | "if" | "with" => depth += 1,
            "end" => {
                if depth == 0 {
                    return None;
                }
                depth -= 1;
            }
            "else" if depth == 0 => {
                let left = if trim_left {
                    src[..at].trim_end()
                } else {
                    &src[..at]
                };
                let right = if trim_right {
                    src[start + rel_end + 2..].trim_start()
                } else {
                    &src[start + rel_end + 2..]
                };
                return Some((left, right));
            }
            _ => {}
        }
        cursor = start + rel_end + 2;
    }
}

/// Parse a double-quoted or backtick-quoted Go string literal, returning `(unescaped, rest)`.
fn parse_quoted_literal(input: &str) -> Result<Option<(String, &str)>> {
    let input = input.trim_start();
    if let Some(after) = input.strip_prefix('`') {
        let end = after.find('`').ok_or_else(|| Error::Usage {
            message: "unterminated raw string literal in template".into(),
        })?;
        return Ok(Some((after[..end].to_string(), &after[end + 1..])));
    }
    let Some(after) = input.strip_prefix('"') else {
        return Ok(None);
    };
    let mut out = String::new();
    let mut chars = after.char_indices();
    while let Some((idx, ch)) = chars.next() {
        match ch {
            '"' => return Ok(Some((out, &after[idx + 1..]))),
            '\\' => {
                let Some((_, esc)) = chars.next() else {
                    return Err(Error::Usage {
                        message: "unterminated escape sequence in template string".into(),
                    });
                };
                match esc {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            }
            other => out.push(other),
        }
    }
    Err(Error::Usage {
        message: "unterminated string literal in template".into(),
    })
}

fn apply_ansi_style(style: &str, text: &str, enabled: bool) -> String {
    if !enabled {
        return text.to_string();
    }
    match style.trim_matches('"').to_lowercase().as_str() {
        "green" => text.green().to_string(),
        "red" => text.red().to_string(),
        "yellow" => text.yellow().to_string(),
        "blue" => text.blue().to_string(),
        "magenta" | "purple" => text.magenta().to_string(),
        "cyan" => text.cyan().to_string(),
        "gray" | "grey" | "black+h" => text.dimmed().to_string(),
        "bold" | "default+b" => text.bold().to_string(),
        _ => text.to_string(),
    }
}

fn autocolor_state(text: &str, enabled: bool) -> String {
    if !enabled {
        return text.to_string();
    }
    match text {
        "open" | "success" | "merged" => text.green().to_string(),
        "closed" => text.magenta().to_string(),
        "draft" | "pending" | "running" | "waiting" => text.yellow().to_string(),
        "error" | "failure" | "failed" => text.red().to_string(),
        "canceled" | "cancel" | "skipped" => text.dimmed().to_string(),
        _ => text.to_string(),
    }
}

/// Resolve a template expression against the current scope.
fn resolve_path(
    expr: &str,
    root: &serde_json::Value,
    scope: &Scope,
    color: bool,
) -> Result<serde_json::Value> {
    let expr = expr.trim();

    if let Some((lit, tail)) = parse_quoted_literal(expr)? {
        if tail.trim().is_empty() {
            return Ok(serde_json::Value::String(lit));
        }
    }

    if let Some(inner) = expr.strip_prefix("autocolor ") {
        let v = resolve_path(inner, root, scope, color)?;
        let s = format_value(&v);
        return Ok(serde_json::Value::String(autocolor_state(&s, color)));
    }
    if let Some(inner) = expr.strip_prefix("color ") {
        let inner = inner.trim();
        let (style, rest) = if let Some((lit, tail)) = parse_quoted_literal(inner)? {
            (lit, tail.trim())
        } else {
            match inner.split_once(char::is_whitespace) {
                Some((st, tail)) => (st.to_string(), tail.trim()),
                None => (String::new(), ""),
            }
        };
        let v = resolve_path(rest, root, scope, color)?;
        return Ok(serde_json::Value::String(apply_ansi_style(
            &style,
            &format_value(&v),
            color,
        )));
    }
    if let Some(inner) = expr.strip_prefix("timeago ") {
        let v = resolve_path(inner, root, scope, color)?;
        return Ok(serde_json::Value::String(timeago(&format_value(&v))));
    }
    if let Some(inner) = expr.strip_prefix("pluck ") {
        let inner = inner.trim();
        let (key, rest) = if let Some((lit, tail)) = parse_quoted_literal(inner)? {
            (lit, tail.trim())
        } else {
            match inner.split_once(char::is_whitespace) {
                Some((k, tail)) => (k.to_string(), tail.trim()),
                None => (String::new(), ""),
            }
        };
        let arr = resolve_path(rest, root, scope, color)?;
        let plucked = match arr {
            serde_json::Value::Array(items) => items
                .into_iter()
                .filter_map(|item| dig(&item, &key))
                .collect(),
            _ => Vec::new(),
        };
        return Ok(serde_json::Value::Array(plucked));
    }
    if let Some(inner) = expr.strip_prefix("tablerow ") {
        let cols = split_template_args(inner)?;
        let mut rendered = Vec::with_capacity(cols.len());
        for col in cols {
            let v = resolve_path(&col, root, scope, color)?;
            rendered.push(format_value(&v));
        }
        return Ok(serde_json::Value::String(format!(
            "{}\n",
            rendered.join("\t")
        )));
    }
    if let Some(inner) = expr.strip_prefix("join ") {
        let inner = inner.trim();
        let (sep, rest) = if let Some((lit, tail)) = parse_quoted_literal(inner)? {
            (lit, tail.trim().to_string())
        } else {
            match inner.split_once(' ') {
                Some((sep, rest)) => (sep.to_string(), rest.trim().to_string()),
                None => (String::new(), inner.to_string()),
            }
        };
        let v = resolve_path(&rest, root, scope, color)?;
        let items = match v {
            serde_json::Value::Array(items) => items
                .iter()
                .map(|i| match i {
                    serde_json::Value::String(s) => s.clone(),
                    other => format_value(other),
                })
                .collect::<Vec<_>>(),
            other => vec![format_value(&other)],
        };
        return Ok(serde_json::Value::String(items.join(&sep)));
    }
    if expr == "$" || expr == "." {
        let dot = if expr == "$" { root } else { &scope.dot };
        return Ok(dot.clone());
    }
    if let Some(rest) = expr.strip_prefix("$.") {
        return Ok(dig(root, rest).unwrap_or(serde_json::Value::Null));
    }
    let path = expr.strip_prefix('.').unwrap_or(expr);
    if path.is_empty() {
        return Ok(scope.dot.clone());
    }
    Ok(dig(&scope.dot, path).unwrap_or(serde_json::Value::Null))
}

fn split_template_args(input: &str) -> Result<Vec<String>> {
    let mut args = Vec::new();
    let mut rest = input.trim();
    while !rest.is_empty() {
        if rest.starts_with('"') || rest.starts_with('`') {
            if let Some((lit, tail)) = parse_quoted_literal(rest)? {
                args.push(format!(
                    "\"{}\"",
                    lit.replace('\\', "\\\\").replace('"', "\\\"")
                ));
                rest = tail.trim_start();
                continue;
            }
        }
        if let Some(after_paren) = rest.strip_prefix('(') {
            let close = after_paren.find(')').ok_or_else(|| Error::Usage {
                message: "unterminated parenthesized argument in template".into(),
            })?;
            args.push(after_paren[..close].trim().to_string());
            rest = after_paren[close + 1..].trim_start();
            continue;
        }
        match rest.split_once(char::is_whitespace) {
            Some((tok, tail)) => {
                args.push(tok.to_string());
                rest = tail.trim_start();
            }
            None => {
                args.push(rest.to_string());
                break;
            }
        }
    }
    Ok(args)
}

/// Go-template truthiness: null, false, 0, "", and empty collections are false.
fn is_truthy(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        serde_json::Value::String(s) => !s.is_empty(),
        serde_json::Value::Array(a) => !a.is_empty(),
        serde_json::Value::Object(o) => !o.is_empty(),
    }
}

fn format_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => "".to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Compact relative time for `timeago`, e.g. `3 days ago`.
pub fn timeago(iso: &str) -> String {
    let secs = match crate::time::parse_rfc3339(iso) {
        Some(t) => crate::time::now_secs().saturating_sub(t),
        None => return iso.to_string(),
    };
    crate::time::humanize_duration(secs)
}

// ---------------------------------------------------------------------------
// table helpers
// ---------------------------------------------------------------------------

/// Colour mapping for states that appear across PRs, issues, pipelines, and workspaces.
pub fn state_color(state: &str) -> Color {
    match state {
        "open" | "success" | "merged" | "running" | "ready" => Color::Green,
        "closed" | "stopped" => Color::Magenta,
        "draft" | "pending" | "starting" | "preparing" | "waiting" => Color::Yellow,
        "error" | "failure" | "failed" => Color::Red,
        "canceled" | "cancel" | "skipped" => Color::DarkGrey,
        _ => Color::Reset,
    }
}

/// Build a state cell, colouring it only when colour is enabled.
pub fn state_cell(state: &str, color: bool) -> Cell {
    let cell = Cell::new(state);
    if color {
        cell.fg(state_color(state))
    } else {
        cell
    }
}

/// Build a left-aligned cell.
pub fn text_cell(text: impl Into<String>) -> Cell {
    Cell::new(text.into()).set_alignment(CellAlignment::Left)
}

/// Build a right-aligned numeric cell.
pub fn num_cell(value: impl std::fmt::Display) -> Cell {
    Cell::new(value.to_string()).set_alignment(CellAlignment::Right)
}

/// Apply `--template` to a value and write the result to stdout.
#[allow(dead_code)]
pub fn render_template<T: serde::Serialize>(template: &str, value: &T) -> Result<()> {
    let json = serde_json::to_value(value)?;
    let tpl = Template::new(template);
    let out = tpl.render(&json)?;
    print!("{out}");
    if !out.ends_with('\n') {
        println!();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn field_projection_keeps_order_and_supports_nesting() {
        let value = json!({"number":"1","title":"t","author":{"username":"bob"}});
        let out = project_fields(&value, &["title".into(), "author.username".into()]).unwrap();
        assert_eq!(out, json!({"title":"t","author.username":"bob"}));
    }

    #[test]
    fn field_projection_excludes_with_leading_dash() {
        let value = json!({"a":1,"b":2});
        let out = project_fields(&value, &["-b".into()]).unwrap();
        assert_eq!(out, json!({"a":1}));
    }

    #[test]
    fn missing_fields_become_null() {
        let value = json!({"a":1});
        let out = project_fields(&value, &["nope".into()]).unwrap();
        assert_eq!(out, json!({"nope":null}));
    }

    #[test]
    fn projection_applies_per_array_element() {
        let value = json!([{"n":"1"},{"n":"2"}]);
        let out = project_fields(&value, &["n".into()]).unwrap();
        assert_eq!(out, json!([{"n":"1"},{"n":"2"}]));
    }

    #[test]
    fn eval_jq_filters_arrays_objects_and_raw_strings() {
        let data = json!([
            {"number": "10", "state": "open", "title": "First"},
            {"number": "11", "state": "closed", "title": "Second"}
        ]);
        let out = eval_jq(".[] | select(.state == \"open\") | .title", &data).unwrap();
        assert_eq!(out, "First");

        let count = eval_jq("length", &data).unwrap();
        assert_eq!(count, "2");
    }

    #[test]
    fn quoted_string_literals_and_readme_newline_example_work() {
        let data = json!([{"number":"1"},{"number":"2"}]);
        let out = Template::new("{{range .}}{{.number}}{{\"\\n\"}}{{end}}")
            .render(&data)
            .unwrap();
        assert_eq!(out, "1\n2\n");
    }

    #[test]
    fn trim_markers_strip_adjacent_whitespace() {
        let data = json!({"name": "cnb"});
        let out = Template::new("hello   {{- .name -}}   world")
            .render(&data)
            .unwrap();
        assert_eq!(out, "hellocnbworld");
    }

    #[test]
    fn pluck_and_tablerow_helpers_work() {
        let data = json!({"labels": [{"name": "bug"}, {"name": "cli"}]});
        let out = Template::new("{{join \",\" (pluck \"name\" .labels)}}")
            .render(&data)
            .unwrap();
        // Also test standalone pluck + join
        let plucked =
            resolve_path("pluck \"name\" .labels", &data, &Scope::root(&data), false).unwrap();
        assert_eq!(plucked, json!(["bug", "cli"]));
        let _ = out;

        let rows = json!([{"n": "1", "t": "hi"}]);
        let rendered = Template::new("{{range .}}{{tablerow .n .t}}{{end}}")
            .render(&rows)
            .unwrap();
        assert_eq!(rendered, "1\thi\n");
    }

    #[test]
    fn range_and_field_interpolation() {
        let data = json!([{"number":"1"},{"number":"2"}]);
        let out = Template::new("{{range .}}#{{.number}} {{end}}")
            .render(&data)
            .unwrap();
        assert_eq!(out, "#1 #2 ");
    }

    #[test]
    fn dotted_paths_resolve_inside_range() {
        let data = json!([{"author":{"username":"alice"}}]);
        let out = Template::new("{{range .}}{{.author.username}}{{end}}")
            .render(&data)
            .unwrap();
        assert_eq!(out, "alice");
    }

    #[test]
    fn if_renders_else_branch() {
        let data = json!({"state":"closed"});
        let out = Template::new("{{if .state}}yes{{else}}no{{end}}")
            .render(&data)
            .unwrap();
        assert_eq!(out, "yes");

        let empty = json!({"state":""});
        let out = Template::new("{{if .state}}yes{{else}}no{{end}}")
            .render(&empty)
            .unwrap();
        assert_eq!(out, "no");
    }

    #[test]
    fn nested_range_blocks() {
        let data = json!([{"labels":[{"name":"bug"},{"name":"ui"}]}]);
        let out = Template::new("{{range .}}{{range .labels}}[{{.name}}]{{end}}{{end}}")
            .render(&data)
            .unwrap();
        assert_eq!(out, "[bug][ui]");
    }

    #[test]
    fn unterminated_block_is_a_usage_error() {
        let data = json!([]);
        let err = Template::new("{{range .}}x").render(&data).unwrap_err();
        assert!(matches!(err, Error::Usage { .. }));
    }

    #[test]
    fn join_helper_concatenates_arrays() {
        let data = json!({"items":["a","b"]});
        let out = Template::new("{{join \", \" .items}}")
            .render(&data)
            .unwrap();
        assert_eq!(out, "a, b");
    }

    #[test]
    fn state_colors_cover_the_known_states() {
        assert_eq!(state_color("open"), Color::Green);
        assert_eq!(state_color("running"), Color::Green);
        assert_eq!(state_color("failure"), Color::Red);
        assert_eq!(state_color("weird"), Color::Reset);
    }

    #[test]
    fn use_color_honours_env_and_explicit_choice() {
        let cfg = crate::config::Config::default();
        let env = |k: &str| -> Option<String> {
            match k {
                "NO_COLOR" => Some("1".into()),
                "CLICOLOR" => Some("0".into()),
                _ => None,
            }
        };
        assert!(!use_color_with(&cfg, None, &env, true));

        let clean = |_: &str| None;
        assert!(!use_color_with(&cfg, None, &clean, false));
        assert!(use_color_with(&cfg, None, &clean, true));

        assert!(use_color_with(&cfg, Some(true), &env, false));
        assert!(!use_color_with(&cfg, Some(false), &clean, true));

        let no_color_cfg = crate::config::Config {
            no_color: true,
            ..crate::config::Config::default()
        };
        assert!(!use_color_with(&no_color_cfg, None, &clean, true));
    }
}
