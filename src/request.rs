//! HTTP request building and response parsing for LLM APIs.

use crate::config::ApiConfig;
use crate::credentials::{extract_var_refs, resolve_var, Credentials};
use crate::playground::{Attachment, Message, Playground, ToolCall};
use anyhow::Result;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

/// A built request: the resolved URL, headers, and JSON body.
pub type BuiltRequest = (String, HashMap<String, String>, Value);

/// The providers whose request/response shapes are expressed in code.
/// Everything else is driven by its YAML (`body:`, `tools_format:`,
/// `attachments:`, `response:`), so a custom API is not second-class.
fn is_builtin(name: &str) -> bool {
    matches!(name, "openai" | "anthropic" | "google")
}

/// If `s` is exactly one `${name}` placeholder, return `name`.
fn single_placeholder(s: &str) -> Option<&str> {
    let t = s.strip_prefix("${")?.strip_suffix('}')?;
    if t.is_empty() || t.contains(['{', '}', '$']) {
        None
    } else {
        Some(t)
    }
}

/// Substitute `${name}` placeholders throughout `tpl`. A string that is
/// exactly `${name}` is replaced by the mapped value verbatim (preserving its
/// JSON type); embedded occurrences are substituted as text. Object keys whose
/// template value is an exact placeholder resolving to null are dropped, so an
/// unused feature isn't emitted as `"key": null`.
fn fill(tpl: &Value, vars: &HashMap<String, Value>) -> Value {
    match tpl {
        Value::String(s) => {
            if let Some(name) = single_placeholder(s) {
                if let Some(v) = vars.get(name) {
                    return v.clone();
                }
            }
            let mut out = s.clone();
            for (k, v) in vars {
                let needle = format!("${{{}}}", k);
                if out.contains(&needle) {
                    let rep = v.as_str().map(str::to_string).unwrap_or_else(|| match v {
                        Value::Null => String::new(),
                        other => other.to_string(),
                    });
                    out = out.replace(&needle, &rep);
                }
            }
            Value::String(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| fill(x, vars)).collect()),
        Value::Object(o) => {
            let mut m = Map::new();
            for (k, v) in o {
                let filled = fill(v, vars);
                if filled.is_null() && single_placeholder(v.as_str().unwrap_or("")).is_some() {
                    continue;
                }
                m.insert(k.clone(), filled);
            }
            Value::Object(m)
        }
        other => other.clone(),
    }
}

/// Parse a tool result into a JSON value for Google's `functionResponse.response`.
/// An object result is used as-is; anything else is wrapped as `{ "result": ... }`.
fn tool_result_payload(content: &str) -> Value {
    match serde_json::from_str::<Value>(content) {
        Ok(v @ Value::Object(_)) => v,
        _ => json!({"result": content}),
    }
}

/// Map an audio MIME type to OpenAI's `input_audio.format` (`wav` / `mp3`).
fn audio_format(mime: &str) -> String {
    let sub = mime.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    match sub.as_str() {
        "mpeg" | "mp3" => "mp3".to_string(),
        "mp4" | "m4a" => "mp4".to_string(),
        _ => "wav".to_string(),
    }
}

/// Map one element of a custom provider's tool-call array to a `ToolCall`,
/// accepting the conventional field names (`function.name`, `input`, `args`…).
fn element_to_tool_call(v: &Value) -> Option<ToolCall> {
    let name = v
        .get("function")
        .and_then(|f| f.get("name"))
        .or_else(|| v.get("name"))
        .and_then(Value::as_str)?
        .to_string();
    let raw = v
        .get("function")
        .and_then(|f| f.get("arguments"))
        .or_else(|| v.get("arguments"))
        .or_else(|| v.get("input"))
        .or_else(|| v.get("args"));
    let arguments = match raw {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::String(s.clone())),
        Some(x) => x.clone(),
        None => Value::Object(Map::new()),
    };
    let id = v
        .get("id")
        .or_else(|| v.get("tool_call_id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Some(ToolCall {
        id,
        name,
        arguments,
    })
}

/// Result of a request running on a background task, so the UI keeps
/// rendering (and accepting input) while the model is responding.
pub enum RequestOutcome {
    /// An HTTP response arrived (may still be a non-2xx status).
    Response {
        status: reqwest::StatusCode,
        json: Value,
    },
    /// Transport failure or a body that wasn't JSON.
    Failed { message: String },
}

/// Walks a `a.b[0].c` style path into a JSON value.
pub fn json_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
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

pub struct RequestBuilder<'a> {
    pub cfg: &'a ApiConfig,
    pub playground: &'a Playground,
    pub base_url: String,
    pub credentials: &'a Credentials,
}

