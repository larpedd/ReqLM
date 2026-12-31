//! Asynchronous API work: pumping in-flight requests and streamed responses.
//!
//! The event loop calls `pump()` each frame to apply finished background work
//! before drawing.

use crate::app::App;
use crate::playground::Message;
use crate::request::RequestOutcome;
use std::time::SystemTime;

/// Apply any finished one-shot request or streamed events to the app.
pub async fn pump(app: &mut App<'_>) {
    if app.pending.as_ref().is_some_and(|h| h.is_finished()) {
        let handle = app.pending.take().expect("in-flight request");
        let duration_ms = app
            .request_started
            .take()
            .map(|t| t.elapsed().as_millis() as u64);
        let outcome = handle.await.unwrap_or_else(|e| RequestOutcome::Failed {
            message: format!("Request interrupted: {}", e),
        });
        apply_outcome(app, outcome, duration_ms);
    }

    let mut stream_events = Vec::new();
    let mut stream_done = false;
    if let Some(rx) = app.stream_rx.as_mut() {
        loop {
            match rx.try_recv() {
                Ok(ev) => stream_events.push(ev),
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    stream_done = true;
                    break;
                }
            }
        }
    }
    for ev in stream_events {
        app.apply_stream_event(ev);
    }
    if stream_done {
        app.finish_stream();
    }
}

/// Record a completed one-shot request outcome in the transcript or error slot.
fn apply_outcome(app: &mut App, outcome: RequestOutcome, duration_ms: Option<u64>) {
    match outcome {
        RequestOutcome::Response { status, json } => {
            if status.is_success() {
                let (content, tool_calls) = app.parse_response(&json);
                let tokens = app.usage_tokens_from(&json);
                let finish_reason = app.finish_reason_from(&json);
                let timestamp = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .ok();
                app.playground.messages.push(Message {
                    role: "assistant".into(),
                    content,
                    model: app.request_model.take(),
                    attachments: Vec::new(),
                    tool_calls,
                    tool_call_id: None,
                    tool_name: None,
                    duration_ms,
                    tokens,
                    timestamp,
                    finish_reason,
                });
                app.usage_tokens = tokens;
                app.error_text = None;
                app.message_scroll = u16::MAX;
                app.status = "Response received".into();
            } else {
                app.error_text = Some(format!(
                    "HTTP {}\n\n{}",
                    status,
                    serde_json::to_string_pretty(&json).unwrap_or_default()
                ));
                app.message_scroll = u16::MAX;
                app.status = format!("Error: {}", status);
            }
        }
        RequestOutcome::Failed { message } => {
            app.error_text = Some(message.clone());
            app.message_scroll = u16::MAX;
            app.status = message;
        }
    }
}
