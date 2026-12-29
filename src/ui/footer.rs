//! Footer bar rendering.

use crate::app::App;
use crate::theme;
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

pub fn draw_footer(f: &mut Frame, app: &App, area: Rect) {
    // Left side: model-name · prompt title
    let model = app
        .playground
        .parameters
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let model_display = if model.is_empty() {
        app.current_config().name.clone()
    } else {
        model
    };

    let prompt_name = if app.playground.name.is_empty() {
        "Untitled prompt"
    } else {
        &app.playground.name
    };

    let left_text = format!("{} · {}", model_display, prompt_name);

    // Right side: ctrl+p commands or status
    let right_text = if app.status.is_empty() {
        "ctrl+p commands".to_string()
    } else {
        app.status.clone()
    };

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(area);

    let text_style = Style::default().fg(theme::MUTED);

    f.render_widget(
        Paragraph::new(Line::from(Span::styled(left_text, text_style))),
        cols[0],
    );

    f.render_widget(
        Paragraph::new(Line::from(Span::styled(right_text, text_style)))
            .alignment(Alignment::Right),
        cols[1],
    );
}
