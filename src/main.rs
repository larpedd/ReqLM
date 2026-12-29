use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Alignment, Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
    Frame, Terminal,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::HashMap, fs, io, path::PathBuf, time::{Duration, Instant}};
use tui_textarea::{Input, TextArea};
use unicode_width::UnicodeWidthChar;

/// Spinner frames shown in the status bar while a request is in flight.
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

// ============ Config Types ============

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ApiConfig {
    name: String,
    /// Default endpoint as written in the YAML file. The URL actually used
    /// can be overridden from the UI; see `App::active_base_url`.
    base_url: String,
    method: String,
    headers: HashMap<String, String>,
    body: HashMap<String, Value>,
    message_format: MessageFormat,
    attachments: AttachmentConfig,
    tools_format: ToolsFormat,
    structured_output: StructuredOutputConfig,
    parameters: HashMap<String, ParamDef>,
    response: ResponsePaths,
    /// File the config was loaded from, so UI edits can be written back.
    #[serde(skip)]
    path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MessageFormat {
    role_field: String,
    content_field: String,
    roles: HashMap<String, Option<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AttachmentConfig {
    method: String,
    content_structure: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ToolsFormat {
    wrapper_field: String,
    tool_structure: Value,
    tool_choice_options: HashMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StructuredOutputConfig {
    json_mode: Option<Value>,
    json_schema: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ParamDef {
    #[serde(rename = "type")]
    param_type: String,
    default: Value,
    #[serde(default)]
    options: Vec<String>,
    min: Option<f64>,
    max: Option<f64>,
    maps_to: Option<String>,
}

impl ParamDef {
    /// `min - max` rendered to match the parameter's type, so integer
    /// parameters show `1 - 8192` rather than `1.0 - 8192.0`.
    fn range_str(&self) -> Option<String> {
        let (min, max) = (self.min?, self.max?);
        Some(if self.param_type == "integer" {
            format!("{} - {}", min as i64, max as i64)
        } else {
            format!("{:.1} - {:.1}", min, max)
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ResponsePaths {
    content_path: String,
    tool_calls_path: String,
    finish_reason_path: String,
    usage_path: String,
}

// ============ Playground Types ============

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Message {
    role: String,
    content: String,
    #[serde(default)]
    attachments: Vec<Attachment>,
    #[serde(default)]
    tool_calls: Vec<ToolCall>,
    #[serde(default)]
    tool_call_id: Option<String>,
    /// How long the request behind this turn took and how many tokens the
    /// response reported. `None` on user turns and on older saves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tokens: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Attachment {
    filename: String,
    mime_type: String,
    data: String, // base64
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ToolCall {
    id: String,
    name: String,
    arguments: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ToolDef {
    name: String,
    description: String,
    parameters: Value,
}

/// `tools_enabled` is on unless a save says otherwise, so playgrounds
/// exported before the switch existed keep sending their tools.
fn default_tools_enabled() -> bool {
    true
}

/// Absent switches are not written out, keeping saved files minimal.
fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Playground {
    name: String,
    api: String,
    /// Endpoint override for `api`; empty means the config file default.
    /// Filled in on export and applied as the override on load, so saved
    /// sessions keep talking to the endpoint they were built against.
    #[serde(default)]
    base_url: String,
    system_prompt: String,
    messages: Vec<Message>,
    tools: Vec<ToolDef>,
    /// The sidebar's "Function calling" switch: whether `tools` go into
    /// requests at all.
    #[serde(default = "default_tools_enabled")]
    tools_enabled: bool,
    /// Google-only request switches from the sidebar's Tools section.
    #[serde(default, skip_serializing_if = "is_false")]
    google_search: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    url_context: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    code_execution: bool,
    parameters: HashMap<String, Value>,
    structured_output: Option<Value>,
}

// ============ App State ============

/// Which pane owns ↑/↓/←/→ in normal mode. `Tab` cycles these.
#[derive(PartialEq, Clone, Copy)]
enum Focus {
    Sidebar,
    Transcript,
    Composer,
}

/// A modal surface drawn over the main layout. While one is open it owns
/// key input; the composer's textarea is the only editor that is not modal.
#[derive(PartialEq, Clone, Copy)]
enum Overlay {
    FileDialog,
    Export,
    Palette,
    GetCode,
    ProviderYaml,
    BaseUrl,
    System,
    AddTool,
    Schema,
}

/// Switches in the sidebar's Tools section.
#[derive(PartialEq, Clone, Copy)]
enum ToolToggle {
    Structured,
    Functions,
    GoogleSearch,
    UrlContext,
    CodeExecution,
}

/// What a sidebar row does when activated or adjusted. Rows are rebuilt
/// from app state every frame; key handling matches on the kind only.
#[derive(PartialEq, Clone)]
enum RowKind {
    /// Section header; the index selects the collapsible slot.
    Header(usize),
    Provider(usize),
    System,
    Param(String),
    Toggle(ToolToggle),
    Tool(usize),
    AddTool,
    Info,
}

struct SidebarRow {
    kind: RowKind,
    label: String,
    value: String,
    label_style: Style,
    value_style: Style,
}

/// Command palette entries.
#[derive(PartialEq, Clone, Copy)]
enum Cmd {
    Attach,
    Export,
    Load,
    SystemPrompt,
    GetCode,
    EditUrl,
    ViewYaml,
    AddTool,
    Schema,
    ClearChat,
    Quit,
}

const COMMANDS: &[(Cmd, &str, &str)] = &[
    (Cmd::Attach, "Attach file", "ctrl+a"),
    (Cmd::Export, "Export playground", "ctrl+e"),
    (Cmd::Load, "Load playground", "ctrl+l"),
    (Cmd::SystemPrompt, "Edit system instructions", "s"),
    (Cmd::GetCode, "Get code (request preview)", ""),
    (Cmd::EditUrl, "Edit base URL", ""),
    (Cmd::ViewYaml, "View provider YAML", ""),
    (Cmd::AddTool, "Add tool", "ctrl+t"),
    (Cmd::Schema, "Edit structured output schema", ""),
    (Cmd::ClearChat, "Clear chat", ""),
    (Cmd::Quit, "Quit", "q"),
];

/// Result of a request running on a background task, so the UI keeps
/// rendering (and accepting input) while the model is responding.
enum RequestOutcome {
    /// An HTTP response arrived (may still be a non-2xx status).
    Response {
        status: reqwest::StatusCode,
        json: Value,
    },
    /// Transport failure or a body that wasn't JSON.
    Failed { message: String },
}

struct App<'a> {
    configs: Vec<ApiConfig>,
    current_config: usize,
    playground: Playground,
    focus: Focus,
    /// Modal surface open above the main layout, if any.
    overlay: Option<Overlay>,
    /// Composer textarea receiving keys (normal mode handles shortcuts).
    editing: bool,
    textarea: TextArea<'a>,
    system_textarea: TextArea<'a>,
    tool_textarea: TextArea<'a>,
    schema_textarea: TextArea<'a>,
    url_textarea: TextArea<'a>,
    /// Last request error, shown as a red turn at the end of the transcript.
    error_text: Option<String>,
    status: String,
    sidebar_state: ListState,
    /// Collapsed/expanded per section: Context, Providers, Run settings, Tools.
    sections_open: [bool; 4],
    sidebar_scroll: usize,
    palette_state: ListState,
    message_scroll: u16,
    overlay_scroll: u16,
    export_name: String,
    file_list: Vec<PathBuf>,
    file_list_state: ListState,
    current_dir: PathBuf,
    /// Base URL overrides keyed by provider name. Layered on top of the
    /// YAML defaults for the session; cleared for a provider once the edit
    /// is written back to its file.
    url_overrides: HashMap<String, String>,
    /// In-flight model request, if any.
    pending: Option<tokio::task::JoinHandle<RequestOutcome>>,
    /// When the in-flight request started, for the thinking timer and the
    /// per-turn duration.
    request_started: Option<Instant>,
    /// Tokens reported by the last response (`usage_path`), if any.
    usage_tokens: Option<u64>,
    /// `cwd:branch` shown at both edges of the footer.
    footer_path: String,
    /// Monotonic frame counter, used to animate the spinner.
    tick: u64,
}

impl ApiConfig {
    /// Parameter names in a stable order. `parameters` is a `HashMap`, so its
    /// iteration order is arbitrary; the Params list, its detail panel and the
    /// ←/→ adjust handler must all index into this same sequence.
    fn param_keys(&self) -> Vec<&str> {
        let mut keys: Vec<&str> = self.parameters.keys().map(String::as_str).collect();
        keys.sort();
        keys
    }
}

impl<'a> App<'a> {
    fn new(configs: Vec<ApiConfig>) -> Self {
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
            error_text: None,
            status: "Press 'i' to type, ctrl+p for commands, 'q' to quit".into(),
            sidebar_state,
            sections_open: [true; 4],
            sidebar_scroll: 0,
            palette_state: ListState::default(),
            message_scroll: u16::MAX,
            overlay_scroll: 0,
            export_name: String::new(),
            file_list: Vec::new(),
            file_list_state: ListState::default(),
            current_dir: std::env::current_dir().unwrap_or_default(),
            url_overrides: HashMap::new(),
            pending: None,
            request_started: None,
            usage_tokens: None,
            footer_path: footer_path(),
            tick: 0,
        }
    }

    fn current_config(&self) -> &ApiConfig {
        &self.configs[self.current_config]
    }

    fn switch_api(&mut self, idx: usize) {
        if idx < self.configs.len() {
            self.current_config = idx;
            self.playground.api = self.configs[idx].name.clone();
            self.playground.parameters.clear();
            for (k, v) in &self.configs[idx].parameters {
                self.playground.parameters.insert(k.clone(), v.default.clone());
            }
        }
    }

    /// Endpoint for the current provider: the UI-edited value if one is set,
    /// otherwise the default from the config file.
    fn active_base_url(&self) -> String {
        let cfg = self.current_config();
        self.url_overrides
            .get(&cfg.name)
            .cloned()
            .unwrap_or_else(|| cfg.base_url.clone())
    }

    /// Expands `${model}` in a URL template, mirroring the body's model field.
    fn resolve_url(&self, url: &str) -> String {
        let model = self.playground.parameters.get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("gpt-4o");
        url.replace("${model}", model)
    }

    fn begin_edit_url(&mut self) {
        self.url_textarea = TextArea::from(self.active_base_url().lines());
        self.overlay = Some(Overlay::BaseUrl);
    }

    /// Validates the URL in the editor and stores it as the override for the
    /// current provider. Returns false (and leaves the editor open) when the
    /// text isn't a usable URL.
    fn commit_url(&mut self) -> bool {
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

    /// Writes the active base URL back into the provider's YAML file and
    /// reports the outcome in the status bar.
    fn save_base_url(&mut self) {
        match self.write_base_url_to_disk() {
            Ok(path) => self.status = format!("Wrote base URL to {}", path.display()),
            Err(e) => self.status = format!("Save error: {}", e),
        }
    }

    /// Replaces only the top-level `base_url:` line so the rest of the file
    /// (comments, ordering) is left exactly as the user wrote it.
    fn write_base_url_to_disk(&mut self) -> Result<PathBuf> {
        let idx = self.current_config;
        let path = self.configs[idx].path.clone();
        let url = self.active_base_url();
        // Let serde quote/escape the scalar if it ever needs to be.
        let scalar = serde_yaml::to_string(&url)?;
        let line = format!("base_url: {}", scalar.trim_end());

        let content = fs::read_to_string(&path)
            .with_context(|| format!("Reading {}", path.display()))?;
        let mut lines: Vec<String> = content.lines().map(str::to_owned).collect();
        match lines.iter().position(|l| l.starts_with("base_url:")) {
            Some(i) => lines[i] = line,
            None => {
                let at = lines.iter().position(|l| l.starts_with("name:")).map_or(0, |i| i + 1);
                lines.insert(at, line);
            }
        }
        let mut out = lines.join("\n");
        out.push('\n');
        fs::write(&path, out).with_context(|| format!("Writing {}", path.display()))?;

        // The file's default is now the active URL, so the override is redundant.
        self.configs[idx].base_url = url;
        self.url_overrides.remove(&self.configs[idx].name);
        Ok(path)
    }

    fn add_user_message(&mut self) {
        let content = self.textarea.lines().join("\n");
        if content.trim().is_empty() {
            return;
        }
        self.playground.messages.push(Message {
            role: "user".into(),
            content,
            attachments: Vec::new(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            duration_ms: None,
            tokens: None,
        });
        self.textarea = TextArea::default();
        // Follow the bottom of the transcript.
        self.message_scroll = u16::MAX;
    }

    fn attach_file(&mut self, path: &PathBuf) -> Result<()> {
        let data = fs::read(path)?;
        let base64_data = STANDARD.encode(&data);
        let mime = mime_guess::from_path(path)
            .first_or_octet_stream()
            .to_string();
        let filename = path.file_name().unwrap_or_default().to_string_lossy().to_string();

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
        // Create new user message with attachment
        self.playground.messages.push(Message {
            role: "user".into(),
            content: String::new(),
            attachments: vec![Attachment {
                filename,
                mime_type: mime,
                data: base64_data,
            }],
            tool_calls: Vec::new(),
            tool_call_id: None,
            duration_ms: None,
            tokens: None,
        });
        Ok(())
    }

    fn add_tool(&mut self) {
        let yaml = self.tool_textarea.lines().join("\n");
        if let Ok(tool) = serde_yaml::from_str::<ToolDef>(&yaml) {
            self.playground.tools.push(tool);
            self.tool_textarea = TextArea::default();
            self.status = "Tool added".into();
        } else {
            self.status = "Invalid tool YAML".into();
        }
    }

    fn set_structured_output(&mut self) {
        let yaml = self.schema_textarea.lines().join("\n");
        if yaml.trim().is_empty() {
            // An empty editor clears the schema, which is how the sidebar's
            // "Structured outputs" switch turns off.
            self.playground.structured_output = None;
            self.status = "Schema cleared".into();
        } else if let Ok(schema) = serde_yaml::from_str::<Value>(&yaml) {
            self.playground.structured_output = Some(schema);
            self.status = "Schema set".into();
        } else {
            self.status = "Invalid schema YAML".into();
        }
    }

    fn build_request(&self) -> Result<(String, HashMap<String, String>, Value)> {
        let cfg = self.current_config();
        let url = self.resolve_url(&self.active_base_url());
        let model = self.playground.parameters.get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("gpt-4o")
            .to_string();

        let mut headers = HashMap::new();
        for (k, v) in &cfg.headers {
            let mut val = v.clone();
            // Replace env vars
            for (env_key, env_val) in std::env::vars() {
                val = val.replace(&format!("${{{}}}", env_key), &env_val);
            }
            headers.insert(k.clone(), val);
        }

        let messages = self.build_messages(cfg)?;
        let mut body = json!({});

        // Basic fields
        body["model"] = json!(model);
        body["messages"] = messages.clone();

        // Parameters
        for (k, v) in &self.playground.parameters {
            if k != "model" {
                let key = cfg.parameters.get(k)
                    .and_then(|p| p.maps_to.clone())
                    .unwrap_or_else(|| k.clone());
                body[key] = v.clone();
            }
        }

        // System prompt handling
        if !self.playground.system_prompt.is_empty() {
            match cfg.name.as_str() {
                "openai" => {
                    // Prepend system message
                    if let Some(arr) = body["messages"].as_array_mut() {
                        arr.insert(0, json!({
                            "role": "system",
                            "content": self.playground.system_prompt
                        }));
                    }
                }
                "anthropic" => {
                    body["system"] = json!(self.playground.system_prompt);
                }
                "google" => {
                    body["systemInstruction"] = json!({
                        "parts": [{"text": self.playground.system_prompt}]
                    });
                }
                _ => {}
            }
        }

        // Tools
        if self.playground.tools_enabled && !self.playground.tools.is_empty() {
            let tools = self.build_tools(cfg)?;
            body["tools"] = tools;
        }

        // Structured output
        if let Some(schema) = &self.playground.structured_output {
            match cfg.name.as_str() {
                "openai" => {
                    body["response_format"] = json!({
                        "type": "json_schema",
                        "json_schema": {
                            "name": "response",
                            "strict": true,
                            "schema": schema
                        }
                    });
                }
                "google" => {
                    body["generationConfig"] = json!({
                        "responseMimeType": "application/json",
                        "responseSchema": schema
                    });
                }
                "anthropic" => {
                    // Use tool forcing for structured output
                    body["tools"] = json!([{
                        "name": "structured_output",
                        "description": "Return structured data",
                        "input_schema": schema
                    }]);
                    body["tool_choice"] = json!({"type": "tool", "name": "structured_output"});
                }
                _ => {}
            }
        }

        // Google-specific restructuring
        if cfg.name == "google" {
            let contents = self.build_google_contents()?;
            let mut generation = json!({
                "temperature": self.playground.parameters.get("temperature").unwrap_or(&json!(1.0)),
                "maxOutputTokens": self.playground.parameters.get("max_tokens").unwrap_or(&json!(8192)),
            });
            // Structured output has to survive this rebuild too; the generic
            // response_format fields above are dropped for Google.
            if let Some(schema) = &self.playground.structured_output {
                generation["responseMimeType"] = json!("application/json");
                generation["responseSchema"] = schema.clone();
            }
            body = json!({
                "contents": contents,
                "generationConfig": generation
            });
            if !self.playground.system_prompt.is_empty() {
                body["systemInstruction"] = json!({
                    "parts": [{"text": self.playground.system_prompt}]
                });
            }
            // Function declarations plus the sidebar's Google-only switches.
            let mut tools: Vec<Value> = Vec::new();
            if self.playground.tools_enabled && !self.playground.tools.is_empty() {
                tools.push(json!({
                    "functionDeclarations": self.playground.tools.iter().map(|t| json!({
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters
                    })).collect::<Vec<_>>()
                }));
            }
            if self.playground.google_search {
                tools.push(json!({"google_search": {}}));
            }
            if self.playground.url_context {
                tools.push(json!({"url_context": {}}));
            }
            if self.playground.code_execution {
                tools.push(json!({"code_execution": {}}));
            }
            if !tools.is_empty() {
                body["tools"] = json!(tools);
            }
        }

        Ok((url, headers, body))
    }

    fn build_messages(&self, cfg: &ApiConfig) -> Result<Value> {
        let mut msgs = Vec::new();
        for msg in &self.playground.messages {
            let role = cfg.message_format.roles.get(&msg.role)
                .and_then(|r| r.clone())
                .unwrap_or_else(|| msg.role.clone());

            let content = if msg.attachments.is_empty() {
                json!(msg.content)
            } else {
                self.build_content_with_attachments(cfg, msg)?
            };

            msgs.push(json!({
                cfg.message_format.role_field.clone(): role,
                cfg.message_format.content_field.clone(): content
            }));
        }
        Ok(json!(msgs))
    }

    fn build_content_with_attachments(&self, cfg: &ApiConfig, msg: &Message) -> Result<Value> {
        let mut parts = Vec::new();

        // Text part
        if !msg.content.is_empty() {
            match cfg.name.as_str() {
                "openai" => parts.push(json!({"type": "text", "text": msg.content})),
                "google" => parts.push(json!({"text": msg.content})),
                "anthropic" => parts.push(json!({"type": "text", "text": msg.content})),
                _ => parts.push(json!({"text": msg.content})),
            }
        }

        // Attachment parts
        for att in &msg.attachments {
            let part = match cfg.name.as_str() {
                "openai" if att.mime_type.starts_with("image/") => json!({
                    "type": "image_url",
                    "image_url": {
                        "url": format!("data:{};base64,{}", att.mime_type, att.data)
                    }
                }),
                "google" => json!({
                    "inlineData": {
                        "mimeType": att.mime_type,
                        "data": att.data
                    }
                }),
                "anthropic" if att.mime_type.starts_with("image/") => json!({
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": att.mime_type,
                        "data": att.data
                    }
                }),
                "anthropic" if att.mime_type == "application/pdf" => json!({
                    "type": "document",
                    "source": {
                        "type": "base64",
                        "media_type": att.mime_type,
                        "data": att.data
                    }
                }),
                _ => json!({"type": "text", "text": format!("[Attachment: {}]", att.filename)}),
            };
            parts.push(part);
        }

        Ok(json!(parts))
    }

    fn build_google_contents(&self) -> Result<Value> {
        let mut contents = Vec::new();
        for msg in &self.playground.messages {
            let role = if msg.role == "assistant" { "model" } else { "user" };
            let mut parts = Vec::new();

            if !msg.content.is_empty() {
                parts.push(json!({"text": msg.content}));
            }

            for att in &msg.attachments {
                parts.push(json!({
                    "inlineData": {
                        "mimeType": att.mime_type,
                        "data": att.data
                    }
                }));
            }

            contents.push(json!({"role": role, "parts": parts}));
        }
        Ok(json!(contents))
    }

    fn build_tools(&self, cfg: &ApiConfig) -> Result<Value> {
        let tools: Vec<Value> = self.playground.tools.iter().map(|t| {
            match cfg.name.as_str() {
                "openai" => json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters
                    }
                }),
                "anthropic" => json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.parameters
                }),
                _ => json!({
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters
                }),
            }
        }).collect();

        // Google wraps differently
        if cfg.name == "google" {
            Ok(json!([{"functionDeclarations": tools}]))
        } else {
            Ok(json!(tools))
        }
    }

    fn parse_response(&self, body: &Value) -> (String, Vec<ToolCall>) {
        let cfg = self.current_config();
        let content = match cfg.name.as_str() {
            "openai" => body
                .get("choices").and_then(|c| c.get(0))
                .and_then(|c| c.get("message"))
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .to_string(),
            "anthropic" => body
                .get("content").and_then(|c| c.get(0))
                .and_then(|c| c.get("text"))
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string(),
            "google" => body
                .get("candidates").and_then(|c| c.get(0))
                .and_then(|c| c.get("content"))
                .and_then(|c| c.get("parts")).and_then(|p| p.get(0))
                .and_then(|p| p.get("text"))
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string(),
            _ => serde_json::to_string_pretty(body).unwrap_or_default(),
        };

        let tool_calls = match cfg.name.as_str() {
            "openai" => body
                .get("choices").and_then(|c| c.get(0))
                .and_then(|c| c.get("message"))
                .and_then(|m| m.get("tool_calls"))
                .and_then(|t| t.as_array())
                .map(|arr| arr.iter().filter_map(|tc| {
                    Some(ToolCall {
                        id: tc.get("id")?.as_str()?.to_string(),
                        name: tc.get("function")?.get("name")?.as_str()?.to_string(),
                        arguments: serde_json::from_str(
                            tc.get("function")?.get("arguments")?.as_str()?
                        ).ok()?,
                    })
                }).collect())
                .unwrap_or_default(),
            "anthropic" => body
                .get("content")
                .and_then(|c| c.as_array())
                .map(|arr| arr.iter().filter_map(|item| {
                    if item.get("type")?.as_str()? == "tool_use" {
                        Some(ToolCall {
                            id: item.get("id")?.as_str()?.to_string(),
                            name: item.get("name")?.as_str()?.to_string(),
                            arguments: item.get("input")?.clone(),
                        })
                    } else {
                        None
                    }
                }).collect())
                .unwrap_or_default(),
            "google" => body
                .get("candidates").and_then(|c| c.get(0))
                .and_then(|c| c.get("content"))
                .and_then(|c| c.get("parts"))
                .and_then(|p| p.as_array())
                .map(|arr| arr.iter().filter_map(|part| {
                    let fc = part.get("functionCall")?;
                    Some(ToolCall {
                        id: "".to_string(),
                        name: fc.get("name")?.as_str()?.to_string(),
                        arguments: fc.get("args")?.clone(),
                    })
                }).collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        };

        (content, tool_calls)
    }

    /// Tokens the response reported via the provider's `usage_path`, with
    /// known fallbacks. Drives the sidebar's Context section.
    fn usage_tokens_from(&self, body: &Value) -> Option<u64> {
        let cfg = self.current_config();
        if let Some(n) = json_path(body, &cfg.response.usage_path).and_then(Value::as_u64) {
            return Some(n);
        }
        for path in ["usage.total_tokens", "usageMetadata.totalTokenCount"] {
            if let Some(n) = json_path(body, path).and_then(Value::as_u64) {
                return Some(n);
            }
        }
        None
    }

    /// Rough token count of the whole conversation (chars/4), shown live in
    /// the Context section. Real usage only arrives with a response.
    fn estimate_tokens(&self) -> u64 {
        let mut chars = self.playground.system_prompt.chars().count();
        for m in &self.playground.messages {
            chars += m.content.chars().count();
            for tc in &m.tool_calls {
                chars += tc.name.chars().count() + tc.arguments.to_string().len();
            }
        }
        (chars / 4) as u64
    }

    /// Serialised playground with the active endpoint recorded, so a saved
    /// session can be replayed against the URL it was built with.
    fn playground_yaml(&self) -> Result<String> {
        let mut playground = self.playground.clone();
        playground.base_url = self.active_base_url();
        Ok(serde_yaml::to_string(&playground)?)
    }

    fn export_playground(&self) -> Result<String> {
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

    fn load_playground(&mut self, path: &PathBuf) -> Result<()> {
        let content = fs::read_to_string(path)?;
        self.playground = serde_yaml::from_str(&content)?;
        // Find matching config
        for (i, cfg) in self.configs.iter().enumerate() {
            if cfg.name == self.playground.api {
                self.current_config = i;
                break;
            }
        }
        // A saved playground carries the endpoint it talked to; keep using it
        // unless it is just the provider's default.
        let api = self.playground.api.clone();
        let url = self.playground.base_url.clone();
        match self.configs.iter().find(|c| c.name == api) {
            Some(cfg) if !url.is_empty() && url != cfg.base_url => {
                self.url_overrides.insert(api, url);
            }
            _ => {
                self.url_overrides.remove(&api);
            }
        }
        self.overlay_scroll = 0;
        self.system_textarea = TextArea::from(self.playground.system_prompt.lines());
        Ok(())
    }

    fn update_file_list(&mut self) {
        self.file_list = fs::read_dir(&self.current_dir)
            .map(|rd| {
                let mut entries: Vec<_> = rd
                    .filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .collect();
                entries.sort();
                entries
            })
            .unwrap_or_default();
        self.file_list_state.select(Some(0));
    }
}

// ============ UI ============

/// Palette sampled from the OpenCode terminal UI (the design reference):
/// near-black background, hairline borders, blue role labels, orange model
/// names, green code, gray metadata.
mod theme {
    use ratatui::style::Color;

    pub const BG: Color = Color::Rgb(16, 16, 16);
    pub const PANEL: Color = Color::Rgb(26, 26, 26);
    pub const BORDER: Color = Color::Rgb(46, 46, 46);
    pub const TEXT: Color = Color::Rgb(212, 212, 212);
    pub const STRONG: Color = Color::Rgb(236, 236, 236);
    pub const MUTED: Color = Color::Rgb(138, 138, 138);
    pub const FAINT: Color = Color::Rgb(94, 94, 94);
    pub const BLUE: Color = Color::Rgb(111, 151, 222);
    pub const ORANGE: Color = Color::Rgb(209, 154, 102);
    pub const GREEN: Color = Color::Rgb(152, 195, 121);
    pub const RED: Color = Color::Rgb(224, 108, 117);
    pub const SELECT: Color = Color::Rgb(35, 35, 35);
}

/// Sidebar width in columns. Hidden entirely on terminals below 100 wide.
const SIDEBAR_WIDTH: u16 = 38;
/// Label+value width inside the sidebar (width minus border and margins).
const SIDEBAR_INNER: usize = (SIDEBAR_WIDTH - 3) as usize;
/// The Context section's "% used" is an estimate against this window size.
const CONTEXT_WINDOW: u64 = 128_000;

/// Walks a `a.b[0].c` style path into a JSON value. Used for the provider
/// YAML's `usage_path`.
fn json_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for seg in path.split('.') {
        if seg.is_empty() {
            continue;
        }
        let (key, rest) = match seg.find('[') {
            Some(pos) => (&seg[..pos], &seg[pos..]),
            None => (seg, ""),
        };
        if !key.is_empty() {
            cur = cur.get(key)?;
        }
        let mut rest = rest;
        while rest.starts_with('[') {
            let end = rest.find(']')?;
            let idx: usize = rest[1..end].parse().ok()?;
            cur = cur.get(idx)?;
            rest = &rest[end + 1..];
        }
    }
    Some(cur)
}

/// `~/ai-studio:main` style label for the footer: home-relative working
/// directory plus the git branch, read from `.git/HEAD`.
fn footer_path() -> String {
    let cwd = std::env::current_dir().unwrap_or_default();
    let display = dirs::home_dir()
        .and_then(|home| {
            cwd.strip_prefix(&home)
                .ok()
                .map(|p| format!("~/{}", p.display()))
        })
        .unwrap_or_else(|| cwd.display().to_string());
    let branch = fs::read_to_string(cwd.join(".git/HEAD"))
        .ok()
        .and_then(|head| {
            head.trim()
                .strip_prefix("ref: refs/heads/")
                .map(str::to_string)
        })
        .unwrap_or_else(|| "main".into());
    format!("{}:{}", display, branch)
}

fn fmt_duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{}ms", ms)
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        format!("{}m {}s", ms / 60_000, (ms % 60_000) / 1000)
    }
}

fn fmt_tokens(n: u64) -> String {
    if n >= 1000 {
        format!("{:.1}K", n as f64 / 1000.0)
    } else {
        n.to_string()
    }
}

fn compact_json(v: &Value) -> String {
    let s = serde_json::to_string(v).unwrap_or_default();
    if s.chars().count() > 60 {
        format!("{}…", s.chars().take(60).collect::<String>())
    } else {
        s
    }
}

/// `Connected` when every `${ENV}` var the provider's headers reference is
/// set; `No key` when one is missing; `No auth` when nothing is referenced.
fn provider_status(cfg: &ApiConfig) -> &'static str {
    let mut referenced = false;
    for v in cfg.headers.values() {
        for part in v.split("${").skip(1) {
            if let Some(name) = part.split('}').next() {
                referenced = true;
                if std::env::var(name).map(|v| !v.is_empty()).unwrap_or(false) {
                    return "Connected";
                }
            }
        }
    }
    if referenced {
        "No key"
    } else {
        "No auth"
    }
}

fn wrapped_line_count(text: &str, width: u16) -> usize {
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

fn draw(f: &mut Frame, app: &mut App) {
    // Paint the app background across the whole frame first.
    f.render_widget(Block::default().style(Style::default().bg(theme::BG)), f.area());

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
            Constraint::Length(1), // chat · model · provider
        ])
        .split(main_area);

    draw_transcript(f, app, rows[0]);
    draw_composer(f, app, rows[1]);
    draw_chips(f, app, rows[2]);
    draw_meta(f, app, rows[3]);
    if let Some(side) = sidebar_area {
        draw_sidebar(f, app, side);
    }
    draw_footer(f, app, outer[1]);

    if let Some(overlay) = app.overlay {
        match overlay {
            Overlay::FileDialog => draw_file_dialog(f, app),
            Overlay::Export => draw_export_dialog(f, app),
            Overlay::Palette => draw_palette(f, app),
            Overlay::GetCode => draw_getcode(f, app),
            Overlay::ProviderYaml => draw_provider_yaml(f, app),
            Overlay::BaseUrl => draw_base_url(f, app),
            Overlay::System => draw_textarea_overlay(
                f,
                &mut app.system_textarea,
                "System instructions  (Esc applies · tone and style for the model)",
                70,
                60,
            ),
            Overlay::AddTool => draw_textarea_overlay(
                f,
                &mut app.tool_textarea,
                "Add tool  (YAML: name, description, parameters) · Ctrl+T add · Esc cancel",
                70,
                70,
            ),
            Overlay::Schema => draw_textarea_overlay(
                f,
                &mut app.schema_textarea,
                "Structured output schema  (YAML) · Ctrl+S set (empty clears) · Esc cancel",
                70,
                70,
            ),
        }
    }
}

// ---- transcript ----

fn line_text(line: &Line) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

/// All turns as styled lines: a `role · model · stats` metadata line above
/// each message, tool calls and attachments as dim rows beneath it.
fn transcript_lines(app: &App) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let model = app
        .playground
        .parameters
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    for msg in &app.playground.messages {
        if !lines.is_empty() {
            lines.push(Line::from(""));
        }
        let mut meta: Vec<Span<'static>> = Vec::new();
        match msg.role.as_str() {
            "user" => meta.push(Span::styled("user", Style::default().fg(theme::MUTED))),
            _ => meta.push(Span::styled(
                "assistant",
                Style::default().fg(theme::BLUE),
            )),
        }
        if !model.is_empty() {
            meta.push(Span::styled(" · ", Style::default().fg(theme::FAINT)));
            meta.push(Span::styled(model.clone(), Style::default().fg(theme::ORANGE)));
        }
        if let Some(ms) = msg.duration_ms {
            meta.push(Span::styled(
                format!(" · {}", fmt_duration(ms)),
                Style::default().fg(theme::FAINT),
            ));
            if let Some(tokens) = msg.tokens {
                let secs = ms as f64 / 1000.0;
                if secs > 0.0 {
                    meta.push(Span::styled(
                        format!(" · {:.1} tok/s", tokens as f64 / secs),
                        Style::default().fg(theme::FAINT),
                    ));
                }
            }
        }
        lines.push(Line::from(meta));

        for l in msg.content.split('\n') {
            lines.push(Line::from(Span::styled(
                l.to_string(),
                Style::default().fg(theme::TEXT),
            )));
        }
        for att in &msg.attachments {
            lines.push(Line::from(Span::styled(
                format!("[{}]", att.filename),
                Style::default().fg(theme::FAINT),
            )));
        }
        for tc in &msg.tool_calls {
            lines.push(Line::from(Span::styled(
                format!("→ {} {}", tc.name, compact_json(&tc.arguments)),
                Style::default().fg(theme::GREEN),
            )));
        }
    }

    // Errors live outside `messages`, so they are never sent to the API.
    if let Some(err) = &app.error_text {
        if !lines.is_empty() {
            lines.push(Line::from(""));
        }
        lines.push(Line::from(Span::styled(
            "error",
            Style::default().fg(theme::RED).add_modifier(Modifier::BOLD),
        )));
        for l in err.split('\n') {
            lines.push(Line::from(Span::styled(
                l.to_string(),
                Style::default().fg(theme::RED),
            )));
        }
    }

    if app.pending.is_some() {
        if !lines.is_empty() {
            lines.push(Line::from(""));
        }
        let secs = app
            .request_started
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        lines.push(Line::from(Span::styled(
            format!(
                "{} thinking… {:.1}s",
                SPINNER[app.tick as usize % SPINNER.len()],
                secs
            ),
            Style::default().fg(theme::MUTED),
        )));
    }

    lines
}

fn draw_transcript(f: &mut Frame, app: &mut App, area: Rect) {
    let inner = area.inner(Margin {
        horizontal: 1,
        vertical: 0,
    });
    let lines = transcript_lines(app);

    // Clamp scrolling so the transcript can't be scrolled into empty space.
    let width = inner.width.max(1);
    let total: usize = lines.iter().map(|l| wrapped_line_count(&line_text(l), width)).sum();
    let max_scroll = total
        .saturating_sub(inner.height as usize)
        .min(u16::MAX as usize) as u16;
    app.message_scroll = app.message_scroll.min(max_scroll);

    let p = Paragraph::new(lines)
        .wrap(Wrap { trim: true })
        .scroll((app.message_scroll, 0));
    f.render_widget(p, inner);
}

// ---- sidebar ----

fn header_row(idx: usize, label: &str, open: bool) -> SidebarRow {
    SidebarRow {
        kind: RowKind::Header(idx),
        label: format!("{} {}", if open { "▼" } else { "▸" }, label),
        value: String::new(),
        label_style: Style::default().fg(theme::STRONG).add_modifier(Modifier::BOLD),
        value_style: Style::default(),
    }
}

fn info_row(label: &str, value: String, color: Color) -> SidebarRow {
    SidebarRow {
        kind: RowKind::Info,
        label: label.to_string(),
        value,
        label_style: Style::default().fg(theme::MUTED),
        value_style: Style::default().fg(color),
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
    if s.chars().count() > 20 {
        format!("{}…", s.chars().take(20).collect::<String>())
    } else {
        s
    }
}

/// Flat row list behind the sidebar, shared by drawing and key handling so
/// the cursor and the action always agree on what is selected.
fn sidebar_rows(app: &App) -> Vec<SidebarRow> {
    let cfg = app.current_config();
    let mut rows = Vec::new();

    // Context — informational, always expanded.
    rows.push(header_row(0, "Context", true));
    let tokens = app.estimate_tokens();
    rows.push(info_row("tokens", format!("~{}", fmt_tokens(tokens)), theme::TEXT));
    rows.push(info_row(
        "used",
        format!("{}%", tokens * 100 / CONTEXT_WINDOW),
        theme::TEXT,
    ));
    if let Some(n) = app.usage_tokens {
        rows.push(info_row("last", format!("{}", n), theme::MUTED));
    }

    // Providers — the loaded YAML configs with auth status.
    rows.push(header_row(1, "Providers", app.sections_open[1]));
    if app.sections_open[1] {
        for (i, cfg) in app.configs.iter().enumerate() {
            let status = provider_status(cfg);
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

    // Run settings — system instructions plus the provider's parameters.
    rows.push(header_row(2, "Run settings", app.sections_open[2]));
    if app.sections_open[2] {
        let (value, color) = if app.playground.system_prompt.trim().is_empty() {
            ("none".to_string(), theme::FAINT)
        } else {
            ("set".to_string(), theme::GREEN)
        };
        rows.push(SidebarRow {
            kind: RowKind::System,
            label: "System instructions".into(),
            value,
            label_style: Style::default().fg(theme::TEXT),
            value_style: Style::default().fg(color),
        });
        for key in cfg.param_keys() {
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

    // Tools — switches plus the function tools themselves.
    rows.push(header_row(3, "Tools", app.sections_open[3]));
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
                label: "  + Add tool".into(),
                value: String::new(),
                label_style: Style::default().fg(theme::MUTED),
                value_style: Style::default(),
            });
        }
        let is_google = cfg.name == "google";
        rows.push(toggle_row(
            ToolToggle::CodeExecution,
            "Code execution",
            app.playground.code_execution,
            is_google,
        ));
        rows.push(toggle_row(
            ToolToggle::GoogleSearch,
            "Grounding with Google Search",
            app.playground.google_search,
            is_google,
        ));
        rows.push(toggle_row(
            ToolToggle::UrlContext,
            "URL context",
            app.playground.url_context,
            is_google,
        ));
    }

    rows
}

fn sidebar_line(row: &SidebarRow, selected: bool) -> Line<'static> {
    let label_w = row.label.chars().count();
    let value_w = row.value.chars().count();
    let pad = SIDEBAR_INNER.saturating_sub(label_w + value_w).max(1);
    let line = Line::from(vec![
        Span::styled(row.label.clone(), row.label_style),
        Span::raw(" ".repeat(pad)),
        Span::styled(row.value.clone(), row.value_style),
    ]);
    if selected {
        line.style(Style::default().bg(theme::SELECT))
    } else {
        line
    }
}

fn draw_sidebar(f: &mut Frame, app: &mut App, area: Rect) {
    // Hairline on the left edge, content flush like the reference.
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

    let rows = sidebar_rows(app);
    if app
        .sidebar_state
        .selected()
        .map(|s| s >= rows.len())
        .unwrap_or(false)
    {
        app.sidebar_state
            .select(Some(rows.len().saturating_sub(1)));
    }

    // Keep the cursor row on screen; rows sit after the title and blank line.
    let height = inner.height as usize;
    let sel_line = app.sidebar_state.selected().unwrap_or(0) + 2;
    if sel_line < app.sidebar_scroll {
        app.sidebar_scroll = sel_line;
    } else if sel_line + 1 > app.sidebar_scroll + height {
        app.sidebar_scroll = sel_line + 1 - height;
    }

    let focused = app.focus == Focus::Sidebar;
    let title = if app.playground.name.is_empty() {
        "New playground".to_string()
    } else {
        app.playground.name.clone()
    };
    let mut lines = vec![
        Line::from(Span::styled(
            title,
            Style::default().fg(theme::STRONG).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];
    for (i, row) in rows.iter().enumerate() {
        let selected = focused && app.sidebar_state.selected() == Some(i);
        lines.push(sidebar_line(row, selected));
    }

    let p = Paragraph::new(lines).scroll((app.sidebar_scroll as u16, 0));
    f.render_widget(p, inner);
}

// ---- composer ----

fn draw_composer(f: &mut Frame, app: &mut App, area: Rect) {
    let border = if app.editing {
        theme::MUTED
    } else {
        theme::BORDER
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border))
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

fn draw_chips(f: &mut Frame, app: &App, area: Rect) {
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
    if app.playground.google_search {
        chips.push(chip("  [grounding]"));
    }
    if app.playground.url_context {
        chips.push(chip("  [url context]"));
    }
    if app.playground.code_execution {
        chips.push(chip("  [code exec]"));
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

fn draw_meta(f: &mut Frame, app: &App, area: Rect) {
    let inner = area.inner(Margin {
        horizontal: 1,
        vertical: 0,
    });
    let model = app
        .playground
        .parameters
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let model = if model.is_empty() {
        app.playground.api.clone()
    } else {
        model
    };
    let line = Line::from(vec![
        Span::styled("chat", Style::default().fg(theme::BLUE)),
        Span::styled(" · ", Style::default().fg(theme::FAINT)),
        Span::styled(model, Style::default().fg(theme::ORANGE)),
        Span::styled(" · ", Style::default().fg(theme::FAINT)),
        Span::styled(
            app.current_config().name.clone(),
            Style::default().fg(theme::MUTED),
        ),
    ]);
    f.render_widget(Paragraph::new(line), inner);
}

// ---- footer ----

fn draw_footer(f: &mut Frame, app: &App, area: Rect) {
    let tokens = app.estimate_tokens();
    let tail = if app.status.is_empty() {
        "ctrl+p commands".to_string()
    } else {
        app.status.clone()
    };
    let center = format!(
        "~{} ({}%) · {}",
        fmt_tokens(tokens),
        tokens * 100 / CONTEXT_WINDOW,
        tail
    );

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(25),
            Constraint::Percentage(50),
            Constraint::Percentage(25),
        ])
        .split(area);
    let path_style = Style::default().fg(theme::MUTED);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            app.footer_path.clone(),
            path_style,
        ))),
        cols[0],
    );
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(center, path_style)))
            .alignment(Alignment::Center),
        cols[1],
    );
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            app.footer_path.clone(),
            path_style,
        )))
        .alignment(Alignment::Right),
        cols[2],
    );
}

