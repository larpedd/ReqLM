//! Incremental (SSE) streaming for the built-in providers.
//!
//! The parsing is split into pure, unit-testable pieces (`SseDecoder`,
//! `StreamParser`) and a thin async task (`spawn_stream`) that owns the HTTP
//! call. The task reports progress over a channel as `StreamEvent`s; dropping
//! its sender signals the UI that the stream is finished.

use crate::playground::ToolCall;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;
use tokio::sync::mpsc;

/// A piece of a streamed response, applied to the transcript as it arrives.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    /// Append to the assistant message's content.
    Delta(String),
    /// Total token count reported for the turn.
    Usage(u64),
    /// The provider's finish reason (`stop`, `length`, …).
    FinishReason(String),
    /// Tool calls, emitted once the stream completes.
    ToolCalls(Vec<ToolCall>),
    /// A terminal error (transport, non-2xx, or parse failure).
    Failed(String),
}

/// Incremental SSE frame decoder: buffers text and yields each complete
/// event's `data:` payload (events are separated by a blank line).
#[derive(Default)]
pub struct SseDecoder {
    buf: String,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &str) -> Vec<String> {
        self.buf.push_str(&chunk.replace("\r\n", "\n"));
        let mut out = Vec::new();
        while let Some(pos) = self.buf.find("\n\n") {
            let block: String = self.buf.drain(..pos).collect();
            self.buf.drain(..2);
            let data = block
                .lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .map(|l| l.strip_prefix(' ').unwrap_or(l))
                .collect::<Vec<_>>()
                .join("\n");
            if !data.is_empty() {
                out.push(data);
            }
        }
        out
    }
}

#[derive(Clone, Copy)]
enum Kind {
    OpenAI,
    Anthropic,
    Google,
}

#[derive(Default)]
struct ToolAcc {
    id: String,
    name: String,
    args: String,
}

/// Accumulates a provider's streaming chunks into events. Text deltas are
/// emitted as they arrive; tool calls (which stream as partial JSON) are
/// buffered and emitted by `finish`.
pub struct StreamParser {
    kind: Kind,
    tools: BTreeMap<u64, ToolAcc>,
    google_tools: Vec<ToolCall>,
}

impl StreamParser {
    pub fn new(name: &str) -> Self {
        let kind = match name {
            "openai" => Kind::OpenAI,
            "anthropic" => Kind::Anthropic,
            _ => Kind::Google,
        };
        Self {
            kind,
            tools: BTreeMap::new(),
            google_tools: Vec::new(),
        }
    }

    pub fn feed(&mut self, payload: &str) -> Vec<StreamEvent> {
        if payload.trim() == "[DONE]" {
            return Vec::new();
        }
        let Ok(v) = serde_json::from_str::<Value>(payload) else {
            return Vec::new();
        };
        match self.kind {
            Kind::OpenAI => self.openai(&v),
            Kind::Anthropic => self.anthropic(&v),
            Kind::Google => self.google(&v),
        }
    }

    /// Flush any buffered tool calls at end of stream.
    pub fn finish(&mut self) -> Vec<StreamEvent> {
        let calls = self.take_tool_calls();
        if calls.is_empty() {
            Vec::new()
        } else {
            vec![StreamEvent::ToolCalls(calls)]
        }
    }

    fn take_tool_calls(&mut self) -> Vec<ToolCall> {
        match self.kind {
            Kind::Google => std::mem::take(&mut self.google_tools),
            _ => std::mem::take(&mut self.tools)
                .into_values()
                .map(|acc| ToolCall {
                    id: acc.id,
                    name: acc.name,
                    arguments: parse_args(&acc.args),
                })
                .collect(),
        }
    }

