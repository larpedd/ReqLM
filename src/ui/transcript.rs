//! Chat transcript with bordered messages and image thumbnails.

use crate::app::App;
use crate::graphics::{self, is_image_mime, THUMBNAIL_HEIGHT, THUMBNAIL_WIDTH};
use crate::state::Focus;
use crate::theme;

use ratatui::{
    layout::{Alignment, Margin, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
    Frame,
};
use ratatui_image::{Resize, StatefulImage};
use serde_json::Value;
use unicode_width::UnicodeWidthChar;

/// Spinner frames shown in the status bar while a request is in flight.
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

struct ImageAttachment {
    filename: String,
    mime_type: String,
    data: String,
}

pub fn fmt_duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{}ms", ms)
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        format!("{}m {}s", ms / 60_000, (ms % 60_000) / 1000)
    }
}

pub fn compact_json(v: &Value) -> String {
    let s = serde_json::to_string(v).unwrap_or_default();
    if s.chars().count() > 60 {
        format!("{}…", s.chars().take(60).collect::<String>())
    } else {
        s
    }
}

/// Format a unix timestamp as HH:MM.
fn fmt_timestamp(ts: u64) -> String {
    let secs_in_day = ts % 86400;
    let hours = (secs_in_day / 3600) % 24;
    let mins = (secs_in_day % 3600) / 60;
    format!("{:02}:{:02}", hours, mins)
}

pub fn wrapped_line_count(text: &str, width: u16) -> usize {
    if width == 0 {
        return 0;
    }
    let width = width as usize;
    text.split('\n')
        .map(|line| {
            if line.is_empty() {
                return 1;
            }
            let mut col = 0usize;
            let mut rows = 1usize;
            for ch in line.chars() {
                let w = ch.width().unwrap_or(0);
                if w == 0 {
                    continue;
                }
                if col + w > width {
                    rows += 1;
                    col = w;
                } else {
                    col += w;
                }
            }
            rows
        })
        .sum()
}

fn message_box_height(msg: &crate::playground::Message, inner_width: u16, hint: bool, can_reorder: bool) -> u16 {
    let mut height = 1u16;
    let content_lines = wrapped_line_count(&msg.content, inner_width.saturating_sub(2));
    height += content_lines as u16;
    for att in &msg.attachments {
        if is_image_mime(&att.mime_type) {
            height += THUMBNAIL_HEIGHT + 1; // +1 for filename line
        } else {
            height += 1;
        }
    }
    height += msg.tool_calls.len() as u16;
    // Selected messages with reorder controls show the hint on a header row.
    if hint && can_reorder {
        height += 1;
    }
    // Top and bottom content margins.
    height += 2;
    height.max(3)
}

/// Message box height for callers outside the renderer (selection scrolling).
pub fn message_box_height_pub(
    msg: &crate::playground::Message,
    content_width: u16,
    hint: bool,
    can_reorder: bool,
) -> u16 {
    message_box_height(msg, content_width, hint, can_reorder)
}

