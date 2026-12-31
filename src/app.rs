use crate::config::ApiConfig;
use crate::credentials::Credentials;
use crate::graphics::ThumbnailCache;
use crate::playground::{Attachment, Message, Playground, ToolDef};
use crate::request::{BuiltRequest, RequestBuilder, RequestOutcome, ResponseParser};
use crate::state::{Focus, Overlay};
use crate::stream::StreamEvent;

use crate::ui::AppLayout;
use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ratatui::widgets::ListState;
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tui_textarea::{CursorMove, TextArea};

pub struct App<'a> {
    pub configs: Vec<ApiConfig>,
    pub current_config: usize,
    pub playground: Playground,
    pub focus: Focus,
    pub overlay: Option<Overlay>,
    /// Whether composer keys edit text instead of triggering normal-mode shortcuts.
    pub editing: bool,
    pub textarea: TextArea<'a>,
    pub system_textarea: TextArea<'a>,
    pub tool_textarea: TextArea<'a>,
    pub schema_textarea: TextArea<'a>,
    pub url_textarea: TextArea<'a>,
    pub model_textarea: TextArea<'a>,
    pub param_textarea: TextArea<'a>,
    pub credential_name_textarea: TextArea<'a>,
    pub credential_value_textarea: TextArea<'a>,
    /// Composer for the pending tool call's result (reply-as-tool).
    pub tool_result_textarea: TextArea<'a>,
    /// Id / name of the tool call being answered by `tool_result_textarea`.
    pub tool_result_id: Option<String>,
    pub tool_result_name: Option<String>,
    /// Last request error, shown as a red turn at the end of the transcript.
    pub error_text: Option<String>,
    pub status: String,
    pub sidebar_state: ListState,
    pub sections_open: [bool; 4],
    pub sidebar_scroll: usize,
    pub palette_state: ListState,
    /// Filter typed into the command palette; empty shows all commands.
    pub palette_query: String,
    pub message_scroll: u16,
    pub overlay_scroll: u16,
    pub export_name: String,
    pub file_list: Vec<PathBuf>,
    pub file_list_state: ListState,
    pub current_dir: PathBuf,
    /// Base URL overrides keyed by provider name.
    pub url_overrides: HashMap<String, String>,
    /// In-flight model request, if any.
    pub pending: Option<tokio::task::JoinHandle<RequestOutcome>>,
    pub request_started: Option<Instant>,
    /// Streaming request state: the task handle, its event channel, and the
    /// index of the assistant message being filled in as tokens arrive.
    pub stream_handle: Option<tokio::task::JoinHandle<()>>,
    pub stream_rx: Option<tokio::sync::mpsc::UnboundedReceiver<crate::stream::StreamEvent>>,
    pub streaming_index: Option<usize>,
    /// Tokens reported by the last response.
    pub usage_tokens: Option<u64>,
    /// Model ID captured when the in-flight request was sent.
    pub request_model: Option<String>,
    /// Whether a streamed response already reported an error, so the closed
    /// channel does not overwrite the status with "Response received".
    pub stream_failed: bool,
    /// Checkpoint of messages before `Clear chat`, so it can be undone.
    pub clear_chat_checkpoint: Option<Vec<crate::playground::Message>>,
    /// The most recently deleted message with its original index, for `u`.
    pub last_deleted_message: Option<(usize, crate::playground::Message)>,
    /// Monotonic frame counter for spinner animation.
    pub tick: u64,
    pub layout: AppLayout,
    pub credentials: Credentials,
    /// Selected credential in the credentials overlay.
    pub credentials_state: ListState,
    /// Which field is focused in the add credential form (0 = name, 1 = value).
    pub credential_field_focus: usize,
    pub thumbnail_cache: ThumbnailCache,
    /// Currently selected message index in the transcript (for reordering).
    pub selected_message: Option<usize>,
}