// ---- overlays ----

fn draw_file_dialog(f: &mut Frame, app: &mut App) {
    let area = centered_rect(60, 70, f.area());
    f.render_widget(Clear, area);

    let items: Vec<ListItem> = std::iter::once(ListItem::new("../"))
        .chain(app.file_list.iter().map(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            // ASCII markers instead of emoji: emoji are double-width and
            // render inconsistently across terminals, which shifts columns.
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
                        "Select File — {}  (⏎ select · Esc cancel)",
                        app.current_dir.display()
                    ),
                    Style::default().fg(theme::STRONG),
                )),
        )
        .highlight_style(Style::default().bg(theme::SELECT))
        .highlight_symbol("› ");
    f.render_stateful_widget(list, area, &mut app.file_list_state);
}

fn draw_export_dialog(f: &mut Frame, app: &App) {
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
                    "Export Playground  (⏎ save · Esc cancel)",
                    Style::default().fg(theme::STRONG),
                )),
        )
        .style(Style::default().fg(theme::TEXT));
    f.render_widget(p, area);
}

fn draw_palette(f: &mut Frame, app: &mut App) {
    let area = centered_rect(56, 62, f.area());
    f.render_widget(Clear, area);

    let items: Vec<ListItem> = COMMANDS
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
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme::BORDER))
                .style(Style::default().bg(theme::PANEL))
                .title(Span::styled(
                    "Commands  (↑↓ · ⏎ run · Esc close)",
                    Style::default().fg(theme::STRONG),
                )),
        )
        .highlight_style(Style::default().bg(theme::SELECT))
        .highlight_symbol("› ");
    f.render_stateful_widget(list, area, &mut app.palette_state);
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

