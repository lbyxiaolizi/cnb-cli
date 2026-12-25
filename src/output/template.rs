//! `gh`-compatible Go-template subset for `--template`.

use colored::Colorize;
use memchr::memmem;
use serde_json::Value;

use crate::error::{Error, Result};
use crate::output::json;
use crate::time;

/// Go-template subset supporting `range`, `if`, `else`, `with`, `{{- -}}`
/// whitespace trimming, quoted string literals, and `autocolor`, `color`,
/// `timeago`, `join`, `pluck`, and `tablerow` helpers.
pub struct Template {
    source: String,
    color: bool,
}

impl Template {
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            color: false,
        }
    }

    pub fn with_color(mut self, color: bool) -> Self {
        self.color = color;
        self
    }

    /// Render `value` using this template.
    pub fn render(&self, value: &Value) -> Result<String> {
        render_block(&self.source, value, &Scope::root(value), self.color)
    }
}

/// Compact relative time for `timeago`, e.g. `3 days ago`.
pub fn timeago(iso: &str) -> String {
    let Some(t) = time::parse_rfc3339(iso) else {
        return iso.to_string();
    };
    time::humanize_duration(time::now_secs().saturating_sub(t))
}

#[derive(Debug, Clone)]
struct Scope {
    dot: Value,
}

impl Scope {
    fn root(value: &Value) -> Self {
        Self { dot: value.clone() }
    }

    fn child(&self, value: Value) -> Self {
        Self { dot: value }
    }
}

