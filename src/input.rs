use crate::app::App;

use crate::request::RequestOutcome;
use crate::state::{filtered_commands, Cmd, Focus, Overlay, RowKind, ToolToggle};
use crate::ui::overlays::overlay_list_item_at_y;
use crate::ui::sidebar::{sidebar_rows, sidebar_url_at_y};
use crate::ui::transcript::message_at_position;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use serde_json::json;
use tui_textarea::{Input, TextArea};

/// Returns true when the app should quit.
pub fn handle_key(app: &mut App, client: &reqwest::Client, key: KeyEvent) -> bool {
    use KeyCode::*;
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    // Modal surfaces own the keyboard until they close.
    match app.overlay {
        Some(Overlay::FileDialog) => {
            match key.code {
                Esc => app.overlay = None,
                Up => {
                    let i = app.file_list_state.selected().unwrap_or(0);
                    app.file_list_state.select(Some(i.saturating_sub(1)));
                }
                Down => {
                    let i = app.file_list_state.selected().unwrap_or(0);
                    let max = app.file_list.len();
                    app.file_list_state.select(Some((i + 1).min(max)));
                }
                Enter => handle_file_dialog_enter(app),
                _ => {}
            }
            return false;
        }
        Some(Overlay::Export) => {
            match key.code {
                Esc => app.overlay = None,
                Enter => {
                    match app.export_playground() {
                        Ok(path) => app.status = format!("Exported to {}", path),
                        Err(e) => app.status = format!("Export error: {}", e),
                    }
                    app.overlay = None;
                }
                Backspace => {
                    app.export_name.pop();
                }
                Char(c) => app.export_name.push(c),
                _ => {}
            }
            return false;
        }
        Some(Overlay::Palette) => {
            match key.code {
                Esc => app.overlay = None,
                Char('j') if ctrl => {
                    let i = app.palette_state.selected().unwrap_or(0);
                    let n = filtered_commands(&app.palette_query).len();
                    if n > 0 {
                        app.palette_state.select(Some((i + 1).min(n - 1)));
                    }
                }
                Char('k') if ctrl => {
                    let i = app.palette_state.selected().unwrap_or(0);
                    app.palette_state.select(Some(i.saturating_sub(1)));
                }
                Up => {
                    let i = app.palette_state.selected().unwrap_or(0);
                    app.palette_state.select(Some(i.saturating_sub(1)));
                }
                Down => {
                    let i = app.palette_state.selected().unwrap_or(0);
                    let n = filtered_commands(&app.palette_query).len();
                    if n > 0 {
                        app.palette_state.select(Some((i + 1).min(n - 1)));
                    }
                }
                Backspace => {
                    app.palette_query.pop();
                    app.palette_state.select(Some(0));
                }
                Char('u') if ctrl => {
                    app.palette_query.clear();
                    app.palette_state.select(Some(0));
                }
                Char(c) if !ctrl => {
                    app.palette_query.push(c);
                    app.palette_state.select(Some(0));
                }
                Enter => {
                    let idx = app.palette_state.selected().unwrap_or(0);
                    let matches = filtered_commands(&app.palette_query);
                    if let Some((cmd, _, _)) = matches.get(idx) {
                        // Commands like AddTool and Schema open their own
                        // overlay; only close the palette when they don't.
                        let opened_other = matches!(*cmd, Cmd::AddTool | Cmd::Schema);
                        if !opened_other {
                            app.overlay = None;
                        }
                        return run_command(app, *cmd);
                    }
                }
                _ => {}
            }
            return false;
        }
        Some(Overlay::GetCode) | Some(Overlay::ProviderYaml) => {
            match key.code {
                Esc | Enter => app.overlay = None,
                Up | Char('k') => app.overlay_scroll = app.overlay_scroll.saturating_sub(1),
                Down | Char('j') => app.overlay_scroll = app.overlay_scroll.saturating_add(1),
                PageUp => app.overlay_scroll = app.overlay_scroll.saturating_sub(10),
                PageDown => app.overlay_scroll = app.overlay_scroll.saturating_add(10),
                Home | Char('g') => app.overlay_scroll = 0,
                End | Char('G') => app.overlay_scroll = u16::MAX,
                _ => {}
            }
            return false;
        }
        Some(Overlay::BaseUrl) => {
            match key.code {
                Esc => {
                    // Esc keeps an entered URL like Enter does; a link that
                    // fails validation is discarded and closes the editor.
                    app.commit_url();
                    app.overlay = None;
                }
                Enter => {
                    if app.commit_url() {
                        app.overlay = None;
                    }
                }
                Char('s') if ctrl => {
                    if app.commit_url() {
                        app.overlay = None;
                        app.save_base_url();
                    }
                }
                _ => {
                    app.url_textarea.input(Input::from(key));
                }
            }
            return false;
        }
        Some(Overlay::Model) => {
            match key.code {
                Esc => {
                    app.overlay = None;
                    app.status = "Model edit cancelled".into();
                }
                Enter => {
                    if app.commit_model() {
                        app.overlay = None;
                    }
                }
                _ => {
                    app.model_textarea.input(Input::from(key));
                }
            }
            return false;
        }
        Some(Overlay::EditParam(ref param_key)) => {
            let key_clone = param_key.clone();
            match key.code {
                Esc => {
                    app.overlay = None;
                    app.status = "Parameter edit cancelled".into();
                }
                Enter => {
                    if app.commit_param(&key_clone) {
                        app.overlay = None;
                    }
                }
                _ => {
                    app.param_textarea.input(Input::from(key));
                }
            }
            return false;
        }
        Some(Overlay::System) | Some(Overlay::AddTool) | Some(Overlay::Schema) => {
            match key.code {
                Esc => {
                    if app.overlay == Some(Overlay::System) {
                        app.playground.system_prompt = app.system_textarea.lines().join("\n");
                    }
                    app.overlay = None;
                }
                Char('z') if ctrl => match app.overlay {
                    Some(Overlay::System) => {
                        app.system_textarea.undo();
                    }
                    Some(Overlay::AddTool) => {
                        app.tool_textarea.undo();
                    }
                    _ => {
                        app.schema_textarea.undo();
                    }
                },
                Char('y') if ctrl => match app.overlay {
                    Some(Overlay::System) => {
                        app.system_textarea.redo();
                    }
                    Some(Overlay::AddTool) => {
                        app.tool_textarea.redo();
                    }
                    _ => {
                        app.schema_textarea.redo();
                    }
                },
                Char('t') if ctrl && app.overlay == Some(Overlay::AddTool) => {
                    app.add_tool();
                    app.overlay = None;
                }
                Char('s') if ctrl && app.overlay == Some(Overlay::Schema) => {
                    app.set_structured_output();
                    app.overlay = None;
                }
                _ => {
                    let input = Input::from(key);
                    match app.overlay {
                        Some(Overlay::System) => app.system_textarea.input(input),
                        Some(Overlay::AddTool) => app.tool_textarea.input(input),
                        _ => app.schema_textarea.input(input),
                    };
                }
            }
            return false;
        }
        Some(Overlay::Credentials) => {
            let keys = app.credential_keys();
            let required = app.required_credentials();
            // Match the stored-then-missing order drawn by the credentials overlay.
            let mut all_items: Vec<String> = keys.clone();
            for var in &required {
                if !keys.contains(var) && !app.is_credential_set(var) {
                    all_items.push(var.clone());
                }
            }
            match key.code {
                Esc => app.overlay = None,
                Up => {
                    let i = app.credentials_state.selected().unwrap_or(0);
                    app.credentials_state.select(Some(i.saturating_sub(1)));
                }
                Down => {
                    let i = app.credentials_state.selected().unwrap_or(0);
                    if !all_items.is_empty() {
                        app.credentials_state
                            .select(Some((i + 1).min(all_items.len() - 1)));
                    }
                }
                Char('a') => {
                    app.credential_name_textarea = TextArea::default();
                    app.credential_value_textarea = TextArea::default();
                    app.overlay = Some(Overlay::AddCredential);
                }
                Char('d') => {
                    app.remove_selected_credential();
                }
                Enter => {
                    if let Some(idx) = app.credentials_state.selected() {
                        if idx < all_items.len() {
                            let name = all_items[idx].clone();
                            app.begin_add_credential(&name);
                        }
                    }
                }
                _ => {}
            }
            return false;
        }
        Some(Overlay::AddCredential) => {
            match key.code {
                Esc => {
                    app.overlay = Some(Overlay::Credentials);
                }
                Tab | BackTab => {
                    app.credential_field_focus = 1 - app.credential_field_focus;
                }
                Enter => {
                    if app.save_credential() {
                        app.overlay = Some(Overlay::Credentials);
                        let keys = app.credential_keys();
                        if !keys.is_empty() {
                            app.credentials_state.select(Some(0));
                        }
                    }
                }
                _ => {
                    let input = Input::from(key);
                    if app.credential_field_focus == 0 {
                        app.credential_name_textarea.input(input);
                    } else {
                        app.credential_value_textarea.input(input);
                    }
                }
            }
            return false;
        }
        Some(Overlay::ToolResult) => {
            match key.code {
                Esc => {
                    app.overlay = None;
                    app.status = "Tool reply cancelled".into();
                }
                Char('j') if ctrl => app.tool_result_textarea.insert_newline(),
                Enter if alt => app.tool_result_textarea.insert_newline(),
                Enter => {
                    app.submit_tool_result();
                    app.overlay = None;
                    continue_turn(app, client);
                }
                _ => {
                    app.tool_result_textarea.input(Input::from(key));
                }
            }
            return false;
        }
        None => {}
    }

    // Editing mode sends text to the composer instead of triggering shortcuts.
    if app.editing {
        match key.code {
            Esc => {
                app.editing = false;
            }
            Enter if alt => app.textarea.insert_newline(),
            Enter => send_message(app, client),
            Tab => {
                app.set_focus(Focus::Sidebar);
            }
            BackTab => {
                app.set_focus(Focus::Transcript);
            }
            Char('j') if ctrl => app.textarea.insert_newline(),
            Char('z') if ctrl => {
                app.textarea.undo();
            }
            Char('y') if ctrl => {
                app.textarea.redo();
            }
            Char('p') if ctrl => app.open_palette(),
            Char('c') if ctrl => {
                if app.in_flight() {
                    cancel_request(app);
                } else {
                    return true;
                }
            }
            _ => {
                app.textarea.input(Input::from(key));
            }
        }
        return false;
    }

    match key.code {
        Char('c') if ctrl => {
            if app.in_flight() {
                cancel_request(app);
            } else {
                return true;
            }
        }
        Char('q') if !ctrl => return true,
        Char('i') => app.set_focus(Focus::Composer),
        Char('p') => app.open_palette(),
        Char('u') => {
            // Restore a cleared chat first (nothing else is in the transcript
            // then); otherwise undo the last single-message deletion.
            let restored = if app.playground.messages.is_empty() {
                app.restore_cleared_chat()
            } else {
                app.undo_last_delete()
            };
            if !restored {
                app.status = "Nothing to restore".into();
            }
        }

        Char('s') if !ctrl => return run_command(app, Cmd::SystemPrompt),
        Char('d') => handle_delete(app),
        Char(c) if c.is_ascii_digit() && c > '0' => app.switch_api((c as u8 - b'1') as usize),
        Tab => {
            if app.focus == Focus::Composer {
                app.editing = false;
            }
            app.set_focus(match app.focus {
                Focus::Sidebar => Focus::Transcript,
                Focus::Transcript => Focus::Composer,
                Focus::Composer => Focus::Sidebar,
            });
        }
        BackTab => {
            if app.focus == Focus::Composer {
                app.editing = false;
            }
            app.set_focus(match app.focus {
                Focus::Sidebar => Focus::Composer,
                Focus::Transcript => Focus::Sidebar,
                Focus::Composer => Focus::Transcript,
            });
        }
        Enter => handle_enter(app, client),
        Up | Down => handle_vertical(app, key.code == Down),
        PageUp => app.scroll_transcript(-(app.layout.transcript.height.max(2) as i32 - 1)),
        PageDown => app.scroll_transcript(app.layout.transcript.height.max(2) as i32 - 1),
        Home => app.message_scroll = 0,
        End => app.message_scroll = u16::MAX,
        Left | Right => handle_horizontal(app, key),
        Esc => {
            if app.in_flight() {
                cancel_request(app);
            } else if app.selected_message.is_some() {
                app.selected_message = None;
                app.status = "Selection cleared".into();
            }
        }
        _ if ctrl => match key.code {
            Char('a') => return run_command(app, Cmd::Attach),
            Char('e') => return run_command(app, Cmd::Export),
            Char('k') => return run_command(app, Cmd::Credentials),
            Char('l') => return run_command(app, Cmd::Load),
            Char('t') => return run_command(app, Cmd::AddTool),
            Char('r') => return run_command(app, Cmd::ReplyAsTool),
            Char('p') => app.open_palette(),
            _ => {}
        },
        _ => {}
    }
    false
}

