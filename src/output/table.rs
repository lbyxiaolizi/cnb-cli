//! Table cell styling and printing helpers backed by `comfy-table`.

use std::fmt::Display;
use std::io::{self, IsTerminal, Write};

use comfy_table::{Cell, CellAlignment, Color, Table};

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

pub(crate) fn print_table(table: &Table) {
    let text = table.to_string();
    if !io::stdout().is_terminal() {
        println!("{text}");
        return;
    }
    let mut stdout = io::stdout();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.write_all(b"\n");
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
}