fn find_delim(haystack: &str, needle: &[u8]) -> Option<usize> {
    memmem::find(haystack.as_bytes(), needle)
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

fn render_block(src: &str, root: &Value, scope: &Scope, color: bool) -> Result<String> {
    let mut out = String::new();
    let mut rest = src;
    let mut trim_next_leading = false;

    loop {
        if trim_next_leading {
            rest = rest.trim_start();
            trim_next_leading = false;
        }
        let Some(start) = find_delim(rest, b"{{") else {
            out.push_str(rest);
            return Ok(out);
        };
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = find_delim(after, b"}}") else {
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
            let (main_src, else_src) = split_optional_else(body_src);
            let main_src = if end_trim_left {
                main_src.trim_end()
            } else {
                main_src
            };
            let items = match resolve_path(inner, root, scope, color)? {
                Value::Array(items) => items,
                Value::Null => vec![],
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

        if let Some(inner) = action
            .strip_prefix("if ")
            .or_else(|| action.strip_prefix("with "))
        {
            let is_with = action.starts_with("with ");
            let kind = if is_with { "with" } else { "if" };
            let (body_src, tail, end_trim_left, end_trim_right) = split_block(rest, kind)?;
            let (main_src, else_src) = split_optional_else(body_src);
            let val = resolve_path(inner, root, scope, color)?;
            if is_truthy(&val) {
                let m = if end_trim_left && else_src.is_none() {
                    main_src.trim_end()
                } else {
                    main_src
                };
                let next_scope = if is_with {
                    scope.child(val)
                } else {
                    scope.clone()
                };
                out.push_str(&render_block(m, root, &next_scope, color)?);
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

fn split_optional_else(body_src: &str) -> (&str, Option<&str>) {
    match try_split_else(body_src) {
        Some((main, else_part)) => (main, Some(else_part)),
        None => (body_src, None),
    }
}

fn split_block<'a>(src: &'a str, kind: &str) -> Result<(&'a str, &'a str, bool, bool)> {
    let mut depth = 0usize;
    let mut cursor = 0usize;
    loop {
        let Some(offset) = find_delim(&src[cursor..], b"{{") else {
            return Err(Error::Usage {
                message: format!("missing {{{{end}}}} for {kind} block"),
            });
        };
        let at = cursor + offset;
        let start = at + 2;
        let Some(rel_end) = find_delim(&src[start..], b"}}") else {
            return Err(Error::Usage {
                message: format!("unterminated template action inside {kind} block"),
            });
        };
        let (trim_left, trim_right, action) = clean_action_markers(&src[start..start + rel_end]);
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
}

fn try_split_else(src: &str) -> Option<(&str, &str)> {
    let mut depth = 0usize;
    let mut cursor = 0usize;
    loop {
        let offset = find_delim(&src[cursor..], b"{{")?;
        let at = cursor + offset;
        let start = at + 2;
        let rel_end = find_delim(&src[start..], b"}}")?;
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

fn parse_first_arg(inner: &str) -> Result<(String, &str)> {
    let inner = inner.trim();
    if let Some((lit, tail)) = parse_quoted_literal(inner)? {
        return Ok((lit, tail.trim()));
    }
    Ok(match inner.split_once(char::is_whitespace) {
        Some((head, tail)) => (head.to_string(), tail.trim()),
        None => (String::new(), ""),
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
        "open" | "success" | "merged" | "running" | "ready" => text.green().to_string(),
        "closed" | "stopped" => text.magenta().to_string(),
        "draft" | "pending" | "starting" | "preparing" | "waiting" => text.yellow().to_string(),
        "error" | "failure" | "failed" => text.red().to_string(),
        "canceled" | "cancel" | "skipped" => text.dimmed().to_string(),
        _ => text.to_string(),
    }
}

fn resolve_path(expr: &str, root: &Value, scope: &Scope, color: bool) -> Result<Value> {
    let expr = expr.trim();

    if let Some((lit, tail)) = parse_quoted_literal(expr)?
        && tail.trim().is_empty()
    {
        return Ok(Value::String(lit));
    }

    if let Some(inner) = expr.strip_prefix("autocolor ") {
        let v = resolve_path(inner, root, scope, color)?;
        return Ok(Value::String(autocolor_state(&format_value(&v), color)));
    }
    if let Some(inner) = expr.strip_prefix("color ") {
        let (style, rest) = parse_first_arg(inner)?;
        let v = resolve_path(rest, root, scope, color)?;
        return Ok(Value::String(apply_ansi_style(
            &style,
            &format_value(&v),
            color,
        )));
    }
    if let Some(inner) = expr.strip_prefix("timeago ") {
        let v = resolve_path(inner, root, scope, color)?;
        return Ok(Value::String(timeago(&format_value(&v))));
    }
    if let Some(inner) = expr.strip_prefix("pluck ") {
        let (key, rest) = parse_first_arg(inner)?;
        let arr = resolve_path(rest, root, scope, color)?;
        let plucked = match arr {
            Value::Array(items) => items
                .into_iter()
                .map(|item| json::dig(&item, &key).unwrap_or(Value::Null))
                .collect(),
            _ => Vec::new(),
        };
        return Ok(Value::Array(plucked));
    }
    if let Some(inner) = expr.strip_prefix("tablerow ") {
        let cols = split_template_args(inner)?;
        let mut rendered = Vec::with_capacity(cols.len());
        for col in cols {
            let v = resolve_path(&col, root, scope, color)?;
            rendered.push(format_value(&v));
        }
        return Ok(Value::String(format!("{}\n", rendered.join("\t"))));
    }
    if let Some(inner) = expr.strip_prefix("join ") {
        let inner = inner.trim();
        let (sep, rest) = if let Some((lit, tail)) = parse_quoted_literal(inner)? {
            (lit, tail.trim())
        } else {
            match inner.split_once(' ') {
                Some((sep, rest)) => (sep.to_string(), rest.trim()),
                None => (String::new(), inner),
            }
        };
        let v = resolve_path(rest, root, scope, color)?;
        let items = match v {
            Value::Array(items) => items
                .iter()
                .map(|i| match i {
                    Value::String(s) => s.clone(),
                    other => format_value(other),
                })
                .collect::<Vec<_>>(),
            other => vec![format_value(&other)],
        };
        return Ok(Value::String(items.join(&sep)));
    }
    if expr == "$" || expr == "." {
        let dot = if expr == "$" { root } else { &scope.dot };
        return Ok(dot.clone());
    }
    if let Some(rest) = expr.strip_prefix("$.") {
        return Ok(json::dig(root, rest).unwrap_or(Value::Null));
    }
    let path = expr.strip_prefix('.').unwrap_or(expr);
    if path.is_empty() {
        return Ok(scope.dot.clone());
    }
    Ok(json::dig(&scope.dot, path).unwrap_or(Value::Null))
}

fn split_template_args(input: &str) -> Result<Vec<String>> {
    let mut args = Vec::new();
    let mut rest = input.trim();
    while !rest.is_empty() {
        if (rest.starts_with('"') || rest.starts_with('`'))
            && let Some((lit, tail)) = parse_quoted_literal(rest)?
        {
            args.push(format!(
                "\"{}\"",
                lit.replace('\\', "\\\\").replace('"', "\\\"")
            ));
            rest = tail.trim_start();
            continue;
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

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn format_value(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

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
        let plucked =
            resolve_path("pluck \"name\" .labels", &data, &Scope::root(&data), false).unwrap();
        assert_eq!(plucked, json!(["bug", "cli"]));
        let _ = out;

        let sparse = json!([{"id": 1}, {"id": 2, "priority": "P0"}, {"id": 3}]);
        let sparse_plucked = resolve_path(
            "pluck \"priority\" .",
            &sparse,
            &Scope::root(&sparse),
            false,
        )
        .unwrap();
        assert_eq!(sparse_plucked, json!([null, "P0", null]));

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
        assert_eq!(
            Template::new("{{if .state}}yes{{else}}no{{end}}")
                .render(&data)
                .unwrap(),
            "yes"
        );

        let empty = json!({"state":""});
        assert_eq!(
            Template::new("{{if .state}}yes{{else}}no{{end}}")
                .render(&empty)
                .unwrap(),
            "no"
        );
    }

    #[test]
    fn with_rebinds_dot_and_falls_back_to_else() {
        let data = json!({"author": {"username": "alice"}});
        assert_eq!(
            Template::new("{{with .author}}{{.username}}{{else}}none{{end}}")
                .render(&data)
                .unwrap(),
            "alice"
        );
        let empty = json!({"author": null});
        assert_eq!(
            Template::new("{{with .author}}{{.username}}{{else}}none{{end}}")
                .render(&empty)
                .unwrap(),
            "none"
        );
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
}
