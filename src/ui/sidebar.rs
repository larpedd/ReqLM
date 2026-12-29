//! Sidebar rendering with POST badge, URL, model, parameters, and system prompt.

use crate::app::App;
use crate::config::ParamDef;
use crate::credentials::provider_status_with_creds;
use crate::state::{Focus, RowKind, SidebarRow, ToolToggle};
use crate::theme;
use ratatui::{
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Frame,
};
use serde_json::Value;

const SIDEBAR_URL_ROW_OFFSET: u16 = 2;

pub fn sidebar_url_at_y(area: Rect, y: u16) -> bool {
    let inner = area.inner(Margin {
        horizontal: 1,
        vertical: 1,
    });
    y == inner.y + SIDEBAR_URL_ROW_OFFSET
}

fn header_row(idx: usize, label: &str, open: bool) -> SidebarRow {
    SidebarRow {
        kind: RowKind::Header(idx),
        label: format!("{} {}", if open { "▼" } else { "▸" }, label),
        value: String::new(),
        label_style: Style::default()
            .fg(theme::STRONG)
            .add_modifier(Modifier::BOLD),
        value_style: Style::default(),
    }
}

fn fixed_header_row(label: &str) -> SidebarRow {
    SidebarRow {
        kind: RowKind::Info,
        label: label.to_string(),
        value: String::new(),
        label_style: Style::default()
            .fg(theme::STRONG)
            .add_modifier(Modifier::BOLD),
        value_style: Style::default(),
    }
}

fn toggle_row(kind: ToolToggle, label: &str, on: bool, available: bool) -> SidebarRow {
    let (value, color) = if !available {
        ("n/a".to_string(), theme::FAINT)
    } else if on {
        ("On".to_string(), theme::GREEN)
    } else {
        ("Off".to_string(), theme::FAINT)
    };
    SidebarRow {
        kind: RowKind::Toggle(kind),
        label: label.to_string(),
        value,
        label_style: Style::default().fg(if available { theme::TEXT } else { theme::FAINT }),
        value_style: Style::default().fg(color),
    }
}

/// Current value for a parameter row, with its numeric range folded in so
/// ←/→ bounds are visible the way the old Params panel showed them.
fn short_value(v: &Value, def: &ParamDef) -> String {
    let current = match v.as_str() {
        Some(s) => s.to_string(),
        None => v.to_string(),
    };
    let s = match def.range_str() {
        Some(range) => format!("{} ({})", current, range),
        None => current,
    };
    if s.chars().count() > 18 {
        format!("{}…", s.chars().take(18).collect::<String>())
    } else {
        s
    }
}

/// Flat row list behind the sidebar, shared by drawing and key handling so
/// the cursor and the action always agree on what is selected.
pub fn sidebar_rows(app: &App) -> Vec<SidebarRow> {
    let cfg = app.current_config();
    let mut rows = Vec::new();

    let model = app.current_model();
    let preview = if model.is_empty() {
        "(not set)".to_string()
    } else if model.chars().count() > 30 {
        format!("{}…", model.chars().take(30).collect::<String>())
    } else {
        model
    };
    rows.push(SidebarRow {
        kind: RowKind::Model,
        label: format!("  {}", preview),
        value: String::new(),
        label_style: Style::default().fg(theme::ORANGE),
        value_style: Style::default(),
    });

    // System prompt is always visible and its heading is not selectable.
    rows.push(fixed_header_row("system prompt"));
    let preview = if app.playground.system_prompt.trim().is_empty() {
        "(none)".to_string()
    } else {
        let s = app.playground.system_prompt.replace('\n', " ");
        if s.chars().count() > 30 {
            format!("{}…", s.chars().take(30).collect::<String>())
        } else {
            s
        }
    };
    rows.push(SidebarRow {
        kind: RowKind::System,
        label: format!("  {}", preview),
        value: String::new(),
        label_style: Style::default().fg(theme::MUTED),
        value_style: Style::default(),
    });

    // Parameters section (index 0)
    rows.push(header_row(0, "parameters", app.sections_open[0]));
    if app.sections_open[0] {
        for key in cfg.param_keys().into_iter().filter(|key| *key != "model") {
            let def = &cfg.parameters[key];
            let current = app.playground.parameters.get(key).unwrap_or(&def.default);
            rows.push(SidebarRow {
                kind: RowKind::Param(key.to_string()),
                label: key.to_string(),
                value: short_value(current, def),
                label_style: Style::default().fg(theme::TEXT),
                value_style: Style::default().fg(theme::TEXT),
            });
        }
    }

    // Providers section (index 2 - collapsed by default in new structure)
    rows.push(header_row(2, "providers", app.sections_open[2]));
    if app.sections_open[2] {
        for (i, cfg) in app.configs.iter().enumerate() {
            let status = provider_status_with_creds(&cfg.headers, &app.credentials);
            let color = if status == "Connected" {
                theme::GREEN
            } else {
                theme::FAINT
            };
            let label_color = if i == app.current_config {
                theme::BLUE
            } else {
                theme::TEXT
            };
            rows.push(SidebarRow {
                kind: RowKind::Provider(i),
                label: format!("• {}", cfg.name),
                value: status.to_string(),
                label_style: Style::default().fg(label_color),
                value_style: Style::default().fg(color),
            });
        }
    }

    // Tools section (index 3)
    rows.push(header_row(3, "tools", app.sections_open[3]));
    if app.sections_open[3] {
        rows.push(toggle_row(
            ToolToggle::Structured,
            "Structured outputs",
            app.playground.structured_output.is_some(),
            true,
        ));
        rows.push(toggle_row(
            ToolToggle::Functions,
            "Function calling",
            app.playground.tools_enabled,
            true,
        ));
        if app.playground.tools_enabled {
            for (i, t) in app.playground.tools.iter().enumerate() {
                rows.push(SidebarRow {
                    kind: RowKind::Tool(i),
                    label: format!("  ─ {}", t.name),
                    value: String::new(),
                    label_style: Style::default().fg(theme::MUTED),
                    value_style: Style::default(),
                });
            }
            rows.push(SidebarRow {
                kind: RowKind::AddTool,
                label: " + Add tool".into(),
                value: String::new(),
                label_style: Style::default().fg(theme::MUTED),
                value_style: Style::default(),
            });
        }
    }

    rows
}

