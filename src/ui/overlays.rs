//! File, command, credential, and text-editor overlays.

use crate::app::App;
use crate::theme;
use crate::ui::transcript::wrapped_line_count;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Wrap},
    Frame,
};
use tui_textarea::TextArea;

pub fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

pub fn draw_file_dialog(f: &mut Frame, app: &mut App) -> Rect {
    let area = centered_rect(60, 70, f.area());
    f.render_widget(Clear, area);

    let items: Vec<ListItem> = std::iter::once(ListItem::new("../"))
        .chain(app.file_list.iter().map(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            let label = if p.is_dir() {
                format!("{}/", name)
            } else {
                name.to_string()
            };
            ListItem::new(label)
        }))
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme::BORDER))
                .style(Style::default().bg(theme::PANEL))
                .title(Span::styled(
                    format!(
                        "Open file · {}  (Enter select · Esc cancel)",
                        app.current_dir.display()
                    ),
                    Style::default().fg(theme::STRONG),
                )),
        )
        .highlight_style(Style::default().bg(theme::SELECT))
        .highlight_symbol("› ");
    f.render_stateful_widget(list, area, &mut app.file_list_state);
    area
}

pub fn draw_export_dialog(f: &mut Frame, app: &App) -> Rect {
    let area = centered_rect(40, 20, f.area());
    f.render_widget(Clear, area);

    let text = format!("Export name: {}_", app.export_name);
    let p = Paragraph::new(text)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme::BORDER))
                .style(Style::default().bg(theme::PANEL))
                .title(Span::styled(
                    "Export playground  (Enter save · Esc cancel)",
                    Style::default().fg(theme::STRONG),
                )),
        )
        .style(Style::default().fg(theme::TEXT));
    f.render_widget(p, area);
    area
}

pub fn draw_palette(f: &mut Frame, app: &mut App) -> Rect {
    let area = centered_rect(56, 62, f.area());
    f.render_widget(Clear, area);

    let matches = crate::state::filtered_commands(&app.palette_query);
    let items: Vec<ListItem> = if matches.is_empty() {
        vec![ListItem::new(Line::from(Span::styled(
            "No matching commands",
            Style::default().fg(theme::MUTED),
        )))]
    } else {
        matches
            .iter()
            .map(|(_, label, shortcut)| {
                let pad = 36usize.saturating_sub(label.chars().count());
                ListItem::new(Line::from(vec![
                    Span::styled((*label).to_string(), Style::default().fg(theme::TEXT)),
                    Span::styled(
                        format!("{}{}", " ".repeat(pad), shortcut),
                        Style::default().fg(theme::FAINT),
                    ),
                ]))
            })
            .collect()
    };

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme::BORDER))
                .style(Style::default().bg(theme::PANEL))
                .title(Span::styled(
                    format!(
                        "Commands  type to filter{}  (↑↓ move · Enter run · Esc close)",
                        if app.palette_query.is_empty() {
                            String::new()
                        } else {
                            format!(" · {}", app.palette_query)
                        }
                    ),
                    Style::default().fg(theme::STRONG),
                )),
        )
        .highlight_style(Style::default().bg(theme::SELECT))
        .highlight_symbol("› ");
    let mut state = app.palette_state.clone();
    if matches.is_empty() {
        state.select(None);
    } else {
        let selected = state.selected().unwrap_or(0).min(matches.len() - 1);
        state.select(Some(selected));
        app.palette_state.select(Some(selected));
    }
    f.render_stateful_widget(list, area, &mut state);
    area
}

/// Shared chrome for scrollable text overlays (Get code, provider YAML).
fn draw_scrollback(f: &mut Frame, app: &mut App, area: Rect, title: String, text: &str) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::BORDER))
        .style(Style::default().bg(theme::PANEL))
        .title(Span::styled(title, Style::default().fg(theme::STRONG)));

    let inner_w = area.width.saturating_sub(2);
    let inner_h = area.height.saturating_sub(2);
    let max_scroll = wrapped_line_count(text, inner_w)
        .saturating_sub(inner_h as usize)
        .min(u16::MAX as usize) as u16;
    app.overlay_scroll = app.overlay_scroll.min(max_scroll);

    let p = Paragraph::new(text.to_string())
        .block(block)
        .style(Style::default().fg(theme::TEXT))
        .wrap(Wrap { trim: false })
        .scroll((app.overlay_scroll, 0));
    f.render_widget(p, area);
}