fn draw_getcode(f: &mut Frame, app: &mut App) {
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
}

fn draw_provider_yaml(f: &mut Frame, app: &mut App) {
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
}

fn draw_base_url(f: &mut Frame, app: &mut App) {
    let area = centered_rect(72, 30, f.area());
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
            "Base URL  (⏎ apply · Ctrl+S write to disk · Esc close)",
            Style::default().fg(theme::STRONG),
        ));
    app.url_textarea.set_block(block);
    app.url_textarea
        .set_style(Style::default().fg(theme::TEXT).bg(theme::PANEL));
    f.render_widget(&app.url_textarea, chunks[0]);

    // While editing, preview the URL with ${model} expanded as it will be sent.
    let template = app.url_textarea.lines().join(" ");
    let resolved = app.resolve_url(&template);
    let hint = Line::from(vec![
        Span::styled("Resolved: ", Style::default().fg(theme::FAINT)),
        Span::styled(resolved, Style::default().fg(theme::MUTED)),
    ]);
    f.render_widget(Paragraph::new(hint).wrap(Wrap { trim: true }), chunks[1]);
}

fn draw_textarea_overlay(
    f: &mut Frame,
    textarea: &mut TextArea,
    title: &str,
    percent_x: u16,
    percent_y: u16,
) {
    let area = centered_rect(percent_x, percent_y, f.area());
    f.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::BORDER))
        .style(Style::default().bg(theme::PANEL))
        .title(Span::styled(title.to_string(), Style::default().fg(theme::STRONG)));
    textarea.set_block(block);
    textarea.set_style(Style::default().fg(theme::TEXT).bg(theme::PANEL));
    textarea.set_cursor_style(Style::default().add_modifier(Modifier::REVERSED));
    f.render_widget(&*textarea, area);
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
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
// ============ Config Loading ============