impl<'a> RequestBuilder<'a> {
    pub fn new(
        cfg: &'a ApiConfig,
        playground: &'a Playground,
        base_url: String,
        credentials: &'a Credentials,
    ) -> Self {
        Self {
            cfg,
            playground,
            base_url,
            credentials,
        }
    }

    /// Expands `${model}` in a URL template, mirroring the body's model field.
    pub fn resolve_url(&self, url: &str) -> String {
        let model = self
            .playground
            .parameters
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("gpt-4o");
        url.replace("${model}", model)
    }

    pub fn build(&self) -> Result<BuiltRequest> {
        let url = self.resolve_url(&self.cfg.request_url(&self.base_url));
        let headers = self.build_headers();
        let body = if is_builtin(&self.cfg.name) {
            self.build_builtin_body()?
        } else {
            self.build_templated_body()?
        };
        Ok((url, headers, body))
    }

    /// Build a streaming request for the built-in providers: `stream: true`
    /// for OpenAI/Anthropic, and Google's `:streamGenerateContent?alt=sse`
    /// endpoint. Returns `None` for custom providers (one-shot path).
    pub fn build_stream(&self) -> Result<Option<BuiltRequest>> {
        let (url, headers, mut body) = self.build()?;
        match self.cfg.name.as_str() {
            "openai" => {
                body["stream"] = json!(true);
                // Ask for a final usage chunk so token stats work while streaming.
                body["stream_options"] = json!({"include_usage": true});
                Ok(Some((url, headers, body)))
            }
            "anthropic" => {
                body["stream"] = json!(true);
                Ok(Some((url, headers, body)))
            }
            "google" => {
                let url = url.replace(":generateContent", ":streamGenerateContent");
                let url = if url.contains('?') {
                    format!("{}&alt=sse", url)
                } else {
                    format!("{}?alt=sse", url)
                };
                Ok(Some((url, headers, body)))
            }
            _ => Ok(None),
        }
    }

    fn build_headers(&self) -> HashMap<String, String> {
        let mut headers = HashMap::new();
        for (k, v) in &self.cfg.headers {
            let mut val = v.clone();
            // Replace ${VAR} references with values from credentials store or env
            for var_name in extract_var_refs(v) {
                if let Some(var_val) = resolve_var(self.credentials, var_name) {
                    val = val.replace(&format!("${{{}}}", var_name), &var_val);
                }
            }
            headers.insert(k.clone(), val);
        }
        headers
    }

    fn model(&self) -> String {
        self.playground
            .parameters
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("gpt-4o")
            .to_string()
    }