pub fn draw_getcode(f: &mut Frame, app: &mut App) -> Rect {
    let area = centered_rect(72, 80, f.area());
    f.render_widget(Clear, area);
    let content = match app.build_request() {
        Ok((url, headers, body)) => {
            let mut out = format!("POST {}\n", url);
            let mut keys: Vec<&String> = headers.keys().collect();
            keys.sort();
            for k in keys {
                let v: String = headers[k].chars().take(24).collect();
                let masked = if headers[k].chars().count() > 24 {
                    format!("{}…", v)
                } else {
                    v
                };
                out.push_str(&format!("{}: {}\n", k, masked));
            }
            out.push('\n');
            out.push_str(&serde_json::to_string_pretty(&body).unwrap_or_default());
            out
        }
        Err(e) => format!("Cannot build request: {}", e),
    };
    draw_scrollback(
        f,
        app,
        area,
        "Get code  (↑↓ scroll · Esc close)".to_string(),
        &content,
    );
    area
}

pub fn draw_provider_yaml(f: &mut Frame, app: &mut App) -> Rect {
    let area = centered_rect(72, 80, f.area());
    f.render_widget(Clear, area);
    let yaml = serde_yaml::to_string(app.current_config()).unwrap_or_default();
    let name = app.current_config().name.clone();
    draw_scrollback(
        f,
        app,
        area,
        format!("Provider YAML · {}  (read-only · Esc close)", name),
        &yaml,
    );
    area
}

pub fn draw_base_url(f: &mut Frame, app: &mut App) -> Rect {
    let area = centered_rect(72, 30, f.area());
    f.render_widget(Clear, area);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(0)])
        .split(area);

    let endpoint = app.current_config().endpoint.clone();
    let base_template = app.url_textarea.lines().join(" ");
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::BORDER))
        .style(Style::default().bg(theme::PANEL))
        .title(Span::styled(
            "Base URL  (Enter apply · Ctrl+S write to disk · Esc close)",
            Style::default().fg(theme::STRONG),
        ));
    let input_area = block.inner(chunks[0]);
    f.render_widget(block, chunks[0]);

    let endpoint_width = (endpoint.chars().count() as u16).min(input_area.width);
    app.url_textarea.set_block(Block::default());
    app.url_textarea
        .set_style(Style::default().fg(theme::STRONG).bg(theme::PANEL));
    f.render_widget(&app.url_textarea, input_area);
    if endpoint_width > 0 {
        let base_width = base_template.chars().count() as u16;
        let endpoint_offset = base_width.min(input_area.width - endpoint_width);
        let endpoint_area = Rect {
            x: input_area.x + endpoint_offset,
            y: input_area.y,
            width: endpoint_width,
            height: 1,
        };
        f.render_widget(
            Paragraph::new(endpoint.as_str())
                .style(Style::default().fg(theme::MUTED).bg(theme::PANEL)),
            endpoint_area,
        );
        if endpoint_offset == base_width && app.url_textarea.cursor().1 == base_width as usize {
            if let Some(cell) = f.buffer_mut().cell_mut((endpoint_area.x, endpoint_area.y)) {
                cell.modifier.insert(Modifier::REVERSED);
            }
        }
    }

    let resolved_base = app.resolve_url(&base_template);
    let resolved_endpoint = app.resolve_url(&endpoint);
    let (resolved_base, resolved_endpoint) = if resolved_endpoint.is_empty() {
        (resolved_base, String::new())
    } else {
        (
            resolved_base.trim_end_matches('/').to_string(),
            format!("/{}", resolved_endpoint.trim_start_matches('/')),
        )
    };
    let hint = Line::from(vec![
        Span::styled("Resolved: ", Style::default().fg(theme::FAINT)),
        Span::styled(resolved_base, Style::default().fg(theme::STRONG)),
        Span::styled(resolved_endpoint, Style::default().fg(theme::MUTED)),
    ]);
    f.render_widget(Paragraph::new(hint).wrap(Wrap { trim: true }), chunks[1]);
    area
}

pub fn draw_textarea_overlay(
    f: &mut Frame,
    textarea: &mut TextArea,
    title: &str,
    percent_x: u16,
    percent_y: u16,
) -> Rect {
    let area = centered_rect(percent_x, percent_y, f.area());
    f.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::BORDER))
        .style(Style::default().bg(theme::PANEL))
        .title(Span::styled(
            title.to_string(),
            Style::default().fg(theme::STRONG),
        ));
    textarea.set_block(block);
    textarea.set_style(Style::default().fg(theme::TEXT).bg(theme::PANEL));
    textarea.set_cursor_style(Style::default().add_modifier(Modifier::REVERSED));
    f.render_widget(&*textarea, area);
    area
}

