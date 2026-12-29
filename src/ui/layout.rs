//! Main layout computation and drawing.

use crate::app::App;
use crate::state::Overlay;
use crate::theme;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::Style,
    widgets::Block,
    Frame,
};

use super::composer::{draw_chips, draw_composer};
use super::footer::draw_footer;
use super::overlays::{
    draw_add_credential, draw_base_url, draw_credentials, draw_export_dialog, draw_file_dialog,
    draw_getcode, draw_model_editor, draw_palette, draw_param_editor, draw_provider_yaml,
    draw_textarea_overlay,
};
use super::sidebar::draw_sidebar;
use super::transcript::draw_transcript;

/// Sidebar width in columns. Hidden entirely on terminals below 100 wide.
pub const SIDEBAR_WIDTH: u16 = 38;

/// Computed layout areas for mouse hit testing.
#[derive(Default, Clone)]
pub struct AppLayout {
    pub transcript: Rect,
    pub composer: Rect,
    pub chips: Rect,
    pub sidebar: Option<Rect>,
    /// Overlay area if one is open.
    pub overlay: Option<Rect>,
}

pub fn draw(f: &mut Frame, app: &mut App) {
    // Paint the app background across the whole frame first.
    f.render_widget(
        Block::default().style(Style::default().bg(theme::BG)),
        f.area(),
    );

    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(f.area());

    // Sidebar is a fixed-width column on wide terminals, hidden below.
    let (main_area, sidebar_area) = if outer[0].width >= 100 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(30), Constraint::Length(SIDEBAR_WIDTH)])
            .split(outer[0]);
        (cols[0], Some(cols[1]))
    } else {
        (outer[0], None)
    };

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(6),    // transcript
            Constraint::Length(4), // composer
            Constraint::Length(1), // chips
        ])
        .split(main_area);

    // Store layout for mouse handling
    app.layout = AppLayout {
        transcript: rows[0],
        composer: rows[1],
        chips: rows[2],
        sidebar: sidebar_area,
        overlay: None,
    };

    draw_transcript(f, app, rows[0]);
    draw_composer(f, app, rows[1]);
    draw_chips(f, app, rows[2]);
    if let Some(side) = sidebar_area {
        draw_sidebar(f, app, side);
    }
    draw_footer(f, app, outer[1]);

    if let Some(ref overlay) = app.overlay {
        match overlay {
            Overlay::FileDialog => {
                let area = draw_file_dialog(f, app);
                app.layout.overlay = Some(area);
            }
            Overlay::Export => {
                let area = draw_export_dialog(f, app);
                app.layout.overlay = Some(area);
            }
            Overlay::Palette => {
                let area = draw_palette(f, app);
                app.layout.overlay = Some(area);
            }
            Overlay::GetCode => {
                let area = draw_getcode(f, app);
                app.layout.overlay = Some(area);
            }
            Overlay::ProviderYaml => {
                let area = draw_provider_yaml(f, app);
                app.layout.overlay = Some(area);
            }
            Overlay::BaseUrl => {
                let area = draw_base_url(f, app);
                app.layout.overlay = Some(area);
            }
            Overlay::Model => {
                let area = draw_model_editor(f, app);
                app.layout.overlay = Some(area);
            }
            Overlay::System => {
                let area = draw_textarea_overlay(
                    f,
                    &mut app.system_textarea,
                    "System instructions  (Esc applies · tone and style for the model)",
                    70,
                    60,
                );
                app.layout.overlay = Some(area);
            }
            Overlay::AddTool => {
                let area = draw_textarea_overlay(
                    f,
                    &mut app.tool_textarea,
                    "Add tool  (YAML: name, description, parameters) · Ctrl+T add · Esc cancel",
                    70,
                    70,
                );
                app.layout.overlay = Some(area);
            }
            Overlay::Schema => {
                let area = draw_textarea_overlay(
                    f,
                    &mut app.schema_textarea,
                    "Structured output schema  (YAML) · Ctrl+S set (empty clears) · Esc cancel",
                    70,
                    70,
                );
                app.layout.overlay = Some(area);
            }
            Overlay::EditParam(key) => {
                let key = key.clone();
                let area = draw_param_editor(f, app, &key);
                app.layout.overlay = Some(area);
            }
            Overlay::Credentials => {
                let area = draw_credentials(f, app);
                app.layout.overlay = Some(area);
            }
            Overlay::AddCredential => {
                let area = draw_add_credential(f, app);
                app.layout.overlay = Some(area);
            }
            Overlay::ToolResult => {
                let name = app
                    .tool_result_name
                    .clone()
                    .unwrap_or_else(|| "tool".to_string());
                let area = draw_textarea_overlay(
                    f,
                    &mut app.tool_result_textarea,
                    &format!(
                        "Tool result for `{}`  (Enter sends & continues · Ctrl+J newline · Esc cancel)",
                        name
                    ),
                    70,
                    50,
                );
                app.layout.overlay = Some(area);
            }
        }
    }
}
