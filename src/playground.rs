//! Playground state: messages, tools, and session data.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

/// `tools_enabled` is on unless a save says otherwise, so playgrounds
/// exported before the switch existed keep sending their tools.
fn default_tools_enabled() -> bool {
    true
}


#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Playground {
    pub name: String,
    pub api: String,
    /// Base URL override for `api`; empty means the config file default.
    /// Filled in on export and applied as the override on load, so saved
    /// sessions keep talking to the same API server.
    #[serde(default)]
    pub base_url: String,
    pub system_prompt: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDef>,
    /// The sidebar's "Function calling" switch: whether `tools` go into
    /// requests at all.
    #[serde(default = "default_tools_enabled")]
    pub tools_enabled: bool,
    pub parameters: HashMap<String, Value>,
    pub structured_output: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    pub content: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default)]
    pub tool_call_id: Option<String>,
    /// For a tool-result message, the name of the tool being answered (needed
    /// by providers that key results by function name, e.g. Google).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    /// How long the request behind this turn took and how many tokens the
    /// response reported. `None` on user turns and on older saves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    /// Unix timestamp when the message was created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<u64>,
    /// The provider's reported finish reason (e.g. `stop`, `length`,
    /// `end_turn`). Surfaced so a truncated/aborted turn is visible. `None`
    /// on user turns and on older saves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attachment {
    pub filename: String,
    pub mime_type: String,
    pub data: String, // base64
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}