    fn openai(&mut self, v: &Value) -> Vec<StreamEvent> {
        let mut ev = Vec::new();
        if let Some(choice) = v.get("choices").and_then(|c| c.get(0)) {
            if let Some(delta) = choice.get("delta") {
                if let Some(text) = delta.get("content").and_then(Value::as_str) {
                    if !text.is_empty() {
                        ev.push(StreamEvent::Delta(text.to_string()));
                    }
                }
                if let Some(tcs) = delta.get("tool_calls").and_then(Value::as_array) {
                    for tc in tcs {
                        let idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0);
                        let acc = self.tools.entry(idx).or_default();
                        if let Some(id) = tc.get("id").and_then(Value::as_str) {
                            acc.id = id.to_string();
                        }
                        if let Some(f) = tc.get("function") {
                            if let Some(n) = f.get("name").and_then(Value::as_str) {
                                acc.name = n.to_string();
                            }
                            if let Some(a) = f.get("arguments").and_then(Value::as_str) {
                                acc.args.push_str(a);
                            }
                        }
                    }
                }
            }
            if let Some(fr) = choice.get("finish_reason").and_then(Value::as_str) {
                ev.push(StreamEvent::FinishReason(fr.to_string()));
            }
        }
        if let Some(u) = v
            .get("usage")
            .and_then(|u| u.get("total_tokens"))
            .and_then(Value::as_u64)
        {
            ev.push(StreamEvent::Usage(u));
        }
        ev
    }

    fn anthropic(&mut self, v: &Value) -> Vec<StreamEvent> {
        let mut ev = Vec::new();
        match v.get("type").and_then(Value::as_str).unwrap_or("") {
            "content_block_start" => {
                let idx = v.get("index").and_then(Value::as_u64).unwrap_or(0);
                if let Some(cb) = v.get("content_block") {
                    if cb.get("type").and_then(Value::as_str) == Some("tool_use") {
                        let acc = self.tools.entry(idx).or_default();
                        acc.id = cb
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        acc.name = cb
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                    }
                }
            }
            "content_block_delta" => {
                let idx = v.get("index").and_then(Value::as_u64).unwrap_or(0);
                if let Some(delta) = v.get("delta") {
                    match delta.get("type").and_then(Value::as_str) {
                        Some("text_delta") => {
                            if let Some(t) = delta.get("text").and_then(Value::as_str) {
                                if !t.is_empty() {
                                    ev.push(StreamEvent::Delta(t.to_string()));
                                }
                            }
                        }
                        Some("input_json_delta") => {
                            if let Some(p) = delta.get("partial_json").and_then(Value::as_str) {
                                self.tools.entry(idx).or_default().args.push_str(p);
                            }
                        }
                        _ => {}
                    }
                }
            }
            "message_delta" => {
                if let Some(sr) = v
                    .get("delta")
                    .and_then(|d| d.get("stop_reason"))
                    .and_then(Value::as_str)
                {
                    ev.push(StreamEvent::FinishReason(sr.to_string()));
                }
                if let Some(u) = v
                    .get("usage")
                    .and_then(|u| u.get("output_tokens"))
                    .and_then(Value::as_u64)
                {
                    ev.push(StreamEvent::Usage(u));
                }
            }
            _ => {}
        }
        ev
    }

    fn google(&mut self, v: &Value) -> Vec<StreamEvent> {
        let mut ev = Vec::new();
        if let Some(cand) = v.get("candidates").and_then(|c| c.get(0)) {
            if let Some(parts) = cand
                .get("content")
                .and_then(|c| c.get("parts"))
                .and_then(Value::as_array)
            {
                for part in parts {
                    if let Some(t) = part.get("text").and_then(Value::as_str) {
                        if !t.is_empty() {
                            ev.push(StreamEvent::Delta(t.to_string()));
                        }
                    }
                    if let Some(fc) = part.get("functionCall") {
                        self.google_tools.push(ToolCall {
                            id: String::new(),
                            name: fc
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            arguments: fc.get("args").cloned().unwrap_or(json!({})),
                        });
                    }
                }
            }
            if let Some(fr) = cand.get("finishReason").and_then(Value::as_str) {
                ev.push(StreamEvent::FinishReason(fr.to_string()));
            }
        }
        if let Some(u) = v
            .get("usageMetadata")
            .and_then(|u| u.get("totalTokenCount"))
            .and_then(Value::as_u64)
        {
            ev.push(StreamEvent::Usage(u));
        }
        ev
    }
}

fn parse_args(s: &str) -> Value {
    if s.trim().is_empty() {
        return json!({});
    }
    serde_json::from_str(s).unwrap_or_else(|_| json!({"_raw": s}))
}