impl<'a> App<'a> {
    pub fn new(configs: Vec<ApiConfig>) -> Self {
        let mut playground = Playground::default();
        playground.tools_enabled = true;
        if let Some(cfg) = configs.first() {
            playground.api = cfg.name.clone();
            for (k, v) in &cfg.parameters {
                playground.parameters.insert(k.clone(), v.default.clone());
            }
        }
        let mut sidebar_state = ListState::default();
        sidebar_state.select(Some(0));

        let credentials = Credentials::load().unwrap_or_default();

        Self {
            configs,
            current_config: 0,
            playground,
            focus: Focus::Composer,
            overlay: None,
            editing: false,
            textarea: TextArea::default(),
            system_textarea: TextArea::default(),
            tool_textarea: TextArea::default(),
            schema_textarea: TextArea::default(),
            url_textarea: TextArea::default(),
            model_textarea: TextArea::default(),
            param_textarea: TextArea::default(),
            credential_name_textarea: TextArea::default(),
            credential_value_textarea: TextArea::default(),
            tool_result_textarea: TextArea::default(),
            tool_result_id: None,
            tool_result_name: None,
            error_text: None,
            status: "Press 'i' or Tab to type · Ctrl+P commands".into(),
            sidebar_state,
            sections_open: [true; 4],
            sidebar_scroll: 0,
            palette_state: ListState::default(),
            palette_query: String::new(),
            message_scroll: u16::MAX,
            overlay_scroll: 0,
            export_name: String::new(),
            file_list: Vec::new(),
            file_list_state: ListState::default(),
            current_dir: std::env::current_dir().unwrap_or_default(),
            url_overrides: HashMap::new(),
            pending: None,
            request_started: None,
            stream_handle: None,
            stream_rx: None,
            streaming_index: None,
            usage_tokens: None,
            request_model: None,
            stream_failed: false,
            clear_chat_checkpoint: None,
            last_deleted_message: None,
            tick: 0,
            layout: AppLayout::default(),
            credentials,
            credentials_state: ListState::default(),
            credential_field_focus: 0,
            thumbnail_cache: ThumbnailCache::new(),
            selected_message: None,
        }
    }

    /// Open the command palette with a fresh query.
    pub fn open_palette(&mut self) {
        self.palette_query.clear();
        self.palette_state.select(Some(0));
        self.overlay = Some(Overlay::Palette);
    }

    /// Move keyboard focus between panes. Only the composer edits text, so
    /// focusing any other pane leaves editing mode.
    pub fn set_focus(&mut self, focus: Focus) {
        self.focus = focus;
        self.editing = focus == Focus::Composer;
    }

    pub fn current_config(&self) -> &ApiConfig {
        &self.configs[self.current_config]
    }

    pub fn switch_api(&mut self, idx: usize) {
        if idx < self.configs.len() {
            self.current_config = idx;
            self.playground.api = self.configs[idx].name.clone();
            self.playground.parameters.clear();
            for (k, v) in &self.configs[idx].parameters {
                self.playground
                    .parameters
                    .insert(k.clone(), v.default.clone());
            }
        }
    }

    /// Provider override when set, otherwise the YAML base URL.
    pub fn active_base_url(&self) -> String {
        let cfg = self.current_config();
        self.url_overrides
            .get(&cfg.name)
            .cloned()
            .unwrap_or_else(|| cfg.base_url.clone())
    }

    /// Full request URL for the current provider, before template expansion.
    pub fn active_url(&self) -> String {
        self.current_config().request_url(&self.active_base_url())
    }

    /// Expands `${model}` in a URL template.
    pub fn resolve_url(&self, url: &str) -> String {
        let model = self
            .playground
            .parameters
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("gpt-4o");
        url.replace("${model}", model)
    }

    pub fn begin_edit_url(&mut self) {
        self.url_textarea = TextArea::from(self.active_base_url().lines());
        self.overlay = Some(Overlay::BaseUrl);
    }

    pub fn commit_url(&mut self) -> bool {
        let name = self.current_config().name.clone();
        let default = self.current_config().base_url.clone();
        let url = self.url_textarea.lines().join(" ").trim().to_string();

        if url.is_empty() || url == default {
            self.url_overrides.remove(&name);
            self.status = "Base URL reset to config default".into();
            return true;
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            self.status = "Invalid URL: must start with http:// or https://".into();
            return false;
        }
        self.url_overrides.insert(name, url);
        self.status = "Base URL updated (Ctrl+S: write to disk)".into();
        true
    }