pub fn draw_transcript(f: &mut Frame, app: &mut App, area: Rect) {
    let inner = area.inner(Margin {
        horizontal: 1,
        vertical: 0,
    });

    if app.playground.messages.is_empty() && app.pending.is_none() && app.error_text.is_none() {
        // Explain why the transcript is empty and what fills it.
        let lines = vec![
            Line::from(Span::styled(
                "No messages yet",
                Style::default().fg(theme::MUTED),
            )),
            Line::from(Span::styled(
                format!(
                    "Type a prompt below and press Enter to send it to {}",
                    app.current_config().name
                ),
                Style::default().fg(theme::FAINT),
            )),
        ];
        let empty = Paragraph::new(lines)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true });
        let height = 2.min(inner.height);
        let centered = Rect {
            x: inner.x,
            y: inner.y + inner.height.saturating_sub(height) / 2,
            width: inner.width,
            height,
        };
        f.render_widget(empty, centered);
        return;
    }

    let mut total_height = 0u16;
    let box_width = inner.width;
    let content_width = box_width.saturating_sub(2); // Horizontal padding; no borders.

    for (idx, msg) in app.playground.messages.iter().enumerate() {
        let hint = app.focus == Focus::Transcript && app.selected_message == Some(idx);
        let can_reorder = idx > 0 || idx + 1 < app.playground.messages.len();
        total_height += message_box_height(msg, content_width, hint, can_reorder);
        total_height += 1; // spacing between messages
    }

    if app.error_text.is_some() {
        total_height += 5;
    }
    if app.pending.is_some() {
        total_height += 2;
    }

    let max_scroll = total_height.saturating_sub(inner.height);
    // `u16::MAX` is the follow-latest sentinel: it stays armed during
    // streaming so new tokens keep the view pinned to the bottom, until the
    // user scrolls away. Rendering resolves it to a concrete offset.
    let scroll = if app.message_scroll == u16::MAX {
        max_scroll
    } else {
        app.message_scroll.min(max_scroll)
    };
    app.layout.transcript_max_scroll = max_scroll;
    app.layout.transcript_scroll = scroll;
    let scroll = scroll as i32;

    let mut y_offset = 0i32;
    let mut images: Vec<(ImageAttachment, Rect)> = Vec::new();
    let mut controls: Vec<(Rect, usize, u8)> = Vec::new();
    let mut boxes: Vec<(Rect, usize)> = Vec::new();

    let focused_transcript = app.focus == Focus::Transcript;

    for (idx, msg) in app.playground.messages.iter().enumerate() {
        let hint = focused_transcript && app.selected_message == Some(idx);
        let can_reorder = idx > 0 || idx + 1 < app.playground.messages.len();
        let box_height = message_box_height(msg, content_width, hint, can_reorder);

        let box_top = y_offset - scroll;
        let box_bottom = box_top + box_height as i32;

        if box_bottom > 0 && box_top < inner.height as i32 {
            let visible_top = box_top.max(0) as u16;
            let visible_bottom = (box_bottom as u16).min(inner.height);

            let msg_area = Rect {
                x: inner.x,
                y: inner.y + visible_top,
                width: box_width,
                height: visible_bottom - visible_top,
            };

            let is_selected = focused_transcript && app.selected_message == Some(idx);
            boxes.push((msg_area, idx));
            draw_message_box(
                f,
                app,
                msg,
                idx,
                msg_area,
                is_selected,
                &mut images,
                &mut controls,
            );
        }

        y_offset += box_height as i32 + 1; // +1 for spacing
    }
    app.layout.message_controls = controls;
    app.layout.message_boxes = boxes;

    if let Some(err) = &app.error_text {
        let err_top = y_offset - scroll;
        if err_top < inner.height as i32 && err_top + 4 > 0 {
            let err_area = Rect {
                x: inner.x,
                y: inner.y + err_top.max(0) as u16,
                width: box_width,
                height: 4.min((inner.height as i32 - err_top.max(0)) as u16),
            };
            draw_error_box(f, err, err_area);
        }
        y_offset += 5;
    }

    if app.pending.is_some() {
        let pending_top = y_offset - scroll;
        if pending_top < inner.height as i32 && pending_top >= 0 {
            let secs = app
                .request_started
                .map(|t| t.elapsed().as_secs_f64())
                .unwrap_or(0.0);
            let spinner = SPINNER[app.tick as usize % SPINNER.len()];
            let pending_text = Paragraph::new(Span::styled(
                format!("{} thinking… {:.1}s", spinner, secs),
                Style::default().fg(theme::MUTED),
            ));
            let pending_area = Rect {
                x: inner.x + 1,
                y: inner.y + pending_top as u16,
                width: box_width.saturating_sub(2),
                height: 1,
            };
            f.render_widget(pending_text, pending_area);
        }
    }

    render_image_thumbnails(f, app, &images);
}

