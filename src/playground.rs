//! Serializable session state for messages, tools, and parameters.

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
    /// Per-provider base URL override; empty uses the config default.
    /// Export and load preserve the API server used by the session.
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
    /// Model ID that produced an assistant message. Optional so older saves
    /// (and user turns) serialize without it; captured from the request that
    /// generated the turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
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
    /// Provider finish reason, surfaced for truncated or aborted turns.
    /// `None` on user turns and older saves.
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