fn sidebar_line(row: &SidebarRow, selected: bool, width: usize) -> Line<'static> {
    let value_w = row.value.chars().count();
    let label_limit = width.saturating_sub(value_w + 1);
    let label = if row.label.chars().count() > label_limit {
        if label_limit == 0 {
            String::new()
        } else {
            let keep = label_limit - 1;
            format!("{}…", row.label.chars().take(keep).collect::<String>())
        }
    } else {
        row.label.clone()
    };
    let label_w = label.chars().count();
    let pad = width.saturating_sub(label_w + value_w).max(1);
    let line = Line::from(vec![
        Span::styled(label, row.label_style),
        Span::raw(" ".repeat(pad)),
        Span::styled(row.value.clone(), row.value_style),
    ]);
    if selected {
        line.style(Style::default().bg(theme::SELECT))
    } else {
        line
    }
}

pub fn draw_sidebar(f: &mut Frame, app: &mut App, area: Rect) {
    // Left border
    f.render_widget(
        Block::default()
            .borders(Borders::LEFT)
            .border_style(Style::default().fg(theme::BORDER)),
        area,
    );

    let inner = area.inner(Margin {
        horizontal: 1,
        vertical: 1,
    });

    // Split: title area (3 lines for POST badge + URL) + content
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(4), Constraint::Min(1)])
        .split(inner);

    // Draw header: "run settings" title + POST badge + URL
    draw_sidebar_header(f, app, chunks[0]);

    // Draw scrollable content
    draw_sidebar_content(f, app, chunks[1]);
}