pub fn draw_model_editor(f: &mut Frame, app: &mut App) -> Rect {
    let area = centered_rect(50, 30, f.area());
    f.render_widget(Clear, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(0)])
        .split(area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::BORDER))
        .style(Style::default().bg(theme::PANEL))
        .title(Span::styled(
            "Edit model  (Enter apply · Esc cancel)",
            Style::default().fg(theme::STRONG),
        ));
    app.model_textarea.set_block(block);
    app.model_textarea
        .set_style(Style::default().fg(theme::TEXT).bg(theme::PANEL));
    app.model_textarea
        .set_cursor_style(Style::default().add_modifier(Modifier::REVERSED));
    f.render_widget(&app.model_textarea, chunks[0]);

    let hints = vec![
        Line::from(Span::styled(
            "Enter any model ID supported by the current provider.",
            Style::default().fg(theme::MUTED),
        )),
        Line::from(Span::styled(
            "Model ID is required.",
            Style::default().fg(theme::MUTED),
        )),
    ];
    f.render_widget(Paragraph::new(hints).wrap(Wrap { trim: true }), chunks[1]);
    area
}

pub fn draw_param_editor(f: &mut Frame, app: &mut App, key: &str) -> Rect {
    let area = centered_rect(50, 30, f.area());
    f.render_widget(Clear, area);

    let def = app.current_config().parameters.get(key);
    let (hint_text, range_text) = match def {
        Some(def) => {
            let hint = if !def.options.is_empty() {
                format!("Options: {}", def.options.join(", "))
            } else if def.param_type == "float" || def.param_type == "integer" {
                match def.range_str() {
                    Some(range) => format!("Range: {}", range),
                    None => format!("Type: {}", def.param_type),
                }
            } else {
                format!("Type: {}", def.param_type)
            };
            let range = if def.min.is_some() || def.max.is_some() {
                let min = def
                    .min
                    .map(|v| {
                        if def.param_type == "integer" {
                            format!("{}", v as i64)
                        } else {
                            format!("{:.1}", v)
                        }
                    })
                    .unwrap_or_else(|| "−∞".to_string());
                let max = def
                    .max
                    .map(|v| {
                        if def.param_type == "integer" {
                            format!("{}", v as i64)
                        } else {
                            format!("{:.1}", v)
                        }
                    })
                    .unwrap_or_else(|| "∞".to_string());
                format!("{} to {}", min, max)
            } else {
                String::new()
            };
            (hint, range)
        }
        None => ("Unknown parameter".to_string(), String::new()),
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(0)])
        .split(area);

    let title = format!("Edit {}  (Enter apply · Esc cancel)", key);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::BORDER))
        .style(Style::default().bg(theme::PANEL))
        .title(Span::styled(title, Style::default().fg(theme::STRONG)));
    app.param_textarea.set_block(block);
    app.param_textarea
        .set_style(Style::default().fg(theme::TEXT).bg(theme::PANEL));
    app.param_textarea
        .set_cursor_style(Style::default().add_modifier(Modifier::REVERSED));
    f.render_widget(&app.param_textarea, chunks[0]);

    let hint_lines = vec![
        Line::from(vec![Span::styled(
            hint_text,
            Style::default().fg(theme::MUTED),
        )]),
        if !range_text.is_empty() {
            Line::from(vec![Span::styled(
                range_text,
                Style::default().fg(theme::FAINT),
            )])
        } else {
            Line::default()
        },
        Line::from(vec![Span::styled(
            "Leave empty to reset to default",
            Style::default().fg(theme::FAINT),
        )]),
    ];
    f.render_widget(
        Paragraph::new(hint_lines).wrap(Wrap { trim: true }),
        chunks[1],
    );
    area
}

/// Map a click inside a bordered overlay list to its item index.
pub fn overlay_list_item_at_y(area: Rect, y: u16, item_count: usize) -> Option<usize> {
    if y <= area.y || y >= area.y + area.height - 1 {
        return None;
    }
    let relative_y = (y - area.y - 1) as usize;
    if relative_y < item_count {
        Some(relative_y)
    } else {
        None
    }
}