/// Directory holding the provider YAML files: `~/.local/share/ai-studio` on
/// Linux (`$XDG_DATA_HOME` is honoured), the platform equivalent elsewhere.
fn config_dir() -> Result<PathBuf> {
    let base = dirs::data_dir().context("Could not locate the user data directory")?;
    Ok(base.join(env!("CARGO_PKG_NAME")))
}

/// Provider files bundled into the binary and written to `config_dir()` when
/// nothing is there yet. The copies on disk are the user's to edit.
const DEFAULT_CONFIGS: [(&str, &str); 3] = [
    ("openai.yaml", include_str!("../configs/openai.yaml")),
    ("google.yaml", include_str!("../configs/google.yaml")),
    ("anthropic.yaml", include_str!("../configs/anthropic.yaml")),
];

fn is_yaml(path: &std::path::Path) -> bool {
    path.extension().map(|e| e == "yaml" || e == "yml").unwrap_or(false)
}

/// Loads every `*.yaml` in the user config directory. See `load_configs_from`.
fn load_configs() -> Result<(Vec<ApiConfig>, Option<PathBuf>)> {
    load_configs_from(&config_dir()?)
}

/// Loads every `*.yaml` in `dir`, sorted by file name so the `1`-`9`
/// shortcuts map to providers consistently. Returns the configs and, when
/// the directory was empty, the path the defaults were seeded to.
fn load_configs_from(dir: &std::path::Path) -> Result<(Vec<ApiConfig>, Option<PathBuf>)> {
    fs::create_dir_all(dir).with_context(|| format!("Creating {}", dir.display()))?;

    let mut seeded = None;
    if !fs::read_dir(dir)?.filter_map(|e| e.ok()).any(|e| is_yaml(&e.path())) {
        for (name, content) in DEFAULT_CONFIGS {
            fs::write(dir.join(name), content).with_context(|| format!("Writing default {}", name))?;
        }
        seeded = Some(dir.to_path_buf());
    }

    let mut paths: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| is_yaml(p))
        .collect();
    paths.sort();

    let mut configs = Vec::new();
    for path in paths {
        let content = fs::read_to_string(&path).with_context(|| format!("Reading {}", path.display()))?;
        match serde_yaml::from_str::<ApiConfig>(&content) {
            Ok(mut cfg) => {
                cfg.path = path;
                configs.push(cfg);
            }
            Err(e) => eprintln!("Failed to parse {:?}: {}", path, e),
        }
    }

    if configs.is_empty() {
        anyhow::bail!("No valid API configs in {}", dir.display());
    }

    Ok((configs, seeded))
}