    pub fn save_base_url(&mut self) {
        match self.write_base_url_to_disk() {
            Ok(path) => self.status = format!("Wrote base URL to {}", path.display()),
            Err(e) => self.status = format!("Save error: {}", e),
        }
    }

    pub fn write_base_url_to_disk(&mut self) -> Result<PathBuf> {
        let idx = self.current_config;
        let path = self.configs[idx].path.clone();
        let url = self.active_base_url();
        let scalar = serde_yaml::to_string(&url)?;
        let line = format!("base_url: {}", scalar.trim_end());

        let content =
            fs::read_to_string(&path).with_context(|| format!("Reading {}", path.display()))?;
        let mut lines: Vec<String> = content.lines().map(str::to_owned).collect();
        match lines.iter().position(|l| l.starts_with("base_url:")) {
            Some(i) => lines[i] = line,
            None => {
                let at = lines
                    .iter()
                    .position(|l| l.starts_with("name:"))
                    .map_or(0, |i| i + 1);
                lines.insert(at, line);
            }
        }
        let mut out = lines.join("\n");
        out.push('\n');
        fs::write(&path, out).with_context(|| format!("Writing {}", path.display()))?;

        self.configs[idx].base_url = url;
        self.url_overrides.remove(&self.configs[idx].name);
        Ok(path)
    }

    /// Scroll the transcript by `delta` lines (negative scrolls back).
    /// Reaching the bottom re-arms the follow-latest sentinel.
    pub fn scroll_transcript(&mut self, delta: i32) {
        let max_scroll = self.layout.transcript_max_scroll;
        let current = if self.message_scroll == u16::MAX {
            max_scroll
        } else {
            self.message_scroll.min(max_scroll)
        };
        let next = if delta >= 0 {
            current.saturating_add(delta as u16).min(max_scroll)
        } else {
            current.saturating_sub((-delta) as u16)
        };
        self.message_scroll = if next >= max_scroll {
            u16::MAX
        } else {
            next
        };
    }

    /// Snapshot the model ID before the upcoming request replaces `parameters`.
    /// Used to record which model produced an assistant message.
    pub fn capture_request_model(&mut self) {
        self.request_model = Some(self.current_model());
    }

