//! Prompt composer and attachment/tool status chips.

use crate::app::App;
use crate::theme;
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Margin, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
    Frame,
};

/// Prompt composer height: one framed line per input line, clamped so the
/// transcript keeps room on short terminals.
pub fn composer_height(app: &App, total_height: u16) -> u16 {
    let lines = app.textarea.lines().len().clamp(1, 6) as u16;
    let ideal = lines + 2; // top and bottom border
    ideal.clamp(3, total_height.saturating_sub(8).max(3))
}

pub fn draw_composer(f: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == crate::state::Focus::Composer;
    let border_color = if focused {
        theme::BLUE
    } else {
        theme::BORDER
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border_color))
        .style(Style::default().bg(theme::PANEL))
        .title(Span::styled(
            "prompt",
            Style::default().fg(theme::MUTED),
        ));

    let empty = app.textarea.lines().iter().all(|l| l.is_empty());
    if empty && !app.editing {
        let placeholder = Paragraph::new(Span::styled(
            "Ask the model something  (i or Tab to type)",
            Style::default().fg(theme::FAINT),
        ))
        .block(block)
        .wrap(Wrap { trim: true });
        f.render_widget(placeholder, area);
        return;
    }

    app.textarea.set_block(block);
    app.textarea
        .set_style(Style::default().fg(theme::TEXT).bg(theme::PANEL));
    app.textarea.set_cursor_line_style(Style::default());
    app.textarea.set_cursor_style(if app.editing {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        Style::default().add_modifier(Modifier::HIDDEN)
    });
    f.render_widget(&app.textarea, area);
}

pub fn draw_chips(f: &mut Frame, app: &App, area: Rect) {
    let inner = area.inner(Margin {
        horizontal: 1,
        vertical: 0,
    });
    let attach_label = "[+] attach";
    let mut chips = vec![Span::styled(attach_label, Style::default().fg(theme::FAINT))];
    let chip = |text: &str| Span::styled(text.to_string(), Style::default().fg(theme::MUTED));
    if app.playground.tools_enabled && !app.playground.tools.is_empty() {
        chips.push(chip(&format!("  [tools {}]", app.playground.tools.len())));
    }
    if app.playground.structured_output.is_some() {
        chips.push(chip("  [json schema]"));
    }
    if !app.credential_keys().is_empty() || !app.required_credentials().is_empty() {
        let missing: Vec<String> = app
            .required_credentials()
            .into_iter()
            .filter(|name| !app.is_credential_set(name))
            .collect();
        if !missing.is_empty() {
            chips.push(Span::styled(
                format!("  [key missing: {}]", missing.join(", ")),
                Style::default().fg(theme::RED),
            ));
        }
    }

    let run_label = "Enter run";
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(run_label.chars().count() as u16),
        ])
        .split(inner);
    f.render_widget(Paragraph::new(Line::from(chips)), cols[0]);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            run_label,
            Style::default().fg(theme::FAINT),
        )))
        .alignment(Alignment::Right),
        cols[1],
    );
}