fn draw_message_box(
    f: &mut Frame,
    app: &App,
    msg: &crate::playground::Message,
    idx: usize,
    area: Rect,
    selected: bool,
    images: &mut Vec<(ImageAttachment, Rect)>,
    controls: &mut Vec<(Rect, usize, u8)>,
) {
    let is_user = msg.role == "user";
    let role_color = if is_user { theme::CYAN } else { theme::BLUE };
    let role_label = if is_user { "user" } else { "assistant" };
    let meta_style = Style::default().fg(theme::FAINT);

    let bg_color = if selected {
        theme::PANEL_SELECTED
    } else {
        theme::PANEL
    };
    let block = Block::default()
        .borders(Borders::NONE)
        .style(Style::default().bg(bg_color));

    f.render_widget(block, area);

    let content_area = area.inner(Margin {
        horizontal: 2,
        vertical: 1,
    });

    if content_area.height == 0 || content_area.width == 0 {
        return;
    }

    let mut header_spans: Vec<Span> = vec![Span::styled(
        role_label.to_string(),
        Style::default().fg(role_color).add_modifier(Modifier::BOLD),
    )];

    if let Some(model) = &msg.model {
        header_spans.push(Span::styled(" · ", meta_style));
        header_spans.push(Span::styled(model.clone(), meta_style));
    }

    if let Some(ts) = msg.timestamp {
        header_spans.push(Span::styled(" · ", meta_style));
        header_spans.push(Span::styled(fmt_timestamp(ts), meta_style));
    }

    let can_move_up = idx > 0;
    let can_move_down = idx + 1 < app.playground.messages.len();

    // Keyboard hints only for the selected message, so the controls are
    // discoverable without cluttering every box.
    if selected && (can_move_up || can_move_down) {
        header_spans.push(Span::styled(" · ", meta_style));
        header_spans.push(Span::styled(
            "Shift+←/→ reorder · d delete · u undo",
            meta_style,
        ));
    }

    if !is_user {
        if let Some(ms) = msg.duration_ms {
            header_spans.push(Span::styled(
                format!(" · {}", fmt_duration(ms)),
                meta_style,
            ));
            if let Some(tokens) = msg.tokens {
                let secs = ms as f64 / 1000.0;
                if secs > 0.0 {
                    header_spans.push(Span::styled(
                        format!(" · {:.1} tok/s", tokens as f64 / secs),
                        meta_style,
                    ));
                }
            }
        }

        // Surface a non-normal finish (e.g. truncation) so it isn't silent.
        if let Some(fr) = &msg.finish_reason {
            if !matches!(
                fr.as_str(),
                "stop" | "end_turn" | "STOP" | "END_TURN" | "stop_sequence"
            ) {
                header_spans.push(Span::styled(
                    format!(" · finish: {}", fr),
                    meta_style,
                ));
            }
        }
    }

    let controls_width = 6; // "▲ ▼ ×"
    let header_text_width = header_spans
        .iter()
        .map(|s| s.content.chars().count())
        .sum::<usize>();

    let padding = content_area
        .width
        .saturating_sub(header_text_width as u16 + controls_width) as usize;

    header_spans.push(Span::raw(" ".repeat(padding)));

    // Column of "▲": fixed to the right edge so the glyphs never slide.
    // Controls are rendered in the last `controls_width` columns.
    let controls_start = content_area
        .width
        .saturating_sub(controls_width as u16);
    for (offset, action) in [(0u16, 1u8), (2, 2), (4, 3)] {
        let col = controls_start + offset;
        if col < content_area.width {
            controls.push((
                Rect {
                    x: content_area.x + col,
                    y: content_area.y,
                    width: 1,
                    height: 1,
                },
                idx,
                action,
            ));
        }
    }

    header_spans.push(Span::styled(
        "▲",
        Style::default().fg(if can_move_up {
            theme::MUTED
        } else {
            theme::FAINT
        }),
    ));
    header_spans.push(Span::raw(" "));
    header_spans.push(Span::styled(
        "▼",
        Style::default().fg(if can_move_down {
            theme::MUTED
        } else {
            theme::FAINT
        }),
    ));
    header_spans.push(Span::raw(" "));
    header_spans.push(Span::styled("×", Style::default().fg(theme::RED)));

    let header = Paragraph::new(Line::from(header_spans));
    let header_area = Rect {
        x: content_area.x,
        y: content_area.y,
        width: content_area.width,
        height: 1,
    };
    f.render_widget(header, header_area);

    let mut content_y = content_area.y + 1;
    let remaining_height = content_area.height.saturating_sub(1);
    if remaining_height == 0 {
        return;
    }

    if !msg.content.is_empty() {
        let content_lines = wrapped_line_count(&msg.content, content_area.width);
        let content_height = (content_lines as u16).min(remaining_height);

        let content = Paragraph::new(msg.content.clone())
            .style(Style::default().fg(theme::TEXT))
            .wrap(Wrap { trim: true });

        let text_area = Rect {
            x: content_area.x,
            y: content_y,
            width: content_area.width,
            height: content_height,
        };
        f.render_widget(content, text_area);
        content_y += content_height;
    }

    for att in &msg.attachments {
        if content_y >= content_area.y + content_area.height {
            break;
        }

        if is_image_mime(&att.mime_type) {
            let filename_line = Paragraph::new(Span::styled(
                format!("image  {}", att.filename),
                Style::default().fg(theme::CYAN),
            ));
            let filename_area = Rect {
                x: content_area.x,
                y: content_y,
                width: content_area.width,
                height: 1,
            };
            f.render_widget(filename_line, filename_area);
            content_y += 1;

            let thumb_height = THUMBNAIL_HEIGHT
                .min((content_area.y + content_area.height).saturating_sub(content_y));
            if thumb_height > 0 {
                let thumb_area = Rect {
                    x: content_area.x + 3,
                    y: content_y,
                    width: THUMBNAIL_WIDTH.min(content_area.width.saturating_sub(4)),
                    height: thumb_height,
                };
                images.push((
                    ImageAttachment {
                        filename: att.filename.clone(),
                        mime_type: att.mime_type.clone(),
                        data: att.data.clone(),
                    },
                    thumb_area,
                ));
                content_y += thumb_height;
            }
        } else {
            let att_line = Paragraph::new(Span::styled(
                format!("file  {}", att.filename),
                Style::default().fg(theme::FAINT),
            ));
            let att_area = Rect {
                x: content_area.x,
                y: content_y,
                width: content_area.width,
                height: 1,
            };
            f.render_widget(att_line, att_area);
            content_y += 1;
        }
    }

    for tc in &msg.tool_calls {
        if content_y >= content_area.y + content_area.height {
            break;
        }

        let tc_line = Paragraph::new(Span::styled(
            format!("call  {} {}", tc.name, compact_json(&tc.arguments)),
            Style::default().fg(theme::GREEN),
        ));
        let tc_area = Rect {
            x: content_area.x,
            y: content_y,
            width: content_area.width,
            height: 1,
        };
        f.render_widget(tc_line, tc_area);
        content_y += 1;
    }
}