fn draw_sidebar_header(f: &mut Frame, app: &App, area: Rect) {
    // Add horizontal padding to match content
    let padded = Rect {
        x: area.x + 1,
        y: area.y,
        width: area.width.saturating_sub(2),
        height: area.height,
    };

    // Title
    let title = Paragraph::new(Line::from(Span::styled(
        "run settings",
        Style::default()
            .fg(theme::STRONG)
            .add_modifier(Modifier::BOLD),
    )));
    f.render_widget(
        title,
        Rect {
            x: padded.x,
            y: padded.y,
            width: padded.width,
            height: 1,
        },
    );

    // POST badge + truncated URL
    let url = app.active_url();
    let url_display = if url.chars().count() > (padded.width as usize).saturating_sub(6) {
        format!(
            "{}…",
            url.chars()
                .take((padded.width as usize).saturating_sub(7))
                .collect::<String>()
        )
    } else {
        url
    };

    let url_line = Line::from(vec![
        Span::styled(
            "POST",
            Style::default()
                .fg(theme::BG)
                .bg(theme::GREEN)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(url_display, Style::default().fg(theme::STRONG)),
    ]);

    f.render_widget(
        Paragraph::new(url_line),
        Rect {
            x: padded.x,
            y: padded.y + SIDEBAR_URL_ROW_OFFSET,
            width: padded.width,
            height: 1,
        },
    );
}

fn draw_sidebar_content(f: &mut Frame, app: &mut App, area: Rect) {
    // Add horizontal padding
    let padded = Rect {
        x: area.x + 1,
        y: area.y,
        width: area.width.saturating_sub(2),
        height: area.height,
    };

    let model_header = Paragraph::new(Line::from(Span::styled(
        "model",
        Style::default()
            .fg(theme::STRONG)
            .add_modifier(Modifier::BOLD),
    )));
    f.render_widget(
        model_header,
        Rect {
            height: 1,
            ..padded
        },
    );
    let rows_area = Rect {
        y: padded.y + 1,
        height: padded.height.saturating_sub(1),
        ..padded
    };

    let rows = sidebar_rows(app);

    // Clamp selection
    if app
        .sidebar_state
        .selected()
        .map(|s| s >= rows.len())
        .unwrap_or(false)
    {
        app.sidebar_state.select(Some(rows.len().saturating_sub(1)));
    }

    // Keep cursor visible
    let height = rows_area.height as usize;
    let sel_line = app.sidebar_state.selected().unwrap_or(0);
    if sel_line < app.sidebar_scroll {
        app.sidebar_scroll = sel_line;
    } else if sel_line + 1 > app.sidebar_scroll + height {
        app.sidebar_scroll = sel_line + 1 - height;
    }

    let focused = app.focus == Focus::Sidebar;

    let mut lines: Vec<Line> = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let selected = focused && app.sidebar_state.selected() == Some(i);
        lines.push(sidebar_line(row, selected, rows_area.width as usize));
    }

    let p = Paragraph::new(lines).scroll((app.sidebar_scroll as u16, 0));
    f.render_widget(p, rows_area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ParamDef, DEFAULT_CONFIGS};
    use serde_json::json;

    #[test]
    fn model_is_first_and_not_duplicated_in_parameters() {
        let mut cfg: crate::config::ApiConfig = serde_yaml::from_str(DEFAULT_CONFIGS[0].1).unwrap();
        cfg.parameters.insert(
            "model".into(),
            ParamDef {
                param_type: "string".into(),
                default: json!("gpt-4o"),
                options: vec!["gpt-4o".into()],
                min: None,
                max: None,
                maps_to: None,
            },
        );
        let app = App::new(vec![cfg]);
        let rows = sidebar_rows(&app);

        assert!(matches!(
            rows.first().map(|row| &row.kind),
            Some(RowKind::Model)
        ));
        assert!(!rows
            .iter()
            .any(|row| matches!(&row.kind, RowKind::Param(key) if key == "model")));
        assert_eq!(rows[0].label, "  gpt-4o");
    }

    #[test]
    fn system_prompt_is_fixed_and_ignores_its_old_collapse_state() {
        let cfg = serde_yaml::from_str(DEFAULT_CONFIGS[0].1).unwrap();
        let mut app = App::new(vec![cfg]);
        app.sections_open[1] = false;
        let rows = sidebar_rows(&app);
        let heading = rows
            .iter()
            .position(|row| row.label == "system prompt")
            .unwrap();

        assert!(matches!(rows[heading].kind, RowKind::Info));
        assert!(matches!(rows[heading + 1].kind, RowKind::System));
        assert_eq!(rows[heading + 1].label, "  (none)");
        assert!(!rows
            .iter()
            .any(|row| matches!(row.kind, RowKind::Header(1))));
    }

    #[test]
    fn sidebar_rows_preserve_full_right_aligned_values() {
        for value in ["No key", "Connected", "On", "Off", "n/a"] {
            let row = SidebarRow {
                kind: RowKind::Info,
                label: "• anthropic".into(),
                value: value.into(),
                label_style: Style::default(),
                value_style: Style::default(),
            };
            let line = sidebar_line(&row, false, 34);
            let text: String = line
                .spans
                .into_iter()
                .map(|span| span.content.into_owned())
                .collect();

            assert_eq!(text.chars().count(), 34);
            assert!(text.ends_with(value), "clipped {value:?}: {text:?}");
        }
    }

    #[test]
    fn long_labels_are_truncated_before_their_values() {
        let row = SidebarRow {
            kind: RowKind::Info,
            label: "• a-provider-name-that-is-much-too-long".into(),
            value: "Connected".into(),
            label_style: Style::default(),
            value_style: Style::default(),
        };
        let line = sidebar_line(&row, false, 34);
        let text: String = line
            .spans
            .into_iter()
            .map(|span| span.content.into_owned())
            .collect();

        assert_eq!(text.chars().count(), 34);
        assert!(text.contains('…'));
        assert!(text.ends_with("Connected"));
    }
}
