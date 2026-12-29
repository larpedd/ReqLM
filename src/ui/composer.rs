//! Composer (input) area and chips rendering.

use crate::app::App;
use crate::theme;
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Margin, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
    Frame,
};

pub fn draw_composer(f: &mut Frame, app: &mut App, area: Rect) {
    let block = Block::default()
        .borders(Borders::NONE)
        .style(Style::default().bg(theme::PANEL));

    let empty = app.textarea.lines().iter().all(|l| l.is_empty());
    if empty && !app.editing {
        let placeholder = Paragraph::new(Span::styled(
            "Start typing a prompt to see what our models can do",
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
    let mut chips = vec![Span::styled(
        "[+] attach",
        Style::default().fg(theme::FAINT),
    )];
    let chip = |text: &str| Span::styled(text.to_string(), Style::default().fg(theme::MUTED));
    if app.playground.tools_enabled && !app.playground.tools.is_empty() {
        chips.push(chip(&format!("  [tools {}]", app.playground.tools.len())));
    }
    if app.playground.structured_output.is_some() {
        chips.push(chip("  [json schema]"));
    }

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(0), Constraint::Length(8)])
        .split(inner);
    f.render_widget(Paragraph::new(Line::from(chips)), cols[0]);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "⏎ run",
            Style::default().fg(theme::FAINT),
        )))
        .alignment(Alignment::Right),
        cols[1],
    );
}