pub fn draw_credentials(f: &mut Frame, app: &mut App) -> Rect {
    let area = centered_rect(60, 60, f.area());
    f.render_widget(Clear, area);

    let keys = app.credential_keys();
    let required = app.required_credentials();

    // Keep stored credentials before missing required entries.
    let mut items: Vec<ListItem> = Vec::new();

    for key in &keys {
        let is_set = app.is_credential_set(key);
        let (status, status_color) = if is_set {
            ("●", theme::GREEN)
        } else {
            ("○", theme::FAINT)
        };
        let mut spans = vec![
            Span::styled(format!("{} ", status), Style::default().fg(status_color)),
            Span::styled(key.to_string(), Style::default().fg(theme::TEXT)),
        ];
        if !is_set {
            spans.push(Span::styled("  not set", Style::default().fg(theme::FAINT)));
        }
        items.push(ListItem::new(Line::from(spans)));
    }

    for var in &required {
        if !keys.contains(var) && !app.is_credential_set(var) {
            items.push(ListItem::new(Line::from(vec![
                Span::styled("○ ", Style::default().fg(theme::FAINT)),
                Span::styled(var.to_string(), Style::default().fg(theme::MUTED)),
                Span::styled("  (not set)", Style::default().fg(theme::FAINT)),
            ])));
        }
    }

    if items.is_empty() {
        items.push(ListItem::new(Span::styled(
            "No credentials stored. Press 'a' to add one.",
            Style::default().fg(theme::MUTED),
        )));
    }

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme::BORDER))
                .style(Style::default().bg(theme::PANEL))
                .title(Span::styled(
                    "API keys  (a add · d delete · Enter edit · Esc close)",
                    Style::default().fg(theme::STRONG),
                )),
        )
        .highlight_style(Style::default().bg(theme::SELECT))
        .highlight_symbol("› ");
    f.render_stateful_widget(list, area, &mut app.credentials_state);
    area
}

pub fn draw_add_credential(f: &mut Frame, app: &mut App) -> Rect {
    let area = centered_rect(50, 35, f.area());
    f.render_widget(Clear, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Min(0),
        ])
        .split(area);

    let name_focused = app.credential_field_focus == 0;
    let value_focused = app.credential_field_focus == 1;

    let name_border_color = if name_focused {
        theme::BLUE
    } else {
        theme::BORDER
    };
    let name_block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(name_border_color))
        .style(Style::default().bg(theme::PANEL))
        .title(Span::styled(
            "Add API key  (Tab switch field · Enter save · Esc cancel)",
            Style::default().fg(theme::STRONG),
        ));
    app.credential_name_textarea.set_block(name_block);
    app.credential_name_textarea
        .set_style(Style::default().fg(theme::TEXT).bg(theme::PANEL));
    app.credential_name_textarea
        .set_placeholder_text("Variable name (e.g., OPENAI_API_KEY)");
    if name_focused {
        app.credential_name_textarea
            .set_cursor_style(Style::default().add_modifier(Modifier::REVERSED));
    } else {
        app.credential_name_textarea
            .set_cursor_style(Style::default());
    }
    f.render_widget(&app.credential_name_textarea, chunks[0]);

    let value_border_color = if value_focused {
        theme::BLUE
    } else {
        theme::BORDER
    };
    let value_block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(value_border_color))
        .style(Style::default().bg(theme::PANEL))
        .title(Span::styled("Value", Style::default().fg(theme::MUTED)));
    app.credential_value_textarea.set_block(value_block);
    app.credential_value_textarea
        .set_style(Style::default().fg(theme::TEXT).bg(theme::PANEL));
    app.credential_value_textarea.set_placeholder_text("sk-...");
    if value_focused {
        app.credential_value_textarea
            .set_cursor_style(Style::default().add_modifier(Modifier::REVERSED));
    } else {
        app.credential_value_textarea
            .set_cursor_style(Style::default());
    }
    f.render_widget(&app.credential_value_textarea, chunks[1]);

    let hints = vec![
        Line::from(vec![Span::styled(
            "Credentials are stored in ~/.local/share/reqlm/credentials.json",
            Style::default().fg(theme::FAINT),
        )]),
        Line::from(vec![Span::styled(
            "They take precedence over environment variables.",
            Style::default().fg(theme::FAINT),
        )]),
    ];
    f.render_widget(Paragraph::new(hints).wrap(Wrap { trim: true }), chunks[2]);
    area
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DEFAULT_CONFIGS;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn base_url_editor_renders_endpoint_as_muted_read_only_text() {
        let cfg = serde_yaml::from_str(DEFAULT_CONFIGS[0].1).unwrap();
        let mut app = App::new(vec![cfg]);
        app.begin_edit_url();
        let base = "https://api.openai.com/v1";
        let endpoint = "/chat/completions";
        assert_eq!(app.url_textarea.lines().join("\n"), base);

        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut area = Rect::default();
        terminal
            .draw(|f| area = draw_base_url(f, &mut app))
            .unwrap();

        let buffer = terminal.backend().buffer();
        let x = area.x + 1;
        let y = area.y + 1;
        let row: String = (0..(base.len() + endpoint.len()) as u16)
            .map(|offset| buffer.cell((x + offset, y)).unwrap().symbol())
            .collect();
        assert_eq!(row, format!("{base}{endpoint}"));
        assert_eq!(buffer.cell((x, y)).unwrap().fg, theme::STRONG);
        assert_eq!(
            buffer.cell((x + base.len() as u16, y)).unwrap().fg,
            theme::MUTED
        );
    }
}