fn handle_file_dialog_enter(app: &mut App) {
    let idx = app.file_list_state.selected().unwrap_or(0);
    if idx == 0 {
        if let Some(parent) = app.current_dir.parent() {
            app.current_dir = parent.to_path_buf();
            app.update_file_list();
        }
    } else if let Some(path) = app.file_list.get(idx - 1).cloned() {
        if path.is_dir() {
            app.current_dir = path;
            app.update_file_list();
        } else if path
            .extension()
            .map(|e| e == "yaml" || e == "yml")
            .unwrap_or(false)
        {
            match app.load_playground(&path) {
                Ok(()) => app.status = format!("Loaded {}", path.display()),
                Err(e) => app.status = format!("Load error: {}", e),
            }
            app.overlay = None;
        } else {
            match app.attach_file(&path) {
                Ok(()) => app.status = format!("Attached {}", path.display()),
                Err(e) => app.status = format!("Attach error: {}", e),
            }
            app.overlay = None;
        }
    }
}

fn handle_delete(app: &mut App) {
    if app.focus == Focus::Transcript {
        if let Some(idx) = app.selected_message {
            if app.delete_message(idx) {
                let msg_count = app.playground.messages.len();
                if msg_count == 0 {
                    app.selected_message = None;
                } else if idx >= msg_count {
                    app.selected_message = Some(msg_count - 1);
                }
                app.status = "Message deleted".into();
                return;
            }
        }
    }

    let rows = sidebar_rows(app);
    let selected_tool = if app.focus == Focus::Sidebar {
        app.sidebar_state
            .selected()
            .and_then(|i| rows.get(i))
            .and_then(|row| match &row.kind {
                RowKind::Tool(i) => Some(*i),
                _ => None,
            })
    } else {
        None
    };
    match selected_tool {
        Some(i) => {
            if i < app.playground.tools.len() {
                app.playground.tools.remove(i);
                app.status = "Tool removed".into();
            }
        }
        None => {
            if let Some(msg) = app.playground.messages.pop() {
                let idx = app.playground.messages.len();
                app.last_deleted_message = Some((idx, msg));
                app.status = "Message deleted".into();
            }
        }
    }
}