    pub fn add_user_message(&mut self) {
        let content = self.textarea.lines().join("\n");
        if content.trim().is_empty() {
            return;
        }
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .ok();
        self.playground.messages.push(Message {
            role: "user".into(),
            content,
            model: None,
            attachments: Vec::new(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_name: None,
            duration_ms: None,
            tokens: None,
            timestamp,
            finish_reason: None,
        });
        self.textarea = TextArea::default();
        self.message_scroll = u16::MAX;
    }

    pub fn attach_file(&mut self, path: &PathBuf) -> Result<()> {
        let data = fs::read(path)?;
        let base64_data = STANDARD.encode(&data);
        let mime = mime_guess::from_path(path)
            .first_or_octet_stream()
            .to_string();
        let filename = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();

        if let Some(msg) = self.playground.messages.last_mut() {
            if msg.role == "user" {
                msg.attachments.push(Attachment {
                    filename,
                    mime_type: mime,
                    data: base64_data,
                });
                return Ok(());
            }
        }
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .ok();
        self.playground.messages.push(Message {
            role: "user".into(),
            content: String::new(),
            model: None,
            attachments: vec![Attachment {
                filename,
                mime_type: mime,
                data: base64_data,
            }],
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_name: None,
            duration_ms: None,
            tokens: None,
            timestamp,
            finish_reason: None,
        });
        Ok(())
    }

    pub fn add_tool(&mut self) {
        let yaml = self.tool_textarea.lines().join("\n");
        if let Ok(tool) = serde_yaml::from_str::<ToolDef>(&yaml) {
            self.playground.tools.push(tool);
            self.tool_textarea = TextArea::default();
            self.status = "Tool added".into();
        } else {
            self.status = "Invalid tool YAML".into();
        }
    }

    pub fn set_structured_output(&mut self) {
        let yaml = self.schema_textarea.lines().join("\n");
        if yaml.trim().is_empty() {
            self.playground.structured_output = None;
            self.status = "Schema cleared".into();
        } else if let Ok(schema) = serde_yaml::from_str::<Value>(&yaml) {
            self.playground.structured_output = Some(schema);
            self.status = "Schema set".into();
        } else {
            self.status = "Invalid schema YAML".into();
        }
    }

    /// Active model ID, using the same fallback as request construction.
    pub fn current_model(&self) -> String {
        self.playground
            .parameters
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("gpt-4o")
            .to_string()
    }

    pub fn begin_edit_model(&mut self) {
        let mut textarea = TextArea::from(vec![self.current_model()]);
        textarea.move_cursor(CursorMove::End);
        self.model_textarea = textarea;
        self.overlay = Some(Overlay::Model);
    }

    /// Commits a manual model ID without applying parameter option validation.
    pub fn commit_model(&mut self) -> bool {
        let model = self.model_textarea.lines().join("").trim().to_string();
        if model.is_empty() {
            self.status = "Model ID cannot be empty".into();
            return false;
        }
        self.playground
            .parameters
            .insert("model".into(), Value::String(model));
        self.status = "Model updated".into();
        true
    }

    pub fn begin_edit_param(&mut self, key: &str) {
        let def = match self.current_config().parameters.get(key) {
            Some(d) => d,
            None => return,
        };
        let current = self
            .playground
            .parameters
            .get(key)
            .cloned()
            .unwrap_or_else(|| def.default.clone());
        let display = match current.as_str() {
            Some(s) => s.to_string(),
            None => current.to_string(),
        };
        self.param_textarea = TextArea::from(vec![display]);
        self.overlay = Some(Overlay::EditParam(key.to_string()));
    }

    /// Commits the edited parameter value. Returns false if validation fails.
    pub fn commit_param(&mut self, key: &str) -> bool {
        let def = match self.current_config().parameters.get(key) {
            Some(d) => d.clone(),
            None => return false,
        };
        let input = self.param_textarea.lines().join("").trim().to_string();

        if input.is_empty() {
            self.playground
                .parameters
                .insert(key.to_string(), def.default.clone());
            self.status = format!("{} reset to default", key);
            return true;
        }

        if !def.options.is_empty() {
            if def.options.contains(&input) {
                self.playground
                    .parameters
                    .insert(key.to_string(), Value::String(input));
                self.status = format!("{} updated", key);
                return true;
            } else {
                self.status = format!("Invalid value. Options: {}", def.options.join(", "));
                return false;
            }
        }

        if def.param_type == "float" {
            match input.parse::<f64>() {
                Ok(val) => {
                    if let Some(min) = def.min {
                        if val < min {
                            self.status = format!("Value must be at least {}", min);
                            return false;
                        }
                    }
                    if let Some(max) = def.max {
                        if val > max {
                            self.status = format!("Value must be at most {}", max);
                            return false;
                        }
                    }
                    let rounded = (val * 10.0).round() / 10.0;
                    self.playground
                        .parameters
                        .insert(key.to_string(), Value::from(rounded));
                    self.status = format!("{} updated", key);
                    return true;
                }
                Err(_) => {
                    self.status = "Invalid number".into();
                    return false;
                }
            }
        }

        if def.param_type == "integer" {
            match input.parse::<i64>() {
                Ok(val) => {
                    if let Some(min) = def.min {
                        if val < min as i64 {
                            self.status = format!("Value must be at least {}", min as i64);
                            return false;
                        }
                    }
                    if let Some(max) = def.max {
                        if val > max as i64 {
                            self.status = format!("Value must be at most {}", max as i64);
                            return false;
                        }
                    }
                    self.playground
                        .parameters
                        .insert(key.to_string(), Value::from(val));
                    self.status = format!("{} updated", key);
                    return true;
                }
                Err(_) => {
                    self.status = "Invalid integer".into();
                    return false;
                }
            }
        }

        self.playground
            .parameters
            .insert(key.to_string(), Value::String(input));
        self.status = format!("{} updated", key);
        true
    }

    pub fn build_request(&self) -> Result<BuiltRequest> {
        let builder = RequestBuilder::new(
            self.current_config(),
            &self.playground,
            self.active_base_url(),
            &self.credentials,
        );
        builder.build()
    }

    pub fn parse_response(&self, body: &Value) -> (String, Vec<crate::playground::ToolCall>) {
        let parser = ResponseParser::new(self.current_config());
        parser.parse(body)
    }

    pub fn usage_tokens_from(&self, body: &Value) -> Option<u64> {
        let parser = ResponseParser::new(self.current_config());
        parser.usage_tokens(body)
    }

    pub fn finish_reason_from(&self, body: &Value) -> Option<String> {
        let parser = ResponseParser::new(self.current_config());
        parser.finish_reason(body)
    }

    /// Open the reply-as-tool composer targeting the first tool call that has
    /// not been answered yet.
    pub fn begin_reply_as_tool(&mut self) {
        let answered: std::collections::HashSet<String> = self
            .playground
            .messages
            .iter()
            .filter(|m| m.role == "tool")
            .filter_map(|m| m.tool_call_id.clone())
            .collect();
        let mut target: Option<(String, String)> = None;
        'outer: for m in &self.playground.messages {
            if m.role == "assistant" {
                for tc in &m.tool_calls {
                    if !answered.contains(&tc.id) {
                        target = Some((tc.id.clone(), tc.name.clone()));
                        break 'outer;
                    }
                }
            }
        }
        match target {
            Some((id, name)) => {
                self.tool_result_id = Some(id);
                self.tool_result_name = Some(name.clone());
                self.tool_result_textarea = TextArea::from(vec![String::from("{}")]);
                self.status = format!("Replying to tool call: {}", name);
                self.overlay = Some(Overlay::ToolResult);
            }
            None => self.status = "No pending tool call to answer".into(),
        }
    }