// ============ Main ============

#[tokio::main]
async fn main() -> Result<()> {
    let (configs, seeded) = load_configs().context("Loading API configs")?;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(configs);
    if let Some(dir) = seeded {
        app.status = format!("Seeded default API configs to {}", dir.display());
    }
    let client = reqwest::Client::new();

    loop {
        app.tick = app.tick.wrapping_add(1);

        // Pick up a finished background request before drawing so the
        // response shows up the moment it's ready.
        if app.pending.as_ref().is_some_and(|h| h.is_finished()) {
            let handle = app.pending.take().expect("in-flight request");
            let duration_ms = app
                .request_started
                .take()
                .map(|t| t.elapsed().as_millis() as u64);
            match handle.await? {
                RequestOutcome::Response { status, json } => {
                    if status.is_success() {
                        let (content, tool_calls) = app.parse_response(&json);
                        let tokens = app.usage_tokens_from(&json);
                        app.playground.messages.push(Message {
                            role: "assistant".into(),
                            content,
                            attachments: Vec::new(),
                            tool_calls,
                            tool_call_id: None,
                            duration_ms,
                            tokens,
                        });
                        app.usage_tokens = tokens;
                        app.error_text = None;
                        // Follow the bottom of the transcript.
                        app.message_scroll = u16::MAX;
                        app.status = "Response received".into();
                    } else {
                        app.error_text = Some(format!(
                            "HTTP {}\n\n{}",
                            status,
                            serde_json::to_string_pretty(&json).unwrap_or_default()
                        ));
                        app.status = format!("Error: {}", status);
                    }
                }
                RequestOutcome::Failed { message } => {
                    app.error_text = Some(message.clone());
                    app.status = message;
                }
            }
        }

        terminal.draw(|f| draw(f, &mut app))?;

        if event::poll(Duration::from_millis(50))? {
            if let Event::Key(key) = event::read()? {
                if handle_key(&mut app, &client, key) {
                    break;
                }
            }
        }
    }

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen, DisableMouseCapture)?;
    Ok(())
}