fn handle_enter(app: &mut App, client: &reqwest::Client) {
    match app.focus {
        Focus::Sidebar => {
            let rows = sidebar_rows(app);
            if let Some(row) = app.sidebar_state.selected().and_then(|i| rows.get(i)) {
                match row.kind.clone() {
                    RowKind::Header(i) => app.sections_open[i] = !app.sections_open[i],
                    RowKind::Provider(i) => app.switch_api(i),
                    RowKind::Model => app.begin_edit_model(),
                    RowKind::System => {
                        run_command(app, Cmd::SystemPrompt);
                    }
                    RowKind::Param(k) => app.begin_edit_param(&k),
                    RowKind::Toggle(t) => toggle_switch(app, t),
                    RowKind::AddTool => {
                        run_command(app, Cmd::AddTool);
                    }
                    _ => {}
                }
            }
        }
        _ => {
            if app.textarea.lines().iter().all(|l| l.trim().is_empty()) {
                app.set_focus(Focus::Composer);
            } else {
                send_message(app, client);
            }
        }
    }
}

fn move_sidebar_selection(app: &mut App, down: bool) {
    let rows = sidebar_rows(app);
    let current = app.sidebar_state.selected().unwrap_or(0);
    let next = if down {
        (current.saturating_add(1)..rows.len()).find(|&i| !matches!(rows[i].kind, RowKind::Info))
    } else {
        (0..current)
            .rev()
            .find(|&i| !matches!(rows[i].kind, RowKind::Info))
    };
    if let Some(next) = next {
        app.sidebar_state.select(Some(next));
    }
}