/// POST `body` to `url` and stream the SSE response, reporting events on the
/// returned receiver. The initial request gets the same timeout/retry policy
/// as the non-streaming path; once bytes flow, no further retries happen.
pub fn spawn_stream(
    client: reqwest::Client,
    provider: String,
    url: String,
    headers: HashMap<String, String>,
    body: Value,
) -> (
    tokio::task::JoinHandle<()>,
    mpsc::UnboundedReceiver<StreamEvent>,
) {
    let (tx, rx) = mpsc::unbounded_channel();
    let handle = tokio::spawn(async move {
        const MAX_ATTEMPTS: u32 = 3;
        const TIMEOUT: Duration = Duration::from_secs(120);
        let mut attempt = 0u32;
        let resp = loop {
            attempt += 1;
            let mut req = client.post(&url);
            for (k, v) in &headers {
                req = req.header(k, v);
            }
            match tokio::time::timeout(TIMEOUT, req.json(&body).send()).await {
                Err(_) => {
                    let _ = tx.send(StreamEvent::Failed(format!(
                        "Request timed out after {}s",
                        TIMEOUT.as_secs()
                    )));
                    return;
                }
                Ok(Err(e)) => {
                    if attempt < MAX_ATTEMPTS {
                        tokio::time::sleep(Duration::from_millis(500 * attempt as u64)).await;
                        continue;
                    }
                    let _ = tx.send(StreamEvent::Failed(format!("Request error: {}", e)));
                    return;
                }
                Ok(Ok(r)) => {
                    let status = r.status();
                    if status.is_success() {
                        break r;
                    }
                    let transient = status.as_u16() == 429 || status.is_server_error();
                    if transient && attempt < MAX_ATTEMPTS {
                        tokio::time::sleep(Duration::from_millis(500 * attempt as u64)).await;
                        continue;
                    }
                    let txt = r.text().await.unwrap_or_default();
                    let _ = tx.send(StreamEvent::Failed(format!("HTTP {}\n\n{}", status, txt)));
                    return;
                }
            }
        };

        let mut decoder = SseDecoder::new();
        let mut parser = StreamParser::new(&provider);
        let mut stream = resp.bytes_stream();
        use futures_util::StreamExt;
        while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(bytes) => {
                    let text = String::from_utf8_lossy(&bytes);
                    for payload in decoder.push(&text) {
                        for ev in parser.feed(&payload) {
                            if tx.send(ev).is_err() {
                                return;
                            }
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(StreamEvent::Failed(format!("Stream error: {}", e)));
                    return;
                }
            }
        }
        for ev in parser.finish() {
            let _ = tx.send(ev);
        }
        // Dropping `tx` here disconnects the channel, which finalizes the turn.
    });
    (handle, rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deltas(events: &[StreamEvent]) -> String {
        events
            .iter()
            .filter_map(|e| match e {
                StreamEvent::Delta(s) => Some(s.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn sse_decoder_frames_events_across_chunks() {
        let mut d = SseDecoder::new();
        assert!(d.push("data: {\"a\":1}\n").is_empty());
        let got = d.push("\ndata: hello\n\n");
        assert_eq!(got, vec!["{\"a\":1}".to_string(), "hello".to_string()]);
        // multi-line data joins with newline
        let got = d.push("data: one\ndata: two\n\n");
        assert_eq!(got, vec!["one\ntwo".to_string()]);
    }

    #[test]
    fn sse_decoder_handles_crlf() {
        let mut d = SseDecoder::new();
        let got = d.push("data: hi\r\n\r\n");
        assert_eq!(got, vec!["hi".to_string()]);
    }

    #[test]
    fn openai_streams_text_and_tool_calls() {
        let mut p = StreamParser::new("openai");
        let mut all = Vec::new();
        for payload in [
            r#"{"choices":[{"delta":{"content":"Hello"}}]}"#,
            r#"{"choices":[{"delta":{"content":" world"}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"get","arguments":"{\"x\":"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"1}"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}],"usage":{"total_tokens":9}}"#,
            "[DONE]",
        ] {
            all.extend(p.feed(payload));
        }
        assert_eq!(deltas(&all), "Hello world");
        assert!(all.contains(&StreamEvent::FinishReason("tool_calls".into())));
        assert!(all.contains(&StreamEvent::Usage(9)));
        let done = p.finish();
        match &done[0] {
            StreamEvent::ToolCalls(tcs) => {
                assert_eq!(tcs.len(), 1);
                assert_eq!(tcs[0].id, "c1");
                assert_eq!(tcs[0].name, "get");
                assert_eq!(tcs[0].arguments, json!({"x": 1}));
            }
            other => panic!("expected tool calls, got {:?}", other),
        }
    }

    #[test]
    fn anthropic_streams_text_and_tool_calls() {
        let mut p = StreamParser::new("anthropic");
        let mut all = Vec::new();
        for payload in [
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}}"#,
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"u1","name":"get"}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"a\":"}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"2}"}}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":12}}"#,
        ] {
            all.extend(p.feed(payload));
        }
        assert_eq!(deltas(&all), "Hi");
        assert!(all.contains(&StreamEvent::FinishReason("tool_use".into())));
        assert!(all.contains(&StreamEvent::Usage(12)));
        let done = p.finish();
        match &done[0] {
            StreamEvent::ToolCalls(tcs) => {
                assert_eq!(tcs[0].id, "u1");
                assert_eq!(tcs[0].arguments, json!({"a": 2}));
            }
            other => panic!("expected tool calls, got {:?}", other),
        }
    }

    #[test]
    fn google_streams_text_and_tool_calls() {
        let mut p = StreamParser::new("google");
        let mut all = Vec::new();
        for payload in [
            r#"{"candidates":[{"content":{"parts":[{"text":"Yo"}]}}]}"#,
            r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"get","args":{"x":1}}}]}}]}"#,
            r#"{"candidates":[{"content":{"parts":[{"text":"!"}]},"finishReason":"STOP"}],"usageMetadata":{"totalTokenCount":5}}"#,
        ] {
            all.extend(p.feed(payload));
        }
        assert_eq!(deltas(&all), "Yo!");
        assert!(all.contains(&StreamEvent::FinishReason("STOP".into())));
        assert!(all.contains(&StreamEvent::Usage(5)));
        let done = p.finish();
        match &done[0] {
            StreamEvent::ToolCalls(tcs) => {
                assert_eq!(tcs[0].name, "get");
                assert_eq!(tcs[0].arguments, json!({"x": 1}));
            }
            other => panic!("expected tool calls, got {:?}", other),
        }
    }
}