// ============ Interaction ============

/// One key press. Returns true when the app should quit.
fn handle_key(app: &mut App, client: &reqwest::Client, key: event::KeyEvent) -> bool {
    use KeyCode::*;
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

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
                    let max = app.file_list.len(); // +1 for parent
                    app.file_list_state.select(Some((i + 1).min(max)));
                }
                Enter => {
                    let idx = app.file_list_state.selected().unwrap_or(0);
                    if idx == 0 {
                        // Parent directory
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
                Up => {
                    let i = app.palette_state.selected().unwrap_or(0);
                    app.palette_state.select(Some(i.saturating_sub(1)));
                }
                Down => {
                    let i = app.palette_state.selected().unwrap_or(0);
                    app.palette_state
                        .select(Some((i + 1).min(COMMANDS.len() - 1)));
                }
                Enter => {
                    let idx = app.palette_state.selected().unwrap_or(0);
                    app.overlay = None;
                    if let Some((cmd, _, _)) = COMMANDS.get(idx) {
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
                Up => app.overlay_scroll = app.overlay_scroll.saturating_sub(1),
                Down => app.overlay_scroll = app.overlay_scroll.saturating_add(1),
                _ => {}
            }
            return false;
        }
        Some(Overlay::BaseUrl) => {
            match key.code {
                Esc => {
                    // Esc keeps a valid edit and discards an invalid one.
                    if !app.commit_url() {
                        app.status = "Base URL edit discarded".into();
                    }
                    app.overlay = None;
                }
                Enter => {
                    if app.commit_url() {
                        app.overlay = None;
                    }
                }
                // Ctrl+S: confirm and write straight to the file.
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
        Some(Overlay::System) | Some(Overlay::AddTool) | Some(Overlay::Schema) => {
            match key.code {
                Esc => {
                    // The system prompt applies on close; the YAML editors
                    // cancel.
                    if app.overlay == Some(Overlay::System) {
                        app.playground.system_prompt = app.system_textarea.lines().join("\n");
                    }
                    app.overlay = None;
                }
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
        None => {}
    }

    // Composer editing: text goes to the textarea.
    if app.editing {
        match key.code {
            Esc => app.editing = false,
            Enter => send_message(app, client),
            Char('j') if ctrl => app.textarea.insert_newline(),
            Char('p') if ctrl => {
                app.palette_state.select(Some(0));
                app.overlay = Some(Overlay::Palette);
            }
            _ => {
                app.textarea.input(Input::from(key));
            }
        }
        return false;
    }

    // Normal mode.
    match key.code {
        Char('q') => return true,
        Char('i') => {
            app.focus = Focus::Composer;
            app.editing = true;
        }
        // Ctrl+S is "write to disk" in the URL editor; don't let it open the
        // system prompt editor here.
        Char('s') if !ctrl => return run_command(app, Cmd::SystemPrompt),
        Char('d') => {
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
                    app.playground.messages.pop();
                }
            }
        }
        Char(c) if c.is_ascii_digit() && c > '0' => {
            app.switch_api((c as u8 - b'1') as usize)
        }
        Tab => {
            app.focus = match app.focus {
                Focus::Sidebar => Focus::Transcript,
                Focus::Transcript => Focus::Composer,
                Focus::Composer => Focus::Sidebar,
            };
        }
        Enter => match app.focus {
            Focus::Sidebar => {
                let rows = sidebar_rows(app);
                if let Some(row) = app.sidebar_state.selected().and_then(|i| rows.get(i)) {
                    match row.kind.clone() {
                        RowKind::Header(i) => app.sections_open[i] = !app.sections_open[i],
                        RowKind::Provider(i) => app.switch_api(i),
                        RowKind::System => return run_command(app, Cmd::SystemPrompt),
                        RowKind::Param(k) => adjust_param(app, &k, true, false),
                        RowKind::Toggle(t) => toggle_switch(app, t),
                        RowKind::AddTool => return run_command(app, Cmd::AddTool),
                        _ => {}
                    }
                }
            }
            _ => {
                if app.textarea.lines().iter().all(|l| l.trim().is_empty()) {
                    app.focus = Focus::Composer;
                    app.editing = true;
                } else {
                    send_message(app, client);
                }
            }
        },
        Up | Down => {
            let down = key.code == Down;
            match app.focus {
                Focus::Sidebar => {
                    let rows = sidebar_rows(app);
                    let i = app.sidebar_state.selected().unwrap_or(0);
                    let next = if down {
                        (i + 1).min(rows.len().saturating_sub(1))
                    } else {
                        i.saturating_sub(1)
                    };
                    app.sidebar_state.select(Some(next));
                }
                _ => {
                    app.message_scroll = if down {
                        app.message_scroll.saturating_add(1)
                    } else {
                        app.message_scroll.saturating_sub(1)
                    };
                }
            }
        }
        Left | Right => {
            if app.focus == Focus::Sidebar {
                let rows = sidebar_rows(app);
                if let Some(row) = app.sidebar_state.selected().and_then(|i| rows.get(i)) {
                    let right = key.code == Right;
                    let big = key.modifiers.contains(KeyModifiers::SHIFT);
                    match row.kind.clone() {
                        RowKind::Param(k) => adjust_param(app, &k, right, big),
                        RowKind::Toggle(t) => toggle_switch(app, t),
                        RowKind::Header(i) => app.sections_open[i] = !app.sections_open[i],
                        _ => {}
                    }
                }
            }
        }
        _ if ctrl => {
            match key.code {
                Char('a') => return run_command(app, Cmd::Attach),
                Char('e') => return run_command(app, Cmd::Export),
                Char('l') => return run_command(app, Cmd::Load),
                Char('t') => return run_command(app, Cmd::AddTool),
                Char('p') => {
                    app.palette_state.select(Some(0));
                    app.overlay = Some(Overlay::Palette);
                }
                _ => {}
            }
        }
        _ => {}
    }
    false
}

/// Runs a command palette entry (and the shortcut keys that map to one).
fn run_command(app: &mut App, cmd: Cmd) -> bool {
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
        Cmd::ClearChat => {
            app.playground.messages.clear();
            app.error_text = None;
            app.message_scroll = u16::MAX;
            app.status = "Chat cleared".into();
        }
        Cmd::Quit => return true,
    }
    false
}

fn open_schema(app: &mut App) {
    let current = app
        .playground
        .structured_output
        .as_ref()
        .and_then(|v| serde_yaml::to_string(v).ok())
        .unwrap_or_default();
    app.schema_textarea = TextArea::from(current.lines());
    app.overlay = Some(Overlay::Schema);
}

/// `Function calling` flips tools in and out of requests; the Google-only
/// switches flip request fields; `Structured outputs` opens its editor.
fn toggle_switch(app: &mut App, kind: ToolToggle) {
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
        ToolToggle::GoogleSearch if app.current_config().name == "google" => {
            app.playground.google_search = !app.playground.google_search;
        }
        ToolToggle::UrlContext if app.current_config().name == "google" => {
            app.playground.url_context = !app.playground.url_context;
        }
        ToolToggle::CodeExecution if app.current_config().name == "google" => {
            app.playground.code_execution = !app.playground.code_execution;
        }
        _ => {}
    }
}