fn handle_vertical(app: &mut App, down: bool) {
    match app.focus {
        Focus::Sidebar => move_sidebar_selection(app, down),
        Focus::Transcript => {
            let msg_count = app.playground.messages.len();
            if msg_count == 0 {
                app.selected_message = None;
                return;
            }
            let current = app.selected_message.unwrap_or(0);
            let next = if down {
                (current + 1).min(msg_count.saturating_sub(1))
            } else {
                current.saturating_sub(1)
            };
            let changed = app.selected_message != Some(next);
            app.selected_message = Some(next);
            if changed {
                app.scroll_selected_into_view();
            }
            // Selection changes do not reorder; keep the status line quiet so
            // the footer keeps showing the last action.
        }
        Focus::Composer => {
            app.scroll_transcript(if down { 1 } else { -1 });
        }
    }
}

fn handle_horizontal(app: &mut App, key: KeyEvent) {
    if app.focus == Focus::Sidebar {
        let rows = sidebar_rows(app);
        if let Some(row) = app.sidebar_state.selected().and_then(|i| rows.get(i)) {
            let right = key.code == KeyCode::Right;
            let big = key.modifiers.contains(KeyModifiers::SHIFT);
            match row.kind.clone() {
                RowKind::Param(k) => adjust_param(app, &k, right, big),
                RowKind::Toggle(t) => toggle_switch(app, t),
                RowKind::Header(i) => app.sections_open[i] = !app.sections_open[i],
                _ => {}
            }
        }
    } else if app.focus == Focus::Transcript {
        if let Some(idx) = app.selected_message {
            let shift = key.modifiers.contains(KeyModifiers::SHIFT);
            if shift {
                if key.code == KeyCode::Left || key.code == KeyCode::Up {
                    if app.move_message_up(idx) {
                        app.selected_message = Some(idx.saturating_sub(1));
                        app.scroll_selected_into_view();
                        app.status = "Message moved up".into();
                    }
                } else if key.code == KeyCode::Right || key.code == KeyCode::Down {
                    if app.move_message_down(idx) {
                        app.selected_message = Some(idx + 1);
                        app.scroll_selected_into_view();
                        app.status = "Message moved down".into();
                    }
                }
            }
        }
    }
}

pub fn run_command(app: &mut App, cmd: Cmd) -> bool {
    match cmd {
        Cmd::Attach | Cmd::Load => {
            app.update_file_list();
            app.overlay = Some(Overlay::FileDialog);
        }
        Cmd::Export => {
            app.export_name.clear();
            app.overlay = Some(Overlay::Export);
        }
        Cmd::SystemPrompt => {
            app.system_textarea = TextArea::from(app.playground.system_prompt.lines());
            app.overlay = Some(Overlay::System);
        }
        Cmd::GetCode => {
            app.overlay_scroll = 0;
            app.overlay = Some(Overlay::GetCode);
        }
        Cmd::EditUrl => app.begin_edit_url(),
        Cmd::ViewYaml => {
            app.overlay_scroll = 0;
            app.overlay = Some(Overlay::ProviderYaml);
        }
        Cmd::AddTool => app.overlay = Some(Overlay::AddTool),
        Cmd::Schema => open_schema(app),
        Cmd::Credentials => app.begin_manage_credentials(),
        Cmd::ClearChat => {
            app.save_clear_checkpoint();
            app.playground.messages.clear();
            app.error_text = None;
            app.selected_message = None;
            app.message_scroll = u16::MAX;
            app.status = "Chat cleared (u restores it)".into();
        }
        Cmd::ReplyAsTool => app.begin_reply_as_tool(),
        Cmd::CancelRequest => cancel_request(app),
        Cmd::Quit => return true,
    }
    false
}

