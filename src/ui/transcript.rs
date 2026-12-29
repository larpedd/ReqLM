//! Transcript (chat history) rendering with bordered message boxes.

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

/// Info about an image attachment to render.
struct ImageAttachment {
    /// Reference to the attachment data.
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
    // Simple time formatting without external crates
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

/// Compute the height needed for a single message box.
fn message_box_height(msg: &crate::playground::Message, inner_width: u16) -> u16 {
    // Header line (role + controls)
    let mut height = 1u16;
    // Content lines
    let content_lines = wrapped_line_count(&msg.content, inner_width.saturating_sub(2));
    height += content_lines as u16;
    // Attachments (images take THUMBNAIL_HEIGHT, others take 1)
    for att in &msg.attachments {
        if is_image_mime(&att.mime_type) {
            height += THUMBNAIL_HEIGHT + 1; // +1 for filename line
        } else {
            height += 1;
        }
    }
    // Tool calls
    height += msg.tool_calls.len() as u16;
    // Add vertical padding (top + bottom margin in content_area)
    height += 2;
    // Minimum of 3 for the box
    height.max(3)
}

/// Draw the transcript area with bordered message boxes.
pub fn draw_transcript(f: &mut Frame, app: &mut App, area: Rect) {
    let inner = area.inner(Margin {
        horizontal: 1,
        vertical: 0,
    });

    if app.playground.messages.is_empty() && app.pending.is_none() && app.error_text.is_none() {
        // Empty state
        let empty = Paragraph::new(Span::styled(
            "No messages yet. Type a prompt to get started.",
            Style::default().fg(theme::FAINT),
        ))
        .alignment(Alignment::Center);
        let centered = Rect {
            x: inner.x,
            y: inner.y + inner.height / 2,
            width: inner.width,
            height: 1,
        };
        f.render_widget(empty, centered);
        return;
    }

    // Calculate total height needed
    let mut total_height = 0u16;
    let box_width = inner.width;
    let content_width = box_width.saturating_sub(2); // padding only

    for msg in &app.playground.messages {
        total_height += message_box_height(msg, content_width); // no borders
        total_height += 1; // spacing between messages
    }

    // Add space for error and pending indicator
    if app.error_text.is_some() {
        total_height += 5;
    }
    if app.pending.is_some() {
        total_height += 2;
    }

    // Clamp scroll
    let max_scroll = total_height.saturating_sub(inner.height);
    app.message_scroll = app.message_scroll.min(max_scroll);

    // Auto-scroll to bottom when at max
    if app.message_scroll == u16::MAX {
        app.message_scroll = max_scroll;
    }

    let mut y_offset = 0i32;
    let scroll = app.message_scroll as i32;
    let mut images: Vec<(ImageAttachment, Rect)> = Vec::new();

    let focused_transcript = app.focus == Focus::Transcript;

    for (idx, msg) in app.playground.messages.iter().enumerate() {
        let box_height = message_box_height(msg, content_width);

        // Check if this box is visible
        let box_top = y_offset - scroll;
        let box_bottom = box_top + box_height as i32;

        if box_bottom > 0 && box_top < inner.height as i32 {
            // This message is at least partially visible
            let visible_top = box_top.max(0) as u16;
            let visible_bottom = (box_bottom as u16).min(inner.height);

            let msg_area = Rect {
                x: inner.x,
                y: inner.y + visible_top,
                width: box_width,
                height: visible_bottom - visible_top,
            };

            let is_selected = focused_transcript && app.selected_message == Some(idx);
            draw_message_box(f, app, msg, idx, msg_area, is_selected, &mut images);
        }

        y_offset += box_height as i32 + 1; // +1 for spacing
    }

    // Draw error if present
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

    // Draw pending indicator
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

    // Render image thumbnails
    render_image_thumbnails(f, app, &images);
}

/// Draw a single message box with header, content, and controls.
fn draw_message_box(
    f: &mut Frame,
    app: &App,
    msg: &crate::playground::Message,
    idx: usize,
    area: Rect,
    selected: bool,
    images: &mut Vec<(ImageAttachment, Rect)>,
) {
    let is_user = msg.role == "user";
    let role_color = if is_user { theme::CYAN } else { theme::BLUE };
    let role_label = if is_user { "user" } else { "assistant" };

    let bg_color = if selected {
        theme::PANEL_SELECTED
    } else {
        theme::PANEL
    };
    let block = Block::default()
        .borders(Borders::NONE)
        .style(Style::default().bg(bg_color));

    f.render_widget(block, area);

    // Inner content area
    let content_area = area.inner(Margin {
        horizontal: 2,
        vertical: 1,
    });

    if content_area.height == 0 || content_area.width == 0 {
        return;
    }

    // Build header line: role label + optional timestamp + reorder controls
    let mut header_spans: Vec<Span> = vec![Span::styled(
        role_label.to_string(),
        Style::default().fg(role_color).add_modifier(Modifier::BOLD),
    )];

    // Add timestamp if available
    if let Some(ts) = msg.timestamp {
        header_spans.push(Span::styled(" · ", Style::default().fg(theme::FAINT)));
        header_spans.push(Span::styled(
            fmt_timestamp(ts),
            Style::default().fg(theme::FAINT),
        ));
    }

    // Add stats for assistant messages
    if !is_user {
        if let Some(ms) = msg.duration_ms {
            header_spans.push(Span::styled(
                format!(" · {}", fmt_duration(ms)),
                Style::default().fg(theme::FAINT),
            ));
            if let Some(tokens) = msg.tokens {
                let secs = ms as f64 / 1000.0;
                if secs > 0.0 {
                    header_spans.push(Span::styled(
                        format!(" · {:.1} tok/s", tokens as f64 / secs),
                        Style::default().fg(theme::FAINT),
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
                    Style::default().fg(theme::FAINT),
                ));
            }
        }
    }

    // Calculate space for controls on the right
    let controls_width = 6; // "▲ ▼ ×"
    let header_text_width = header_spans
        .iter()
        .map(|s| s.content.chars().count())
        .sum::<usize>();
    let padding = content_area
        .width
        .saturating_sub(header_text_width as u16 + controls_width) as usize;

    header_spans.push(Span::raw(" ".repeat(padding)));

    // Add reorder controls (shown when focused on transcript)
    let can_move_up = idx > 0;
    let can_move_down = idx + 1 < app.playground.messages.len();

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

    // Content starts after header
    let mut content_y = content_area.y + 1;
    let remaining_height = content_area.height.saturating_sub(1);

    if remaining_height == 0 {
        return;
    }

    // Render message content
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

    // Render attachments
    for att in &msg.attachments {
        if content_y >= content_area.y + content_area.height {
            break;
        }

        if is_image_mime(&att.mime_type) {
            // Image attachment: filename line + thumbnail area
            let filename_line = Paragraph::new(Span::styled(
                format!("🖼  {}", att.filename),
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

            // Record image for thumbnail rendering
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
            // Non-image attachment
            let att_line = Paragraph::new(Span::styled(
                format!("📎 {}", att.filename),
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

    // Render tool calls
    for tc in &msg.tool_calls {
        if content_y >= content_area.y + content_area.height {
            break;
        }

        let tc_line = Paragraph::new(Span::styled(
            format!("→ {} {}", tc.name, compact_json(&tc.arguments)),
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

/// Draw an error box.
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

    // Header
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

    // Error content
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

/// Render image thumbnails at their designated positions.
fn render_image_thumbnails(f: &mut Frame, app: &mut App, images: &[(ImageAttachment, Rect)]) {
    // Check if we have graphics support
    let mut picker = match graphics::get_picker() {
        Some(p) => p,
        None => return,
    };

    for (img, area) in images {
        if area.height == 0 || area.width == 0 {
            continue;
        }

        // Try to decode the image from cache
        let decoded =
            match app
                .thumbnail_cache
                .get_decoded(&img.filename, &img.data, &img.mime_type)
            {
                Some(d) => d,
                None => continue,
            };

        // Create thumbnail
        let thumb_image = decoded
            .image
            .thumbnail((area.width as u32) * 10, (area.height as u32) * 20);

        let mut protocol = picker.new_resize_protocol(thumb_image);
        let image_widget = StatefulImage::new(None).resize(Resize::Fit(None));
        f.render_stateful_widget(image_widget, *area, &mut protocol);
    }
}

/// Get the message index at a given screen position, plus which control was clicked.
/// Returns (message_index, action) where action is: 0=select, 1=move_up, 2=move_down, 3=delete
pub fn message_at_position(app: &App, area: Rect, x: u16, y: u16) -> Option<(usize, u8)> {
    let inner = area.inner(Margin {
        horizontal: 1,
        vertical: 0,
    });

    if x < inner.x || x >= inner.x + inner.width || y < inner.y || y >= inner.y + inner.height {
        return None;
    }

    let box_width = inner.width;
    let content_width = box_width.saturating_sub(2); // padding only

    let mut y_offset = 0i32;
    let scroll = app.message_scroll as i32;

    for (idx, msg) in app.playground.messages.iter().enumerate() {
        let box_height = message_box_height(msg, content_width);
        let box_top = y_offset - scroll;
        let box_bottom = box_top + box_height as i32;

        let click_y = (y - inner.y) as i32;

        if click_y >= box_top && click_y < box_bottom {
            // Click is in this message box
            let relative_y = click_y - box_top;

            // Check if clicking on header row (first row)
            if relative_y == 0 {
                // Check if clicking on controls (right side)
                let relative_x = x.saturating_sub(inner.x);
                let controls_start = box_width.saturating_sub(8);

                if relative_x >= controls_start {
                    let control_offset = relative_x - controls_start;
                    if control_offset < 2 {
                        return Some((idx, 1)); // Move up
                    } else if control_offset < 4 {
                        return Some((idx, 2)); // Move down
                    } else {
                        return Some((idx, 3)); // Delete
                    }
                }
            }

            return Some((idx, 0)); // Just select
        }

        y_offset += box_height as i32 + 1;
    }

    None
}