    pub fn submit_tool_result(&mut self) {
        let content = self.tool_result_textarea.lines().join("\n");
        if let Some(id) = self.tool_result_id.take() {
            let name = self.tool_result_name.take();
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .ok();
            self.playground.messages.push(Message {
                role: "tool".into(),
                content,
                model: None,
                attachments: Vec::new(),
                tool_calls: Vec::new(),
                tool_call_id: Some(id),
                tool_name: name,
                duration_ms: None,
                tokens: None,
                timestamp,
                finish_reason: None,
            });
            self.message_scroll = u16::MAX;
            self.status = "Tool result added, continuing...".into();
        }
    }

    /// Whether a request (streaming or one-shot) is currently in flight.
    pub fn in_flight(&self) -> bool {
        self.pending.is_some() || self.stream_handle.is_some()
    }

    /// Build a streaming request for providers that support it; `None` for
    /// custom providers, which use the one-shot path.
    pub fn build_stream_request(&self) -> Option<BuiltRequest> {
        RequestBuilder::new(
            self.current_config(),
            &self.playground,
            self.active_base_url(),
            &self.credentials,
        )
        .build_stream()
        .ok()
        .flatten()
    }

    /// Push the empty assistant message that streaming deltas fill in.
    pub fn begin_stream_message(&mut self) {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .ok();
        self.playground.messages.push(Message {
            role: "assistant".into(),
            content: String::new(),
            model: None,
            attachments: Vec::new(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_name: None,
            duration_ms: None,
            tokens: None,
            timestamp,
            finish_reason: None,
        });
        self.streaming_index = Some(self.playground.messages.len() - 1);
        self.message_scroll = u16::MAX;
    }

    /// Apply one streamed event to the in-progress assistant message.
    pub fn apply_stream_event(&mut self, ev: StreamEvent) {
        let Some(idx) = self.streaming_index else {
            if let StreamEvent::Failed(m) = ev {
                self.error_text = Some(m);
            }
            return;
        };
        match ev {
            StreamEvent::Delta(text) => {
                if let Some(m) = self.playground.messages.get_mut(idx) {
                    m.content.push_str(&text);
                }
                self.status = "Streaming...".into();
            }
            StreamEvent::Usage(n) => {
                if let Some(m) = self.playground.messages.get_mut(idx) {
                    m.tokens = Some(n);
                }
                self.usage_tokens = Some(n);
            }
            StreamEvent::FinishReason(fr) => {
                if let Some(m) = self.playground.messages.get_mut(idx) {
                    m.finish_reason = Some(fr);
                }
            }
            StreamEvent::ToolCalls(tcs) => {
                if let Some(m) = self.playground.messages.get_mut(idx) {
                    m.tool_calls = tcs;
                }
            }
            StreamEvent::Failed(msg) => {
                let empty = self
                    .playground
                    .messages
                    .get(idx)
                    .map(|m| m.content.is_empty() && m.tool_calls.is_empty())
                    .unwrap_or(false);
                if empty {
                    self.playground.messages.remove(idx);
                    self.streaming_index = None;
                }
                self.stream_failed = true;
                self.message_scroll = u16::MAX;
                self.error_text = Some(msg.clone());
                self.status = msg;
            }
        }
    }

    /// Finalize a finished stream (channel closed): record duration and reset.
    pub fn finish_stream(&mut self) {
        self.stream_rx = None;
        self.stream_handle = None;
        let duration_ms = self
            .request_started
            .take()
            .map(|t| t.elapsed().as_millis() as u64);
        if let Some(idx) = self.streaming_index.take() {
            if let Some(m) = self.playground.messages.get_mut(idx) {
                m.duration_ms = duration_ms;
                if m.model.is_none() {
                    m.model = self.request_model.take();
                }
            }
        }
        // A failed stream already set its error and status; do not overwrite it.
        if !self.stream_failed && self.error_text.is_none() {
            self.status = "Response received".into();
        }
        self.stream_failed = false;
        self.request_model = None;
    }

    pub fn playground_yaml(&self) -> Result<String> {
        let mut playground = self.playground.clone();
        playground.base_url = self.active_base_url();
        Ok(serde_yaml::to_string(&playground)?)
    }

    pub fn export_playground(&self) -> Result<String> {
        let yaml = self.playground_yaml()?;
        let name = if self.export_name.is_empty() {
            "playground"
        } else {
            &self.export_name
        };
        let path = format!("{}.yaml", name);
        fs::write(&path, &yaml)?;
        Ok(path)
    }

    pub fn load_playground(&mut self, path: &PathBuf) -> Result<()> {
        let content = fs::read_to_string(path)?;
        self.playground = serde_yaml::from_str(&content)?;
        for (i, cfg) in self.configs.iter().enumerate() {
            if cfg.name == self.playground.api {
                self.current_config = i;
                break;
            }
        }
        let api = self.playground.api.clone();
        let saved_url = self.playground.base_url.clone();
        match self.configs.iter().find(|c| c.name == api) {
            Some(cfg) => {
                // Older playgrounds saved the full URL rather than just its base.
                let url = if cfg.endpoint.is_empty() {
                    saved_url
                } else {
                    saved_url
                        .strip_suffix(&cfg.endpoint)
                        .map(|base| base.trim_end_matches('/').to_string())
                        .unwrap_or(saved_url)
                };
                self.playground.base_url = url.clone();
                if !url.is_empty() && url != cfg.base_url {
                    self.url_overrides.insert(api, url);
                } else {
                    self.url_overrides.remove(&api);
                }
            }
            None => {
                self.url_overrides.remove(&api);
            }
        }
        self.overlay_scroll = 0;
        self.system_textarea = TextArea::from(self.playground.system_prompt.lines());
        Ok(())
    }

    pub fn update_file_list(&mut self) {
        self.file_list = fs::read_dir(&self.current_dir)
            .map(|rd| {
                let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
                entries.sort();
                entries
            })
            .unwrap_or_default();
        self.file_list_state.select(Some(0));
    }

    pub fn begin_manage_credentials(&mut self) {
        self.credential_name_textarea = TextArea::default();
        self.credential_value_textarea = TextArea::default();
        self.credentials_state = ListState::default();
        if !self.credentials.is_empty() {
            self.credentials_state.select(Some(0));
        }
        self.overlay = Some(Overlay::Credentials);
    }

    pub fn begin_add_credential(&mut self, var_name: &str) {
        self.credential_name_textarea = TextArea::from(vec![var_name.to_string()]);
        self.credential_value_textarea = TextArea::default();
        // A pre-filled name starts on the value field.
        self.credential_field_focus = if var_name.is_empty() { 0 } else { 1 };
        self.overlay = Some(Overlay::AddCredential);
    }

    pub fn save_credential(&mut self) -> bool {
        let name = self
            .credential_name_textarea
            .lines()
            .join("")
            .trim()
            .to_string();
        let value = self
            .credential_value_textarea
            .lines()
            .join("")
            .trim()
            .to_string();

        if name.is_empty() {
            self.status = "Credential name cannot be empty".into();
            return false;
        }
        if value.is_empty() {
            self.status = "Credential value cannot be empty".into();
            return false;
        }

        self.credentials.set(&name, &value);
        match self.credentials.save() {
            Ok(path) => {
                self.status = format!("Saved {} to {}", name, path.display());
                true
            }
            Err(e) => {
                self.status = format!("Failed to save credentials: {}", e);
                false
            }
        }
    }

    pub fn remove_selected_credential(&mut self) -> bool {
        let keys = self.credential_keys();
        if let Some(idx) = self.credentials_state.selected() {
            if idx < keys.len() {
                let name = keys[idx].clone();
                if self.credentials.remove(&name) {
                    match self.credentials.save() {
                        Ok(_) => {
                            self.status = format!("Removed {}", name);
                            if keys.len() <= 1 {
                                self.credentials_state.select(None);
                            } else if idx >= keys.len() - 1 {
                                self.credentials_state.select(Some(idx - 1));
                            }
                            return true;
                        }
                        Err(e) => {
                            self.status = format!("Failed to save: {}", e);
                        }
                    }
                }
            }
        }
        false
    }

    /// Credential names in sorted order.
    pub fn credential_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .credentials
            .keys()
            .iter()
            .map(|s| s.to_string())
            .collect();
        keys.sort();
        keys
    }