pub fn open_schema(app: &mut App) {
    let current = app
        .playground
        .structured_output
        .as_ref()
        .and_then(|v| serde_yaml::to_string(v).ok())
        .unwrap_or_default();
    app.schema_textarea = TextArea::from(current.lines());
    app.overlay = Some(Overlay::Schema);
}

pub fn toggle_switch(app: &mut App, kind: ToolToggle) {
    match kind {
        ToolToggle::Structured => open_schema(app),
        ToolToggle::Functions => {
            app.playground.tools_enabled = !app.playground.tools_enabled;
            app.status = if app.playground.tools_enabled {
                "Function calling on".into()
            } else {
                "Function calling off".into()
            };
        }
    }
}

pub fn adjust_param(app: &mut App, key: &str, right: bool, big: bool) {
    let def = match app.current_config().parameters.get(key) {
        Some(d) => d.clone(),
        None => return,
    };
    let current = app
        .playground
        .parameters
        .get(key)
        .cloned()
        .unwrap_or_else(|| def.default.clone());
    let new_val = if !def.options.is_empty() {
        let curr_str = current.as_str().unwrap_or("");
        let curr_idx = def.options.iter().position(|o| o == curr_str).unwrap_or(0);
        let new_idx = if right {
            (curr_idx + 1) % def.options.len()
        } else {
            curr_idx.checked_sub(1).unwrap_or(def.options.len() - 1)
        };
        json!(def.options[new_idx])
    } else if def.param_type == "float" {
        let curr = current.as_f64().unwrap_or(0.0);
        let step = if big { 1.0 } else { 0.1 };
        let new_f = if right {
            (curr + step).min(def.max.unwrap_or(f64::MAX))
        } else {
            (curr - step).max(def.min.unwrap_or(f64::MIN))
        };
        json!((new_f * 10.0).round() / 10.0)
    } else if def.param_type == "integer" {
        let curr = current.as_i64().unwrap_or(0);
        let step = if big { 1000 } else { 100 };
        let new_i = if right {
            (curr + step).min(def.max.map(|m| m as i64).unwrap_or(i64::MAX))
        } else {
            (curr - step).max(def.min.map(|m| m as i64).unwrap_or(0))
        };
        json!(new_i)
    } else {
        current.clone()
    };
    app.playground.parameters.insert(key.to_string(), new_val);
}

/// Sends the composer text and spawns the background request.
pub fn send_message(app: &mut App, client: &reqwest::Client) {
    if app.in_flight() {
        app.status = "Still waiting for the previous response...".into();
        return;
    }
    if app.textarea.lines().iter().all(|l| l.trim().is_empty()) {
        app.status = "Nothing to send".into();
        return;
    }
    app.add_user_message();
    spawn_request(app, client);
}

/// Send the current conversation without adding a user turn after a tool result.
pub fn continue_turn(app: &mut App, client: &reqwest::Client) {
    if app.in_flight() {
        app.status = "Still waiting for the previous response...".into();
        return;
    }
    spawn_request(app, client);
}

/// Aborts the in-flight request (one-shot or streaming), if any.
pub fn cancel_request(app: &mut App) {
    if let Some(handle) = app.pending.take() {
        handle.abort();
        app.request_started = None;
        app.status = "Request cancelled".into();
    } else if let Some(handle) = app.stream_handle.take() {
        handle.abort();
        app.stream_rx = None;
        if let Some(idx) = app.streaming_index.take() {
            if let Some(m) = app.playground.messages.get_mut(idx) {
                m.finish_reason = Some("cancelled".into());
            }
        }
        app.request_started = None;
        app.status = "Request cancelled".into();
    } else {
        app.status = "No request in flight".into();
    }
}

fn spawn_request(app: &mut App, client: &reqwest::Client) {
    app.error_text = None;
    app.status = "Sending...".into();
    app.capture_request_model();

    // Built-in providers stream; custom providers use the one-shot path.
    if let Some((url, headers, body)) = app.build_stream_request() {
        app.begin_stream_message();
        let (handle, rx) = crate::stream::spawn_stream(
            client.clone(),
            app.current_config().name.clone(),
            url,
            headers,
            body,
        );
        app.request_started = Some(std::time::Instant::now());
        app.stream_handle = Some(handle);
        app.stream_rx = Some(rx);
        return;
    }

    match app.build_request() {
        Ok((url, headers, body)) => {
            let client = client.clone();
            app.request_started = Some(std::time::Instant::now());
            app.pending = Some(tokio::spawn(async move {
                // Retry transient 429/5xx and transport failures with bounded backoff.
                // Cap each attempt by a timeout so a hung request cannot stall the playground.
                const MAX_ATTEMPTS: u32 = 3;
                const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
                let mut attempt = 0u32;
                loop {
                    attempt += 1;
                    let mut req = client.post(&url);
                    for (k, v) in &headers {
                        req = req.header(k, v);
                    }
                    let fut = async {
                        let resp = req.json(&body).send().await?;
                        let status = resp.status();
                        let json = resp.json::<serde_json::Value>().await?;
                        Ok::<(reqwest::StatusCode, serde_json::Value), reqwest::Error>((
                            status, json,
                        ))
                    };
                    match tokio::time::timeout(TIMEOUT, fut).await {
                        Err(_elapsed) => {
                            return RequestOutcome::Failed {
                                message: format!("Request timed out after {}s", TIMEOUT.as_secs()),
                            };
                        }
                        Ok(Err(e)) => {
                            if attempt < MAX_ATTEMPTS {
                                tokio::time::sleep(std::time::Duration::from_millis(
                                    500 * attempt as u64,
                                ))
                                .await;
                                continue;
                            }
                            return RequestOutcome::Failed {
                                message: format!("Request error: {}", e),
                            };
                        }
                        Ok(Ok((status, json))) => {
                            let transient = status.as_u16() == 429 || status.is_server_error();
                            if transient && attempt < MAX_ATTEMPTS {
                                tokio::time::sleep(std::time::Duration::from_millis(
                                    500 * attempt as u64,
                                ))
                                .await;
                                continue;
                            }
                            return RequestOutcome::Response { status, json };
                        }
                    }
                }
            }));
        }
        Err(e) => {
            app.status = format!("Build error: {}", e);
        }
    }
}