    /// Request body for the three built-in providers, whose shapes live in
    /// code. Custom providers go through `build_templated_body` instead.
    fn build_builtin_body(&self) -> Result<Value> {
        let model = self.model();
        let messages = self.build_messages()?;
        let mut body = json!({});

        // Basic fields
        body["model"] = json!(model);
        body["messages"] = messages.clone();

        // Parameters
        for (k, v) in &self.playground.parameters {
            if k != "model" {
                let key = self
                    .cfg
                    .parameters
                    .get(k)
                    .and_then(|p| p.maps_to.clone())
                    .unwrap_or_else(|| k.clone());
                body[key] = v.clone();
            }
        }

        // System prompt handling
        if !self.playground.system_prompt.is_empty() {
            match self.cfg.name.as_str() {
                "openai" => {
                    if let Some(arr) = body["messages"].as_array_mut() {
                        arr.insert(
                            0,
                            json!({
                                "role": "system",
                                "content": self.playground.system_prompt
                            }),
                        );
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
            let tools = self.build_tools()?;
            body["tools"] = tools;
        }

        // Structured output
        if let Some(schema) = &self.playground.structured_output {
            match self.cfg.name.as_str() {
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
        if self.cfg.name == "google" {
            let contents = self.build_google_contents()?;
            let mut generation = json!({
                "temperature": self.playground.parameters.get("temperature").unwrap_or(&json!(1.0)),
                "maxOutputTokens": self.playground.parameters.get("max_tokens").unwrap_or(&json!(8192)),
            });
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
            if !tools.is_empty() {
                body["tools"] = json!(tools);
            }
        }

        Ok(body)
    }

    /// Request body for a custom provider, built from its `body:` template.
    /// Placeholders (`${model}`, `${messages}`, `${system}`, `${tools}`, …)
    /// resolve to computed values; keys whose placeholder resolves to null are
    /// dropped so absent features aren't sent as `null`.
    fn build_templated_body(&self) -> Result<Value> {
        let vars = self.template_vars()?;
        let tpl = serde_json::to_value(&self.cfg.body)?;
        Ok(fill(&tpl, &vars))
    }

    /// Values every `${placeholder}` in a custom provider's templates can use.
    fn template_vars(&self) -> Result<HashMap<String, Value>> {
        let sys = &self.playground.system_prompt;
        let mut vars: HashMap<String, Value> = HashMap::new();
        // Playground parameters first, so a body template can reference any
        // `${temperature}`-style value; computed keys below take precedence.
        for (k, v) in &self.playground.parameters {
            vars.insert(k.clone(), v.clone());
        }
        vars.insert("model".into(), json!(self.model()));
        vars.insert("messages".into(), self.build_messages()?);
        vars.insert("system".into(), json!(sys.clone()));
        vars.insert(
            "system_instruction".into(),
            if sys.is_empty() {
                Value::Null
            } else {
                json!({ "parts": [{ "text": sys }] })
            },
        );
        vars.insert("tools".into(), self.build_tools_templated()?);
        vars.insert(
            "tool_choice".into(),
            if self.playground.tools_enabled {
                json!("auto")
            } else {
                Value::Null
            },
        );
        vars.insert("response_format".into(), self.fill_structured()?);
        vars.insert("generation_config".into(), self.fill_structured()?);
        vars.insert("tool_config".into(), Value::Null);
        vars.insert(
            "schema".into(),
            self.playground
                .structured_output
                .clone()
                .unwrap_or(Value::Null),
        );
        vars.insert("schema_name".into(), json!("response"));
        Ok(vars)
    }

    /// The provider's `structured_output.json_schema` template with `${schema}`
    /// filled in, or `json_mode` when no schema is set; `Null` when neither
    /// applies. Placed by the `body:` template under `${response_format}` /
    /// `${generation_config}`.
    fn fill_structured(&self) -> Result<Value> {
        let so = &self.cfg.structured_output;
        if let Some(schema) = &self.playground.structured_output {
            let mut vars = HashMap::new();
            vars.insert("schema".to_string(), schema.clone());
            vars.insert("schema_name".to_string(), json!("response"));
            if let Some(tpl) = &so.json_schema {
                return Ok(fill(tpl, &vars));
            }
        } else if let Some(tpl) = &so.json_mode {
            return Ok(fill(tpl, &HashMap::new()));
        }
        Ok(Value::Null)
    }

    /// Tools from the provider's `tools_format.tool_structure` template, as an
    /// array. `Null` when function calling is off, so the key is dropped.
    fn build_tools_templated(&self) -> Result<Value> {
        if !self.playground.tools_enabled || self.playground.tools.is_empty() {
            return Ok(Value::Null);
        }
        let tpl = serde_json::to_value(&self.cfg.tools_format.tool_structure)?;
        let mut vars = HashMap::new();
        let mut arr = Vec::new();
        for t in &self.playground.tools {
            vars.insert("name".into(), json!(t.name));
            vars.insert("description".into(), json!(t.description));
            vars.insert("parameters".into(), t.parameters.clone());
            arr.push(fill(&tpl, &vars));
        }
        Ok(Value::Array(arr))
    }

    fn build_messages(&self) -> Result<Value> {
        let mut msgs = Vec::new();
        for msg in &self.playground.messages {
            // A tool result answers a prior tool call and has a provider-
            // specific shape.
            if msg.role == "tool" && msg.tool_call_id.is_some() {
                msgs.push(self.build_tool_result_message(msg));
                continue;
            }
            // An assistant turn that issued tool calls must echo them back so
            // the next turn (the tool result) is meaningful to the model.
            if msg.role == "assistant" && !msg.tool_calls.is_empty() {
                msgs.push(self.build_assistant_toolcalls_message(msg));
                continue;
            }
            let role = self
                .cfg
                .message_format
                .roles
                .get(&msg.role)
                .and_then(|r| r.clone())
                .unwrap_or_else(|| msg.role.clone());

            let content = if msg.attachments.is_empty() {
                json!(msg.content)
            } else {
                self.build_content_with_attachments(msg)?
            };

            msgs.push(json!({
                self.cfg.message_format.role_field.clone(): role,
                self.cfg.message_format.content_field.clone(): content
            }));
        }
        Ok(json!(msgs))
    }

    /// Serialize an assistant turn that issued tool calls, echoing them in the
    /// provider's request shape so the follow-up tool result is valid.
    fn build_assistant_toolcalls_message(&self, msg: &Message) -> Value {
        match self.cfg.name.as_str() {
            "openai" => {
                let tool_calls: Vec<Value> = msg
                    .tool_calls
                    .iter()
                    .map(|tc| {
                        json!({
                            "id": tc.id,
                            "type": "function",
                            "function": {"name": tc.name, "arguments": tc.arguments.to_string()},
                        })
                    })
                    .collect();
                json!({
                    "role": "assistant",
                    "content": if msg.content.is_empty() { Value::Null } else { json!(msg.content) },
                    "tool_calls": tool_calls,
                })
            }
            "anthropic" => {
                let mut content = Vec::new();
                if !msg.content.is_empty() {
                    content.push(json!({"type": "text", "text": msg.content}));
                }
                for tc in &msg.tool_calls {
                    content.push(json!({
                        "type": "tool_use",
                        "id": tc.id,
                        "name": tc.name,
                        "input": tc.arguments,
                    }));
                }
                json!({"role": "assistant", "content": content})
            }
            _ => {
                let tool_calls: Vec<Value> = msg
                    .tool_calls
                    .iter()
                    .map(|tc| json!({"id": tc.id, "name": tc.name, "arguments": tc.arguments}))
                    .collect();
                json!({"role": "assistant", "content": msg.content, "tool_calls": tool_calls})
            }
        }
    }

    /// Serialize a tool-result message (a `tool` turn answering a call).
    fn build_tool_result_message(&self, msg: &Message) -> Value {
        let id = msg.tool_call_id.clone().unwrap_or_default();
        let name = msg.tool_name.clone().unwrap_or_default();
        match self.cfg.name.as_str() {
            "openai" => json!({
                "role": "tool",
                "tool_call_id": id,
                "content": msg.content,
            }),
            "anthropic" => json!({
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": id,
                    "content": msg.content,
                }],
            }),
            _ => json!({
                self.cfg.message_format.role_field.clone(): "tool",
                self.cfg.message_format.content_field.clone(): msg.content,
                "tool_call_id": id,
                "tool_name": name,
            }),
        }
    }

    fn build_content_with_attachments(&self, msg: &Message) -> Result<Value> {
        if !is_builtin(&self.cfg.name) {
            return self.build_content_templated(msg);
        }
        let mut parts = Vec::new();

        if !msg.content.is_empty() {
            match self.cfg.name.as_str() {
                "openai" => parts.push(json!({"type": "text", "text": msg.content})),
                "google" => parts.push(json!({"text": msg.content})),
                "anthropic" => parts.push(json!({"type": "text", "text": msg.content})),
                _ => parts.push(json!({"text": msg.content})),
            }
        }

        for att in &msg.attachments {
            let part = match self.cfg.name.as_str() {
                "openai" if att.mime_type.starts_with("image/") => json!({
                    "type": "image_url",
                    "image_url": {
                        "url": format!("data:{};base64,{}", att.mime_type, att.data)
                    }
                }),
                "openai" if att.mime_type.starts_with("audio/") => json!({
                    "type": "input_audio",
                    "input_audio": {
                        "data": att.data,
                        "format": audio_format(&att.mime_type),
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

    /// Content parts for a custom provider, from its
    /// `attachments.content_structure` templates (`text_item`, `image_item`, …).
    /// The result is the array that replaces the message's content field.
    fn build_content_templated(&self, msg: &Message) -> Result<Value> {
        let mut items = Vec::new();
        if !msg.content.is_empty() {
            items.push(self.fill_attachment_item("text_item", &msg.content, None));
        }
        for att in &msg.attachments {
            let kind = match att.mime_type.split('/').next().unwrap_or("") {
                "image" => "image_item",
                "video" => "video_item",
                "audio" => "audio_item",
                _ => "document_item",
            };
            items.push(self.fill_attachment_item(kind, &msg.content, Some(att)));
        }
        Ok(Value::Array(items))
    }

    /// Fill one `attachments.content_structure` item template. A kind the
    /// provider declares as `null` (or omits) degrades to a plain text note.
    fn fill_attachment_item(&self, kind: &str, text: &str, att: Option<&Attachment>) -> Value {
        let tpl = self
            .cfg
            .attachments
            .content_structure
            .get(kind)
            .cloned()
            .unwrap_or(Value::Null);
        if tpl.is_null() {
            return json!({
                "text": match att {
                    Some(a) => format!("[Attachment: {}]", a.filename),
                    None => text.to_string(),
                }
            });
        }
        let mut vars = HashMap::new();
        vars.insert("text".into(), json!(text));
        vars.insert(
            "mime_type".into(),
            json!(att.map(|a| a.mime_type.as_str()).unwrap_or("")),
        );
        vars.insert(
            "base64_data".into(),
            json!(att.map(|a| a.data.as_str()).unwrap_or("")),
        );
        vars.insert(
            "filename".into(),
            json!(att.map(|a| a.filename.as_str()).unwrap_or("")),
        );
        fill(&tpl, &vars)
    }

    fn build_google_contents(&self) -> Result<Value> {
        let mut contents = Vec::new();
        for msg in &self.playground.messages {
            // Tool result -> function response keyed by function name.
            if msg.role == "tool" && msg.tool_call_id.is_some() {
                contents.push(json!({
                    "role": "function",
                    "parts": [{
                        "functionResponse": {
                            "name": msg.tool_name.clone().unwrap_or_default(),
                            "response": tool_result_payload(&msg.content),
                        }
                    }],
                }));
                continue;
            }
            // Assistant turn that issued tool calls -> model turn with calls.
            if msg.role == "assistant" && !msg.tool_calls.is_empty() {
                let mut parts = Vec::new();
                if !msg.content.is_empty() {
                    parts.push(json!({"text": msg.content}));
                }
                for tc in &msg.tool_calls {
                    parts.push(json!({"functionCall": {"name": tc.name, "args": tc.arguments}}));
                }
                contents.push(json!({"role": "model", "parts": parts}));
                continue;
            }
            let role = if msg.role == "assistant" {
                "model"
            } else {
                "user"
            };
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

    fn build_tools(&self) -> Result<Value> {
        let tools: Vec<Value> = self
            .playground
            .tools
            .iter()
            .map(|t| match self.cfg.name.as_str() {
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
            })
            .collect();

        if self.cfg.name == "google" {
            Ok(json!([{ "functionDeclarations": tools }]))
        } else {
            Ok(json!(tools))
        }
    }
}

pub struct ResponseParser<'a> {
    pub cfg: &'a ApiConfig,
}

impl<'a> ResponseParser<'a> {
    pub fn new(cfg: &'a ApiConfig) -> Self {
        Self { cfg }
    }

    pub fn parse(&self, body: &Value) -> (String, Vec<ToolCall>) {
        (self.parse_content(body), self.parse_tool_calls(body))
    }

    /// Content read from `response.content_path` for every provider. Falls
    /// back to the built-in preset, then to the raw JSON, when the path is
    /// absent or yields a non-string.
    fn parse_content(&self, body: &Value) -> String {
        if !self.cfg.response.content_path.is_empty() {
            if let Some(v) = json_path(body, &self.cfg.response.content_path) {
                if let Some(s) = v.as_str() {
                    return s.to_string();
                }
            }
        }
        match self.cfg.name.as_str() {
            "openai" => body
                .get("choices")
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("message"))
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .to_string(),
            "anthropic" => body
                .get("content")
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("text"))
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string(),
            "google" => body
                .get("candidates")
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("content"))
                .and_then(|c| c.get("parts"))
                .and_then(|p| p.get(0))
                .and_then(|p| p.get("text"))
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string(),
            _ => serde_json::to_string_pretty(body).unwrap_or_default(),
        }
    }

    /// Tool calls: the three built-in shapes by name, otherwise a generic read
    /// of `response.tool_calls_path`.
    fn parse_tool_calls(&self, body: &Value) -> Vec<ToolCall> {
        match self.cfg.name.as_str() {
            "openai" => body
                .get("choices")
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("message"))
                .and_then(|m| m.get("tool_calls"))
                .and_then(|t| t.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|tc| {
                            Some(ToolCall {
                                id: tc.get("id")?.as_str()?.to_string(),
                                name: tc.get("function")?.get("name")?.as_str()?.to_string(),
                                arguments: serde_json::from_str(
                                    tc.get("function")?.get("arguments")?.as_str()?,
                                )
                                .ok()?,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default(),
            "anthropic" => body
                .get("content")
                .and_then(|c| c.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            if item.get("type")?.as_str()? == "tool_use" {
                                Some(ToolCall {
                                    id: item.get("id")?.as_str()?.to_string(),
                                    name: item.get("name")?.as_str()?.to_string(),
                                    arguments: item.get("input")?.clone(),
                                })
                            } else {
                                None
                            }
                        })
                        .collect()
                })
                .unwrap_or_default(),
            "google" => body
                .get("candidates")
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("content"))
                .and_then(|c| c.get("parts"))
                .and_then(|p| p.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|part| {
                            let fc = part.get("functionCall")?;
                            Some(ToolCall {
                                id: "".to_string(),
                                name: fc.get("name")?.as_str()?.to_string(),
                                arguments: fc.get("args")?.clone(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default(),
            _ => self.parse_tool_calls_generic(body),
        }
    }

    /// Resolve `response.tool_calls_path` for a custom provider. Supports a
    /// trailing `[*]` wildcard and an optional `field=value` filter, then maps
    /// each element through the conventional field names.
    fn parse_tool_calls_generic(&self, body: &Value) -> Vec<ToolCall> {
        let path = self.cfg.response.tool_calls_path.trim();
        if path.is_empty() {
            return Vec::new();
        }
        let (base, filter) = match path.split_once("[*]") {
            Some((base, rest)) => {
                let filt = rest
                    .strip_prefix('.')
                    .and_then(|s| s.split_once('='))
                    .map(|(f, v)| (f.to_string(), v.to_string()));
                (base, filt)
            }
            None => (path, None),
        };
        let Some(arr) = json_path(body, base).and_then(Value::as_array) else {
            return Vec::new();
        };
        arr.iter()
            .filter(|v| match &filter {
                Some((f, val)) => v
                    .get(f)
                    .and_then(Value::as_str)
                    .map(|s| s == val)
                    .unwrap_or(false),
                None => true,
            })
            .filter_map(element_to_tool_call)
            .collect()
    }

    /// The provider's reported finish reason (`stop`, `length`, …), when the
    /// config declares `finish_reason_path` and the response carries one.
    pub fn finish_reason(&self, body: &Value) -> Option<String> {
        if self.cfg.response.finish_reason_path.is_empty() {
            return None;
        }
        json_path(body, &self.cfg.response.finish_reason_path)
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// Tokens the response reported via the provider's `usage_path`, with
    /// known fallbacks.
    pub fn usage_tokens(&self, body: &Value) -> Option<u64> {
        if let Some(n) = json_path(body, &self.cfg.response.usage_path).and_then(Value::as_u64) {
            return Some(n);
        }
        for path in ["usage.total_tokens", "usageMetadata.totalTokenCount"] {
            if let Some(n) = json_path(body, path).and_then(Value::as_u64) {
                return Some(n);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DEFAULT_CONFIGS;
    use crate::playground::ToolDef;

    const CUSTOM_YAML: &str = r#"
name: myapi
base_url: https://api.example.com
endpoint: /chat
method: POST
headers:
  Authorization: "Bearer ${MY_API_KEY}"
body:
  model: "${model}"
  messages: "${messages}"
  system: "${system}"
  tools: "${tools}"
  tool_choice: "${tool_choice}"
  temperature: "${temperature}"
message_format:
  role_field: role
  content_field: content
  roles:
    user: user
    assistant: assistant
attachments:
  method: inline_base64
  content_structure:
    text_item:
      type: text
      text: "${text}"
    image_item:
      type: image
      source:
        type: base64
        media_type: "${mime_type}"
        data: "${base64_data}"
    video_item: null
    audio_item: null
    document_item: null
tools_format:
  wrapper_field: tools
  tool_structure:
    name: "${name}"
    description: "${description}"
    parameters: "${parameters}"
  tool_choice_options: {}
structured_output:
  json_mode: null
  json_schema: null
response:
  content_path: result.output
  tool_calls_path: result.tools[*].kind=tool
  finish_reason_path: result.status
  usage_path: result.usage.total
"#;

    fn cfg_from(yaml: &str) -> ApiConfig {
        serde_yaml::from_str(yaml).expect("valid config")
    }

    fn builtin(stem: &str) -> ApiConfig {
        let (_, yaml) = DEFAULT_CONFIGS
            .iter()
            .find(|(n, _)| n.starts_with(stem))
            .expect("bundled config");
        cfg_from(yaml)
    }

    fn msg(role: &str, content: &str) -> Message {
        Message {
            role: role.into(),
            content: content.into(),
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

    fn body(v: &str) -> Value {
        serde_json::from_str(v).expect("valid json")
    }

    #[test]
    fn builtin_content_parses_from_config_path() {
        let openai = builtin("openai");
        assert_eq!(
            ResponseParser::new(&openai)
                .parse(&body(r#"{"choices":[{"message":{"content":"Hi"}}]}"#))
                .0,
            "Hi"
        );
        let anthropic = builtin("anthropic");
        assert_eq!(
            ResponseParser::new(&anthropic)
                .parse(&body(r#"{"content":[{"type":"text","text":"Hey"}]}"#))
                .0,
            "Hey"
        );
        let google = builtin("google");
        assert_eq!(
            ResponseParser::new(&google)
                .parse(&body(
                    r#"{"candidates":[{"content":{"parts":[{"text":"Yo"}]}}]}"#
                ))
                .0,
            "Yo"
        );
    }

    #[test]
    fn builtin_tool_calls_still_parse() {
        let openai = builtin("openai");
        let (_, tc) = ResponseParser::new(&openai).parse(&body(
            r#"{"choices":[{"message":{"tool_calls":[{"id":"1","function":{"name":"get","arguments":"{\"x\":1}"}}]}}]}"#,
        ));
        assert_eq!(tc.len(), 1);
        assert_eq!(tc[0].name, "get");
        assert_eq!(tc[0].arguments, json!({"x": 1}));

        let anthropic = builtin("anthropic");
        let (_, tc) = ResponseParser::new(&anthropic).parse(&body(
            r#"{"content":[{"type":"tool_use","id":"t1","name":"get","input":{"x":2}}]}"#,
        ));
        assert_eq!(tc.len(), 1);
        assert_eq!(tc[0].arguments, json!({"x": 2}));
    }

    #[test]
    fn custom_response_parses_from_config_paths() {
        let cfg = cfg_from(CUSTOM_YAML);
        let p = ResponseParser::new(&cfg);
        let b = body(
            r#"{"result":{"output":"custom answer","status":"length",
                "tools":[{"kind":"tool","name":"lookup","arguments":"{\"q\":1}","id":"a1"},
                         {"kind":"other","name":"skip","arguments":"{}","id":"a2"}],
                "usage":{"total":42}}}"#,
        );
        let (content, tc) = p.parse(&b);
        assert_eq!(content, "custom answer");
        // The `kind=tool` filter drops the second element.
        assert_eq!(tc.len(), 1);
        assert_eq!(tc[0].name, "lookup");
        assert_eq!(tc[0].id, "a1");
        assert_eq!(tc[0].arguments, json!({"q": 1}));
        assert_eq!(p.finish_reason(&b).as_deref(), Some("length"));
        assert_eq!(p.usage_tokens(&b), Some(42));
    }

    #[test]
    fn builtin_urls_combine_base_url_and_endpoint() {
        let creds = Credentials::default();
        for (provider, model, expected) in [
            (
                "openai",
                "gpt-4o",
                "https://api.openai.com/v1/chat/completions",
            ),
            (
                "anthropic",
                "claude-sonnet-4-20250514",
                "https://api.anthropic.com/v1/messages",
            ),
            (
                "google",
                "gemini-2.0-flash",
                "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.0-flash:generateContent",
            ),
        ] {
            let cfg = builtin(provider);
            let mut pg = Playground::default();
            pg.parameters.insert("model".into(), json!(model));
            let (url, _, _) = RequestBuilder::new(&cfg, &pg, cfg.base_url.clone(), &creds)
                .build()
                .unwrap();
            assert_eq!(url, expected);
        }
    }

    #[test]
    fn legacy_full_base_url_still_works_without_endpoint() {
        let legacy = CUSTOM_YAML.replace(
            "base_url: https://api.example.com\nendpoint: /chat",
            "base_url: https://api.example.com/chat",
        );
        let cfg = cfg_from(&legacy);
        assert!(cfg.endpoint.is_empty());

        let pg = Playground::default();
        let creds = Credentials::default();
        let (url, _, _) = RequestBuilder::new(&cfg, &pg, cfg.base_url.clone(), &creds)
            .build()
            .unwrap();
        assert_eq!(url, "https://api.example.com/chat");
    }

    #[test]
    fn joining_base_url_and_endpoint_normalizes_slashes() {
        let cfg = cfg_from(&CUSTOM_YAML.replace(
            "base_url: https://api.example.com",
            "base_url: https://api.example.com/",
        ));
        let pg = Playground::default();
        let creds = Credentials::default();
        let (url, _, _) = RequestBuilder::new(&cfg, &pg, cfg.base_url.clone(), &creds)
            .build()
            .unwrap();
        assert_eq!(url, "https://api.example.com/chat");
    }

    #[test]
    fn custom_body_builds_from_template() {
        let cfg = cfg_from(CUSTOM_YAML);
        let mut params = HashMap::new();
        params.insert("model".to_string(), json!("my-model"));
        params.insert("temperature".to_string(), json!(0.5));
        let pg = Playground {
            system_prompt: "be brief".into(),
            messages: vec![msg("user", "hi")],
            parameters: params,
            ..Default::default()
        };
        let creds = Credentials::default();
        let (url, _, b) = RequestBuilder::new(&cfg, &pg, cfg.base_url.clone(), &creds)
            .build()
            .unwrap();
        assert_eq!(url, "https://api.example.com/chat");
        assert_eq!(b["model"], "my-model");
        assert_eq!(b["temperature"], 0.5);
        assert_eq!(b["messages"][0]["role"], "user");
        assert_eq!(b["messages"][0]["content"], "hi");
        assert_eq!(b["system"], "be brief");
        // tools/tool_choice are off, so their exact placeholders are dropped.
        assert!(b.get("tools").is_none());
        assert!(b.get("tool_choice").is_none());
    }

    #[test]
    fn custom_tools_build_from_template() {
        let cfg = cfg_from(CUSTOM_YAML);
        let pg = Playground {
            tools_enabled: true,
            tools: vec![ToolDef {
                name: "lookup".into(),
                description: "d".into(),
                parameters: json!({"type": "object"}),
            }],
            ..Default::default()
        };
        let creds = Credentials::default();
        let (_, _, b) = RequestBuilder::new(&cfg, &pg, cfg.base_url.clone(), &creds)
            .build()
            .unwrap();
        assert_eq!(b["tools"][0]["name"], "lookup");
        assert_eq!(b["tools"][0]["description"], "d");
        assert_eq!(b["tools"][0]["parameters"], json!({"type": "object"}));
    }

    #[test]
    fn custom_attachments_use_content_structure() {
        let cfg = cfg_from(CUSTOM_YAML);
        let mut m = msg("user", "look");
        m.attachments.push(Attachment {
            filename: "a.png".into(),
            mime_type: "image/png".into(),
            data: "AAAA".into(),
        });
        let pg = Playground {
            messages: vec![m],
            ..Default::default()
        };
        let creds = Credentials::default();
        let (_, _, b) = RequestBuilder::new(&cfg, &pg, cfg.base_url.clone(), &creds)
            .build()
            .unwrap();
        let parts = b["messages"][0]["content"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0]["text"], "look");
        assert_eq!(parts[1]["type"], "image");
        assert_eq!(parts[1]["source"]["media_type"], "image/png");
        assert_eq!(parts[1]["source"]["data"], "AAAA");
    }

    #[test]
    fn fill_substitutes_and_drops_null_placeholders() {
        let mut vars = HashMap::new();
        vars.insert("name".to_string(), json!("x"));
        vars.insert("gone".to_string(), Value::Null);
        vars.insert("n".to_string(), json!(3));
        let out = fill(
            &body(
                r#"{"a":"${name}","b":"keep ${name}","drop":"${gone}","n":"${n}","literal":"hi"}"#,
            ),
            &vars,
        );
        assert_eq!(out["a"], "x");
        assert_eq!(out["b"], "keep x");
        assert!(out.get("drop").is_none());
        assert_eq!(out["n"], 3);
        assert_eq!(out["literal"], "hi");
    }

    fn roundtrip_pg(tool_name: &str, id: &str) -> Playground {
        let mut assistant = msg("assistant", "");
        assistant.tool_calls = vec![ToolCall {
            id: id.to_string(),
            name: tool_name.to_string(),
            arguments: json!({"x": 1}),
        }];
        let mut tool = msg("tool", "{\"r\":1}");
        tool.tool_call_id = Some(id.to_string());
        tool.tool_name = Some(tool_name.to_string());
        Playground {
            messages: vec![assistant, tool],
            ..Default::default()
        }
    }

    #[test]
    fn tool_roundtrip_openai() {
        let cfg = builtin("openai");
        let pg = roundtrip_pg("get_weather", "c1");
        let creds = Credentials::default();
        let (_, _, b) = RequestBuilder::new(&cfg, &pg, cfg.base_url.clone(), &creds)
            .build()
            .unwrap();
        let msgs = b["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["role"], "assistant");
        assert_eq!(msgs[0]["tool_calls"][0]["id"], "c1");
        assert!(msgs[0]["tool_calls"][0]["function"]["arguments"].is_string());
        assert_eq!(msgs[1]["role"], "tool");
        assert_eq!(msgs[1]["tool_call_id"], "c1");
        assert_eq!(msgs[1]["content"], "{\"r\":1}");
    }

    #[test]
    fn tool_roundtrip_anthropic() {
        let cfg = builtin("anthropic");
        let pg = roundtrip_pg("get", "u1");
        let creds = Credentials::default();
        let (_, _, b) = RequestBuilder::new(&cfg, &pg, cfg.base_url.clone(), &creds)
            .build()
            .unwrap();
        let msgs = b["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["content"][0]["type"], "tool_use");
        assert_eq!(msgs[0]["content"][0]["id"], "u1");
        assert_eq!(msgs[1]["role"], "user");
        assert_eq!(msgs[1]["content"][0]["type"], "tool_result");
        assert_eq!(msgs[1]["content"][0]["tool_use_id"], "u1");
    }

    #[test]
    fn tool_roundtrip_google() {
        let cfg = builtin("google");
        let pg = roundtrip_pg("get", "");
        let creds = Credentials::default();
        let (_, _, b) = RequestBuilder::new(&cfg, &pg, cfg.base_url.clone(), &creds)
            .build()
            .unwrap();
        let contents = b["contents"].as_array().unwrap();
        assert_eq!(contents[0]["role"], "model");
        assert_eq!(contents[0]["parts"][0]["functionCall"]["name"], "get");
        assert_eq!(contents[1]["role"], "function");
        assert_eq!(contents[1]["parts"][0]["functionResponse"]["name"], "get");
    }

    #[test]
    fn openai_audio_attachment_encodes_input_audio() {
        let cfg = builtin("openai");
        let mut m = msg("user", "listen");
        m.attachments.push(Attachment {
            filename: "a.mp3".into(),
            mime_type: "audio/mpeg".into(),
            data: "AAAA".into(),
        });
        let pg = Playground {
            messages: vec![m],
            ..Default::default()
        };
        let creds = Credentials::default();
        let (_, _, b) = RequestBuilder::new(&cfg, &pg, cfg.base_url.clone(), &creds)
            .build()
            .unwrap();
        let parts = b["messages"][0]["content"].as_array().unwrap();
        let audio = parts.iter().find(|p| p["type"] == "input_audio").unwrap();
        assert_eq!(audio["input_audio"]["data"], "AAAA");
        assert_eq!(audio["input_audio"]["format"], "mp3");
    }
}