fn draw_error_box(f: &mut Frame, error: &str, area: Rect) {
    let block = Block::default()
        .borders(Borders::NONE)
        .style(Style::default().bg(theme::PANEL));

    f.render_widget(block, area);

    let inner = area.inner(Margin {
        horizontal: 2,
        vertical: 1,
    });

    if inner.height == 0 {
        return;
    }

    let header = Paragraph::new(Span::styled(
        "error",
        Style::default().fg(theme::RED).add_modifier(Modifier::BOLD),
    ));
    f.render_widget(
        header,
        Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: 1,
        },
    );

    if inner.height > 1 {
        let content = Paragraph::new(error.to_string())
            .style(Style::default().fg(theme::RED))
            .wrap(Wrap { trim: true });
        f.render_widget(
            content,
            Rect {
                x: inner.x,
                y: inner.y + 1,
                width: inner.width,
                height: inner.height - 1,
            },
        );
    }
}

fn render_image_thumbnails(f: &mut Frame, app: &mut App, images: &[(ImageAttachment, Rect)]) {
    let picker = match graphics::get_picker() {
        Some(p) => p,
        None => return,
    };

    for (img, area) in images {
        if area.height == 0 || area.width == 0 {
            continue;
        }

        let protocol = match app.thumbnail_cache.get_protocol(
            &img.filename,
            &img.data,
            &img.mime_type,
            *area,
            picker,
        ) {
            Some(p) => p,
            None => continue,
        };

        let image_widget = StatefulImage::new(None).resize(Resize::Fit(None));
        f.render_stateful_widget(image_widget, *area, protocol);
    }
}