/// ←/→ on a parameter row: cycle options, or step numbers (Shift = big steps).
fn adjust_param(app: &mut App, key: &str, right: bool, big: bool) {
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
        // Cycle through options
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
    app.playground
        .parameters
        .insert(key.to_string(), new_val);
}

/// Adds the composer's text as a user turn and fires the request on a
/// background task, so the UI keeps rendering while the model responds.
fn send_message(app: &mut App, client: &reqwest::Client) {
    if app.pending.is_some() {
        app.status = "Still waiting for the previous response...".into();
        return;
    }
    if app.textarea.lines().iter().all(|l| l.trim().is_empty()) {
        app.status = "Nothing to send".into();
        return;
    }

    app.add_user_message();
    app.error_text = None;
    app.status = "Sending...".into();

    match app.build_request() {
        Ok((url, headers, body)) => {
            let client = client.clone();
            app.request_started = Some(Instant::now());
            app.pending = Some(tokio::spawn(async move {
                let mut req = client.post(&url);
                for (k, v) in headers {
                    req = req.header(&k, &v);
                }
                let resp = match req.json(&body).send().await {
                    Ok(resp) => resp,
                    Err(e) => {
                        return RequestOutcome::Failed {
                            message: format!("Request error: {}", e),
                        }
                    }
                };
                let status = resp.status();
                match resp.json::<Value>().await {
                    Ok(json) => RequestOutcome::Response { status, json },
                    Err(e) => RequestOutcome::Failed {
                        message: format!("Parse error: {}", e),
                    },
                }
            }));
        }
        Err(e) => {
            app.status = format!("Build error: {}", e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Temporary directory removed when dropped, so tests leave nothing behind
    /// even when one of them panics.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "ai-studio-test-{}-{}-{}",
                name,
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl std::ops::Deref for TempDir {
        type Target = std::path::Path;

        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }

    fn openai_config(path: PathBuf) -> ApiConfig {
        let mut cfg: ApiConfig = serde_yaml::from_str(DEFAULT_CONFIGS[0].1).unwrap();
        cfg.path = path;
        cfg
    }

    const OPENAI_DEFAULT: &str = "https://api.openai.com/v1/chat/completions";

    #[test]
    fn active_url_falls_back_to_config_default() {
        let app = App::new(vec![openai_config(PathBuf::new())]);
        assert_eq!(app.active_base_url(), OPENAI_DEFAULT);
        assert_eq!(app.resolve_url("https://x/${model}/v1"), "https://x/gpt-4o/v1");
    }

    #[test]
    fn commit_url_validates_and_overrides() {
        let mut app = App::new(vec![openai_config(PathBuf::new())]);

        app.url_textarea = TextArea::from("ftp://bad.example".lines());
        assert!(!app.commit_url());
        assert!(app.url_overrides.is_empty());

        app.url_textarea = TextArea::from("  https://proxy.local/v1/chat  ".lines());
        assert!(app.commit_url());
        assert_eq!(app.active_base_url(), "https://proxy.local/v1/chat");

        // Empty input means "back to the file default".
        app.url_textarea = TextArea::default();
        assert!(app.commit_url());
        assert!(app.url_overrides.is_empty());
        assert_eq!(app.active_base_url(), OPENAI_DEFAULT);
    }

    #[test]
    fn write_base_url_only_touches_that_line() {
        let dir = TempDir::new("write");
        let path = dir.join("openai.yaml");
        fs::write(&path, "# my notes\nname: openai\nbase_url: https://old.example\nmethod: POST\n").unwrap();

        let mut app = App::new(vec![openai_config(path.clone())]);
        app.url_textarea = TextArea::from("https://new.example/v1".lines());
        assert!(app.commit_url());
        assert_eq!(app.write_base_url_to_disk().unwrap(), path);

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# my notes\nname: openai\nbase_url: https://new.example/v1\nmethod: POST\n"
        );
        // The file default now matches, so the session override is dropped.
        assert!(app.url_overrides.is_empty());
        assert_eq!(app.active_base_url(), "https://new.example/v1");
    }

    #[test]
    fn write_base_url_inserts_when_missing_and_keeps_templates_valid() {
        let dir = TempDir::new("insert");
        let path = dir.join("x.yaml");
        fs::write(&path, "name: openai\nmethod: POST\n").unwrap();

        let mut app = App::new(vec![openai_config(path.clone())]);
        let templated = "https://g.example/v1beta/models/${model}:generateContent";
        app.url_textarea = TextArea::from(templated.lines());
        assert!(app.commit_url());
        app.write_base_url_to_disk().unwrap();

        let on_disk = fs::read_to_string(&path).unwrap();
        assert_eq!(on_disk, format!("name: openai\nbase_url: {templated}\nmethod: POST\n"));
        // The written file must still be valid YAML yielding the same URL.
        let parsed: serde_yaml::Value = serde_yaml::from_str(&on_disk).unwrap();
        assert_eq!(parsed["base_url"].as_str(), Some(templated));
    }

    #[test]
    fn playground_round_trip_carries_url() {
        let mut app = App::new(vec![openai_config(PathBuf::new())]);
        app.url_overrides.insert("openai".into(), "https://proxy.local/v1".into());
        let dir = TempDir::new("roundtrip");
        let path = dir.join("pg.yaml");
        fs::write(&path, app.playground_yaml().unwrap()).unwrap();

        let mut restored = App::new(vec![openai_config(PathBuf::new())]);
        restored.load_playground(&path).unwrap();
        assert_eq!(restored.active_base_url(), "https://proxy.local/v1");
    }

    #[test]
    fn loads_older_playgrounds_without_base_url() {
        // Build the file the way a pre-override version would have written it:
        // a full export, minus the line it didn't know about.
        let mut old = Playground::default();
        old.name = "old".into();
        old.api = "openai".into();
        old.system_prompt = "hi".into();
        let legacy: String = serde_yaml::to_string(&old)
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with("base_url:"))
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(!legacy.contains("base_url"));

        let dir = TempDir::new("legacy");
        let path = dir.join("legacy.yaml");
        fs::write(&path, legacy).unwrap();

        let mut app = App::new(vec![openai_config(PathBuf::new())]);
        app.load_playground(&path).unwrap();
        assert_eq!(app.playground.base_url, "");
        assert!(app.url_overrides.is_empty());
        assert_eq!(app.active_base_url(), OPENAI_DEFAULT);
    }

    #[test]
    fn load_configs_seeds_empty_dir_once() {
        let dir = TempDir::new("seed");
        let (configs, seeded) = load_configs_from(&dir).unwrap();
        assert_eq!(seeded, Some(dir.to_path_buf()));
        assert_eq!(configs.len(), DEFAULT_CONFIGS.len());
        // Sorted by file name, so 1 = anthropic, 2 = google, 3 = openai.
        assert_eq!(configs[0].name, "anthropic");
        assert!(configs.iter().all(|c| c.path.starts_with(&*dir)));

        let (_, seeded_again) = load_configs_from(&dir).unwrap();
        assert_eq!(seeded_again, None);
    }

    #[test]
    fn load_configs_skips_broken_files() {
        let dir = TempDir::new("broken");
        fs::write(dir.join("a_bad.yaml"), "name: [unterminated").unwrap();
        fs::write(dir.join("b_good.yaml"), DEFAULT_CONFIGS[0].1).unwrap();
        let (configs, seeded) = load_configs_from(&dir).unwrap();
        assert_eq!(seeded, None);
        assert_eq!(configs.len(), 1);
        assert_eq!(configs[0].name, "openai");
    }

    #[test]
    fn writing_to_a_seeded_file_keeps_it_loadable() {
        let dir = TempDir::new("seeded-write");
        let (configs, _) = load_configs_from(&dir).unwrap();
        let mut app = App::new(configs);
        app.switch_api(1); // google: sorted order puts it second, and its URL is templated
        assert_eq!(app.current_config().name, "google");

        let new_url = "https://proxy.local/v1beta/models/${model}:generateContent";
        app.url_textarea = TextArea::from(new_url.lines());
        assert!(app.commit_url());
        app.write_base_url_to_disk().unwrap();

        let (reloaded, _) = load_configs_from(&dir).unwrap();
        let google = reloaded.iter().find(|c| c.name == "google").unwrap();
        assert_eq!(google.base_url, new_url);
        let text = fs::read_to_string(&google.path).unwrap();
        assert!(text.starts_with("# Google Gemini generateContent API"));
        assert!(text.contains("# Google uses separate systemInstruction"));
    }
}