    /// Credential variables required by the current provider.
    pub fn required_credentials(&self) -> Vec<String> {
        let cfg = self.current_config();
        let mut vars = Vec::new();
        for v in cfg.headers.values() {
            for name in crate::credentials::extract_var_refs(v) {
                if !vars.contains(&name.to_string()) {
                    vars.push(name.to_string());
                }
            }
        }
        vars
    }

    /// Whether a credential is configured in the store or environment.
    pub fn is_credential_set(&self, name: &str) -> bool {
        crate::credentials::resolve_var(&self.credentials, name).is_some()
    }

    /// Keep the selected message visible. A selection at the end re-arms
    /// follow-latest. Uses the layout recorded by the previous draw.
    pub fn scroll_selected_into_view(&mut self) {
        let Some(idx) = self.selected_message else {
            return;
        };
        let area = self.layout.transcript;
        if area.height == 0 {
            return;
        }
        let content_width = area.width.saturating_sub(4);
        let mut y = 0u16;
        for (i, msg) in self.playground.messages.iter().enumerate() {
            let hint = self.focus == crate::state::Focus::Transcript
                && self.selected_message == Some(i);
            let can_reorder = i > 0 || i + 1 < self.playground.messages.len();
            let h = crate::ui::transcript::message_box_height_pub(msg, content_width, hint, can_reorder);
            if i == idx {
                let view_top = if self.message_scroll == u16::MAX {
                    self.layout.transcript_max_scroll
                } else {
                    self.message_scroll
                };
                if y < view_top {
                    self.message_scroll = y;
                } else if y + h > view_top + area.height {
                    let next = (y + h).saturating_sub(area.height);
                    self.message_scroll = if next >= self.layout.transcript_max_scroll {
                        u16::MAX
                    } else {
                        next
                    };
                }
                return;
            }
            y = y.saturating_add(h).saturating_add(1);
        }
    }

