//! Table cell styling and printing helpers backed by `comfy-table`.

use std::fmt::Display;
use std::io::{self, Write};

use comfy_table::{Cell, CellAlignment, Color, Row, Table};

/// Color mapping for states shared across PRs, issues, pipelines, and workspaces.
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

/// Build a state cell, coloring it only when `color` is enabled.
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
pub fn num_cell(value: impl Display) -> Cell {
    Cell::new(value.to_string()).set_alignment(CellAlignment::Right)
}

fn sanitize_tsv_cell(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    let _ = chars.next();
                }
                out.push(' ');
            }
            '\t' | '\n' => out.push(' '),
            c if (c as u32) < 0x20 || c == '\x7f' => {}
            other => out.push(other),
        }
    }
    out.trim_end().to_string()
}

fn format_tsv_row(row: &Row) -> String {
    row.cell_iter()
        .map(|cell| sanitize_tsv_cell(&cell.content()))
        .collect::<Vec<_>>()
        .join("\t")
}

/// Render a table as header + tab-separated rows without box borders.
/// Returns an empty string when the table contains zero data rows.
pub fn format_tsv(table: &Table) -> String {
    if table.row_iter().next().is_none() {
        return String::new();
    }
    let mut lines = Vec::new();
    if let Some(header) = table.header() {
        lines.push(format_tsv_row(header));
    }
    for row in table.row_iter() {
        lines.push(format_tsv_row(row));
    }
    lines.join("\n")
}

pub(crate) fn print_pretty(table: &Table) {
    if table.row_iter().next().is_none() {
        return;
    }
    let text = table.to_string();
    if text.is_empty() {
        return;
    }
    let mut stdout = io::stdout();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.write_all(b"\n");
}

pub(crate) fn print_tsv(table: &Table) {
    let text = format_tsv(table);
    if !text.is_empty() {
        println!("{text}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_colors_cover_the_known_states() {
        assert_eq!(state_color("open"), Color::Green);
        assert_eq!(state_color("running"), Color::Green);
        assert_eq!(state_color("failure"), Color::Red);
        assert_eq!(state_color("weird"), Color::Reset);
    }

    #[test]
    fn format_tsv_emits_tabs_without_borders_and_collapses_whitespace() {
        let mut table = Table::new();
        table.set_header(vec!["ID", "TITLE"]);
        assert_eq!(format_tsv(&table), "");

        table.add_row(vec!["1", "line one\r\nline two\trest\0\x07\x1b  "]);
        assert_eq!(format_tsv(&table), "ID\tTITLE\n1\tline one line two rest");
    }
}