/// Insert a bracketed paste into whichever editor has focus.
pub fn paste_into_focused(app: &mut App, text: &str) {
    fn put(area: &mut TextArea, text: &str) {
        area.insert_str(text);
    }
    match app.overlay {
        Some(Overlay::System) => put(&mut app.system_textarea, text),
        Some(Overlay::AddTool) => put(&mut app.tool_textarea, text),
        Some(Overlay::Schema) => put(&mut app.schema_textarea, text),
        Some(Overlay::BaseUrl) => put(&mut app.url_textarea, text),
        Some(Overlay::Model) => put(&mut app.model_textarea, text),
        Some(Overlay::EditParam(_)) => put(&mut app.param_textarea, text),
        Some(Overlay::ToolResult) => put(&mut app.tool_result_textarea, text),
        Some(Overlay::AddCredential) => {
            if app.credential_field_focus == 0 {
                put(&mut app.credential_name_textarea, text);
            } else {
                put(&mut app.credential_value_textarea, text);
            }
        }
        Some(Overlay::Export) => {
            app.export_name.push_str(&text.replace('\n', " "));
        }
        Some(Overlay::Palette) => {
            for c in text.chars().filter(|c| *c != '\n' && *c != '\r') {
                app.palette_query.push(c);
            }
            app.palette_state.select(Some(0));
        }
        Some(_) => {}
        None => {
            if app.editing {
                put(&mut app.textarea, text);
            } else {
                app.set_focus(Focus::Composer);
                put(&mut app.textarea, text);
            }
        }
    }
}

/// Handle mouse events. Returns true to quit.
pub fn handle_mouse(app: &mut App, client: &reqwest::Client, mouse: MouseEvent) -> bool {
    match mouse.kind {
        MouseEventKind::Down(MouseButton::Left) => {
            handle_click(app, client, mouse.column, mouse.row)
        }
        MouseEventKind::ScrollUp => handle_scroll(app, mouse.column, mouse.row, false),
        MouseEventKind::ScrollDown => handle_scroll(app, mouse.column, mouse.row, true),
        _ => false,
    }
}

fn handle_click(app: &mut App, client: &reqwest::Client, x: u16, y: u16) -> bool {
    if let Some(ref overlay) = app.overlay.clone() {
        if let Some(area) = app.layout.overlay {
            if !contains(area, x, y) {
                // System applies edits on an outside click; other non-editor overlays close.
                match overlay {
                    Overlay::System => {
                        app.playground.system_prompt = app.system_textarea.lines().join("\n");
                        app.overlay = None;
                    }
                    Overlay::AddTool
                    | Overlay::Schema
                    | Overlay::BaseUrl
                    | Overlay::Model
                    | Overlay::ToolResult
                    | Overlay::EditParam(_) => {
                        // These text-entry overlays stay open on outside clicks.
                    }
                    _ => app.overlay = None,
                }
                return false;
            }

            return handle_overlay_click(app, client, overlay.clone(), area, x, y);
        }
        return false;
    }

    if let Some(sidebar) = app.layout.sidebar {
        if contains(sidebar, x, y) {
            app.set_focus(Focus::Sidebar);
            if sidebar_url_at_y(sidebar, y) {
                app.begin_edit_url();
                return false;
            }
            if let Some(row_idx) = sidebar_row_at_y(app, sidebar, y) {
                app.sidebar_state.select(Some(row_idx));
                // A row click selects and activates it.
                handle_sidebar_activate(app);
            }
            return false;
        }
    }

    if contains(app.layout.transcript, x, y) {
        app.set_focus(Focus::Transcript);
        if let Some((idx, action)) = message_at_position(app, app.layout.transcript, x, y) {
            match action {
                0 => {
                    // Select
                    app.selected_message = Some(idx);
                    app.scroll_selected_into_view();
                }
                1 => {
                    // Move up
                    if app.move_message_up(idx) {
                        app.selected_message = Some(idx.saturating_sub(1));
                        app.status = "Message moved up".into();
                    }
                }
                2 => {
                    // Move down
                    if app.move_message_down(idx) {
                        app.selected_message = Some(idx + 1);
                        app.status = "Message moved down".into();
                    }
                }
                3 => {
                    // Delete
                    if app.delete_message(idx) {
                        let msg_count = app.playground.messages.len();
                        if msg_count == 0 {
                            app.selected_message = None;
                        } else if idx >= msg_count {
                            app.selected_message = Some(msg_count - 1);
                        }
                        app.status = "Message deleted".into();
                    }
                }
                _ => {}
            }
        }
        return false;
    }

    if contains(app.layout.composer, x, y) {
        app.set_focus(Focus::Composer);
        return false;
    }

    if contains(app.layout.chips, x, y) {
        // The attach chip occupies the first 12 columns.
        if x < app.layout.chips.x + 12 {
            run_command(app, Cmd::Attach);
        }
        return false;
    }

    false
}