    /// Remember the transcript before `Clear chat` so it can be restored once.
    pub fn save_clear_checkpoint(&mut self) {
        if !self.playground.messages.is_empty() {
            self.clear_chat_checkpoint = Some(self.playground.messages.clone());
        }
    }

    /// Restore the transcript saved by the last `Clear chat`.
    pub fn restore_cleared_chat(&mut self) -> bool {
        let Some(msgs) = self.clear_chat_checkpoint.take() else {
            return false;
        };
        self.playground.messages = msgs;
        self.error_text = None;
        self.message_scroll = u16::MAX;
        self.selected_message = None;
        self.status = "Chat restored".into();
        true
    }

    /// Undo the most recent message deletion by reinserting it at its old
    /// index. Clears the saved deletion.
    pub fn undo_last_delete(&mut self) -> bool {
        let Some((idx, msg)) = self.last_deleted_message.take() else {
            return false;
        };
        let at = idx.min(self.playground.messages.len());
        self.playground.messages.insert(at, msg);
        self.selected_message = Some(at);
        self.message_scroll = u16::MAX;
        self.status = "Message restored".into();
        true
    }

    pub fn move_message_up(&mut self, idx: usize) -> bool {
        if idx > 0 && idx < self.playground.messages.len() {
            self.playground.messages.swap(idx, idx - 1);
            true
        } else {
            false
        }
    }