/// Return the message index and action at a screen position.
/// Actions: 0=select, 1=move_up, 2=move_down, 3=delete.
///
/// Uses the control and message-box rects recorded during the last draw so
/// clicks line up with the exact rendered glyphs (including scroll offsets,
/// borders, padding, and clipped headers).
pub fn message_at_position(app: &App, area: Rect, x: u16, y: u16) -> Option<(usize, u8)> {
    let inner = area.inner(Margin {
        horizontal: 1,
        vertical: 0,
    });

    if x < inner.x || x >= inner.x + inner.width || y < inner.y || y >= inner.y + inner.height {
        return None;
    }

    if let Some((_, idx, action)) = app
        .layout
        .message_controls
        .iter()
        .find(|(rect, _, _)| contains(*rect, x, y))
    {
        return Some((*idx, *action));
    }

    if let Some((_, idx)) = app
        .layout
        .message_boxes
        .iter()
        .find(|(rect, _)| contains(*rect, x, y))
    {
        return Some((*idx, 0));
    }

    // Fallback for callers that invoke this with a layout not produced by a
    // draw (e.g. tests): recompute boxes from the message list.
    let box_width = inner.width;
    let content_width = box_width.saturating_sub(2); // Horizontal padding; no borders.

    let mut y_offset = 0i32;
    let scroll = app.layout.transcript_scroll as i32;

    for (idx, msg) in app.playground.messages.iter().enumerate() {
        let hint = app.focus == Focus::Transcript && app.selected_message == Some(idx);
        let can_reorder = idx > 0 || idx + 1 < app.playground.messages.len();
        let box_height = message_box_height(msg, content_width, hint, can_reorder);
        let box_top = y_offset - scroll;
        let box_bottom = box_top + box_height as i32;

        let click_y = (y - inner.y) as i32;

        if click_y >= box_top && click_y < box_bottom {
            return Some((idx, 0)); // Select
        }

        y_offset += box_height as i32 + 1;
    }

    None
}

fn contains(rect: Rect, x: u16, y: u16) -> bool {
    x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playground::Message;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn msg(content: &str) -> Message {
        Message {
            role: "user".into(),
            content: content.into(),
            model: None,
            attachments: Vec::new(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_name: None,
            duration_ms: None,
            tokens: None,
            timestamp: None,
            finish_reason: None,
        }
    }

    fn app_with_messages(n: usize) -> App<'static> {
        let cfg: crate::config::ApiConfig =
            serde_yaml::from_str(crate::config::DEFAULT_CONFIGS[0].1).unwrap();
        let mut app = App::new(vec![cfg]);
        for i in 0..n {
            app.playground.messages.push(msg(&format!("message {i}")));
        }
        app
    }

    fn cell_at(app: &mut App, width: u16, height: u16, glyph: &str) -> Option<(u16, u16)> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| crate::ui::draw(f, app)).unwrap();
        let buffer = terminal.backend().buffer();
        for y in 0..height {
            for x in 0..width {
                if buffer.cell((x, y)).map(|c| c.symbol()) == Some(glyph) {
                    return Some((x, y));
                }
            }
        }
        None
    }

    #[test]
    fn header_control_click_targets_match_drawn_glyphs() {
        let mut app = app_with_messages(2);
        let (x, y) = cell_at(&mut app, 60, 14, "×").expect("drawn delete glyph");
        assert_eq!(
            message_at_position(&app, app.layout.transcript, x, y),
            Some((0, 3)),
            "clicking the visible × must delete message 0"
        );
        // Two columns left of × is the move-down arrow for the same message.
        assert_eq!(
            message_at_position(&app, app.layout.transcript, x - 2, y),
            Some((0, 2))
        );
        // Four columns left is move-up.
        assert_eq!(
            message_at_position(&app, app.layout.transcript, x - 4, y),
            Some((0, 1))
        );
    }

    #[test]
    fn clicking_anywhere_in_message_box_selects_it() {
        let mut app = app_with_messages(2);
        let _ = cell_at(&mut app, 60, 14, "×");
        let area = app.layout.transcript;
        let (box_area, idx) = *app
            .layout
            .message_boxes
            .iter()
            .find(|(_, i)| *i == 0)
            .unwrap();
        assert_eq!(idx, 0);
        let cx = box_area.x + 2;
        let cy = box_area.y + box_area.height / 2;
        assert_eq!(message_at_position(&app, area, cx, cy), Some((0, 0)));
    }
}