fn handle_overlay_click(
    app: &mut App,
    _client: &reqwest::Client,
    overlay: Overlay,
    area: Rect,
    _x: u16,
    y: u16,
) -> bool {
    match overlay {
        Overlay::FileDialog => {
            let item_count = app.file_list.len() + 1; // +1 for ".."
            if let Some(idx) = overlay_list_item_at_y(area, y, item_count) {
                app.file_list_state.select(Some(idx));
                handle_file_dialog_enter(app);
            }
        }
        Overlay::Palette => {
            let matches = filtered_commands(&app.palette_query);
            if let Some(idx) = overlay_list_item_at_y(area, y, matches.len()) {
                app.palette_state.select(Some(idx));
                if let Some((cmd, _, _)) = matches.get(idx) {
                    let opened_other = matches!(*cmd, Cmd::AddTool | Cmd::Schema);
                    if !opened_other {
                        app.overlay = None;
                    }
                    return run_command(app, *cmd);
                }
            }
        }
        Overlay::Credentials => {
            let keys = app.credential_keys();
            let required = app.required_credentials();
            let mut all_items: Vec<String> = keys.clone();
            for var in &required {
                if !keys.contains(var) && !app.is_credential_set(var) {
                    all_items.push(var.clone());
                }
            }
            if !all_items.is_empty() {
                if let Some(idx) = overlay_list_item_at_y(area, y, all_items.len()) {
                    let is_selected = app.credentials_state.selected() == Some(idx);
                    app.credentials_state.select(Some(idx));
                    if is_selected {
                        // Clicking the selected row opens the editor, like Enter.
                        let name = all_items[idx].clone();
                        app.begin_add_credential(&name);
                    }
                }
            }
        }
        _ => {
            // Other overlays do not have clickable lists.
        }
    }
    false
}

fn handle_scroll(app: &mut App, x: u16, y: u16, down: bool) -> bool {
    if app.overlay.is_some() {
        if let Some(area) = app.layout.overlay {
            if contains(area, x, y) {
                match &app.overlay {
                    Some(Overlay::FileDialog) => {
                        let i = app.file_list_state.selected().unwrap_or(0);
                        let max = app.file_list.len();
                        let next = if down {
                            (i + 1).min(max)
                        } else {
                            i.saturating_sub(1)
                        };
                        app.file_list_state.select(Some(next));
                    }
                    Some(Overlay::Palette) => {
                        let i = app.palette_state.selected().unwrap_or(0);
                        let n = filtered_commands(&app.palette_query).len();
                        if n > 0 {
                            let next = if down {
                                (i + 1).min(n - 1)
                            } else {
                                i.saturating_sub(1)
                            };
                            app.palette_state.select(Some(next));
                        }
                    }
                    Some(Overlay::GetCode) | Some(Overlay::ProviderYaml) => {
                        app.overlay_scroll = if down {
                            app.overlay_scroll.saturating_add(3)
                        } else {
                            app.overlay_scroll.saturating_sub(3)
                        };
                    }
                    Some(Overlay::Credentials) => {
                        let keys = app.credential_keys();
                        let required = app.required_credentials();
                        let mut item_count = keys.len();
                        for var in &required {
                            if !keys.contains(var) && !app.is_credential_set(var) {
                                item_count += 1;
                            }
                        }
                        if item_count > 0 {
                            let i = app.credentials_state.selected().unwrap_or(0);
                            let next = if down {
                                (i + 1).min(item_count - 1)
                            } else {
                                i.saturating_sub(1)
                            };
                            app.credentials_state.select(Some(next));
                        }
                    }
                    _ => {}
                }
                return false;
            }
        }
    }

    if let Some(sidebar) = app.layout.sidebar {
        if contains(sidebar, x, y) {
            move_sidebar_selection(app, down);
            return false;
        }
    }

    if contains(app.layout.transcript, x, y) {
        let scroll_amount = 3u16;
        app.scroll_transcript(if down {
            scroll_amount as i32
        } else {
            -(scroll_amount as i32)
        });
        return false;
    }

    false
}