    pub fn move_message_down(&mut self, idx: usize) -> bool {
        if idx + 1 < self.playground.messages.len() {
            self.playground.messages.swap(idx, idx + 1);
            true
        } else {
            false
        }
    }

    pub fn delete_message(&mut self, idx: usize) -> bool {
        if idx < self.playground.messages.len() {
            let msg = self.playground.messages.remove(idx);
            self.last_deleted_message = Some((idx, msg));
            true
        } else {
            false
        }
    }
}#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ParamDef, DEFAULT_CONFIGS};
    use serde_json::json;

    #[test]
    fn undo_restores_deleted_message_at_its_index() {
        let mut cfg: crate::config::ApiConfig = serde_yaml::from_str(DEFAULT_CONFIGS[0].1).unwrap();
        cfg.path = PathBuf::new();
        let mut app = App::new(vec![cfg]);
        for text in ["one", "two", "three"] {
            app.playground.messages.push(Message {
                role: "user".into(),
                content: text.into(),
                model: None,
                attachments: Vec::new(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                tool_name: None,
                duration_ms: None,
                tokens: None,
                timestamp: None,
                finish_reason: None,
            });
        }
        assert!(app.delete_message(1));
        assert_eq!(app.playground.messages.len(), 2);
        assert!(app.undo_last_delete());
        assert_eq!(app.playground.messages[1].content, "two");
        assert!(!app.undo_last_delete());
    }

    #[test]
    fn clear_chat_checkpoint_restores_transcript() {
        let mut cfg: crate::config::ApiConfig = serde_yaml::from_str(DEFAULT_CONFIGS[0].1).unwrap();
        cfg.path = PathBuf::new();
        let mut app = App::new(vec![cfg]);
        app.playground.messages.push(Message {
            role: "user".into(),
            content: "keep me".into(),
            model: None,
            attachments: Vec::new(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_name: None,
            duration_ms: None,
            tokens: None,
            timestamp: None,
            finish_reason: None,
        });
        app.save_clear_checkpoint();
        app.playground.messages.clear();
        assert!(app.restore_cleared_chat());
        assert_eq!(app.playground.messages.len(), 1);
        assert_eq!(app.playground.messages[0].content, "keep me");
        assert!(!app.restore_cleared_chat());
    }

    #[test]
    fn manual_model_accepts_custom_ids_and_rejects_empty_input() {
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
        let mut app = App::new(vec![cfg]);

        app.begin_edit_model();
        assert!(app.overlay == Some(Overlay::Model));
        assert_eq!(app.model_textarea.cursor(), (0, "gpt-4o".len()));
        app.model_textarea = TextArea::from(vec!["  custom/model-v2  ".to_string()]);
        assert!(app.commit_model());
        assert_eq!(app.current_model(), "custom/model-v2");
        let (_, _, body) = app.build_request().unwrap();
        assert_eq!(body["model"], "custom/model-v2");

        app.model_textarea = TextArea::from(vec!["   ".to_string()]);
        assert!(!app.commit_model());
        assert_eq!(app.current_model(), "custom/model-v2");
        assert_eq!(app.status, "Model ID cannot be empty");
    }
}