fn handle_sidebar_activate(app: &mut App) {
    let rows = sidebar_rows(app);
    if let Some(row) = app.sidebar_state.selected().and_then(|i| rows.get(i)) {
        match row.kind.clone() {
            RowKind::Header(i) => app.sections_open[i] = !app.sections_open[i],
            RowKind::Provider(i) => app.switch_api(i),
            RowKind::Model => app.begin_edit_model(),
            RowKind::System => {
                run_command(app, Cmd::SystemPrompt);
            }
            RowKind::Param(k) => app.begin_edit_param(&k),
            RowKind::Toggle(t) => toggle_switch(app, t),
            RowKind::AddTool => {
                run_command(app, Cmd::AddTool);
            }
            _ => {}
        }
    }
}

fn sidebar_row_at_y(app: &App, area: Rect, y: u16) -> Option<usize> {
    use ratatui::layout::Margin;

    let inner = area.inner(Margin {
        horizontal: 1,
        vertical: 1,
    });

    if y < inner.y || y >= inner.y + inner.height {
        return None;
    }

    // Four run-settings header lines plus the fixed model section heading.
    let header_height = 5usize;
    let relative_y = (y - inner.y) as usize;

    if relative_y < header_height {
        return None;
    }

    let row_index = relative_y - header_height + app.sidebar_scroll;
    let rows = sidebar_rows(app);

    match rows.get(row_index) {
        Some(row) if !matches!(row.kind, RowKind::Info) => Some(row_index),
        _ => None,
    }
}

fn contains(rect: Rect, x: u16, y: u16) -> bool {
    x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DEFAULT_CONFIGS;
    use crate::ui::AppLayout;

    #[test]
    fn clicking_sidebar_url_opens_base_url_editor() {
        let cfg = serde_yaml::from_str(DEFAULT_CONFIGS[0].1).unwrap();
        let mut app = App::new(vec![cfg]);
        let expected = app.active_base_url();
        app.layout = AppLayout {
            sidebar: Some(Rect::new(10, 5, 38, 20)),
            ..Default::default()
        };
        let client = reqwest::Client::new();
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 20,
            row: 8,
            modifiers: KeyModifiers::NONE,
        };

        assert!(!handle_mouse(&mut app, &client, click));
        assert!(app.overlay == Some(Overlay::BaseUrl));
        assert_eq!(app.url_textarea.lines().join("\n"), expected);
    }

    #[test]
    fn model_row_edits_without_changing_collapsible_sections() {
        let cfg = serde_yaml::from_str(DEFAULT_CONFIGS[0].1).unwrap();
        let mut app = App::new(vec![cfg]);
        let client = reqwest::Client::new();
        app.focus = Focus::Sidebar;
        app.sidebar_state.select(Some(0));
        let sections = app.sections_open;

        handle_key(
            &mut app,
            &client,
            KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        );
        assert_eq!(app.sections_open, sections);
        assert!(app.overlay == None);

        handle_key(
            &mut app,
            &client,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        );
        assert!(app.overlay == Some(Overlay::Model));
        assert_eq!(app.sections_open, sections);

        app.model_textarea = TextArea::from(vec!["discard-me".to_string()]);
        handle_key(
            &mut app,
            &client,
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        );
        assert!(app.overlay == None);
        assert_eq!(app.current_model(), "gpt-4o");
    }

    #[test]
    fn clicking_model_value_opens_manual_editor() {
        let cfg = serde_yaml::from_str(DEFAULT_CONFIGS[0].1).unwrap();
        let mut app = App::new(vec![cfg]);
        app.layout = AppLayout {
            sidebar: Some(Rect::new(10, 5, 38, 20)),
            ..Default::default()
        };
        let client = reqwest::Client::new();
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 20,
            row: 11,
            modifiers: KeyModifiers::NONE,
        };

        assert!(!handle_mouse(&mut app, &client, click));
        assert!(app.overlay == Some(Overlay::Model));
        assert_eq!(app.sidebar_state.selected(), Some(0));
    }

    #[test]
    fn navigation_skips_system_prompt_heading_without_collapsing_it() {
        let cfg = serde_yaml::from_str(DEFAULT_CONFIGS[0].1).unwrap();
        let mut app = App::new(vec![cfg]);
        let client = reqwest::Client::new();
        app.focus = Focus::Sidebar;
        let rows = sidebar_rows(&app);
        let heading = rows
            .iter()
            .position(|row| row.label == "system prompt")
            .unwrap();
        let previous = (0..heading)
            .rev()
            .find(|&i| !matches!(rows[i].kind, RowKind::Info))
            .unwrap();
        let system_prompt = rows
            .iter()
            .position(|row| matches!(row.kind, RowKind::System))
            .unwrap();
        let sections = app.sections_open;
        app.sidebar_state.select(Some(previous));

        handle_key(
            &mut app,
            &client,
            KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        );
        assert_eq!(app.sidebar_state.selected(), Some(system_prompt));
        assert_eq!(app.sections_open, sections);

        handle_key(
            &mut app,
            &client,
            KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        );
        assert_eq!(app.sidebar_state.selected(), Some(previous));

        app.sidebar_state.select(Some(system_prompt));
        handle_key(
            &mut app,
            &client,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        );
        assert!(app.overlay == Some(Overlay::System));
        assert_eq!(app.sections_open, sections);
    }
}
