//! The model APIs the assistant can talk to. Three wire formats cover all of
//! them: Anthropic Messages, OpenAI Responses and Chat Completions. Requests are
//! always streamed; the readers below turn each format into the same [`Reply`].

use std::time::Duration;

use futures::StreamExt;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::sync::watch;

use super::chat::{Raw, Tool, Turn};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Anthropic,
    Openai,
    /// A person's own ChatGPT plan, through Sign in with ChatGPT.
    Chatgpt,
    Openrouter,
    Gemini,
    Mistral,
    Groq,
    Deepseek,
    Xai,
    /// Any server that speaks Chat Completions (Ollama, LM Studio, vLLM, a gateway).
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wire {
    Messages,
    Responses,
    Chat,
}

impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Provider::Anthropic => "Claude",
            Provider::Openai => "OpenAI",
            Provider::Chatgpt => "ChatGPT",
            Provider::Openrouter => "OpenRouter",
            Provider::Gemini => "Google Gemini",
            Provider::Mistral => "Mistral",
            Provider::Groq => "Groq",
            Provider::Deepseek => "DeepSeek",
            Provider::Xai => "xAI",
            Provider::Custom => "Custom",
        }
    }
    fn base(self) -> &'static str {
        match self {
            Provider::Anthropic => "https://api.anthropic.com/v1",
            Provider::Openai | Provider::Chatgpt => "https://api.openai.com/v1",
            Provider::Openrouter => "https://openrouter.ai/api/v1",
            Provider::Gemini => "https://generativelanguage.googleapis.com/v1beta/openai",
            Provider::Mistral => "https://api.mistral.ai/v1",
            Provider::Groq => "https://api.groq.com/openai/v1",
            Provider::Deepseek => "https://api.deepseek.com/v1",
            Provider::Xai => "https://api.x.ai/v1",
            Provider::Custom => "",
        }
    }
    fn wire(self) -> Wire {
        match self {
            Provider::Anthropic => Wire::Messages,
            Provider::Openai | Provider::Chatgpt => Wire::Responses,
            _ => Wire::Chat,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Model {
    pub id: String,
    pub name: String,
}

/// Where a request goes.
#[derive(Clone)]
pub struct Target {
    pub provider: Provider,
    /// Only for custom servers and gateways an admin set up.
    pub url: String,
    pub secret: String,
    /// The connection's id: what a model kept to itself only goes back there.
    pub conn: String,
    pub model: String,
}

#[derive(Debug, Clone)]
pub struct Call {
    pub id: String,
    pub name: String,
    /// The arguments, or the text that wasn't JSON.
    pub input: Result<Value, String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Stop {
    #[default]
    Done,
    /// Ran out of room for its answer.
    Length,
    Refused(String),
    Cancelled,
}

#[derive(Debug, Default)]
pub struct Reply {
    pub text: String,
    pub calls: Vec<Call>,
    pub raw: Option<Value>,
    pub stop: Stop,
}

#[derive(Debug)]
pub struct Failure {
    /// 0 when there was no answer at all.
    pub status: u16,
    pub message: String,
    pub retry_after: Option<u64>,
    /// Some of the answer had arrived already.
    pub started: bool,
}

pub enum Delta<'a> {
    Text(&'a str),
    Thought(&'a str),
}

// No redirects: a key must never follow one to another host.
static HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .user_agent(concat!("Ribbon/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        // Between two pieces of an answer; models can think for minutes.
        .read_timeout(Duration::from_secs(300))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("http client")
});

pub fn http() -> &'static reqwest::Client {
    &HTTP
}

fn endpoint(t: &Target, path: &str) -> String {
    let base = if t.url.is_empty() {
        t.provider.base()
    } else {
        t.url.trim_end_matches('/')
    };
    format!("{base}{path}")
}

fn authorize(t: &Target, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    match t.provider {
        Provider::Anthropic => rb
            .header("x-api-key", &t.secret)
            .header("anthropic-version", "2023-06-01"),
        // Local servers often have no key.
        _ if t.secret.is_empty() => rb,
        _ => rb.bearer_auth(&t.secret),
    }
}

fn failure(e: reqwest::Error, started: bool) -> Failure {
    let message = if e.is_timeout() {
        "The AI service took too long to answer.".to_string()
    } else if e.is_connect() {
        "The panel couldn't connect to the AI service.".to_string()
    } else {
        "The connection to the AI service was lost.".to_string()
    };
    tracing::warn!(error = %e.without_url(), "assistant request failed");
    Failure {
        status: 0,
        message,
        retry_after: None,
        started,
    }
}

fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}...", &s[..i]),
        None => s.to_string(),
    }
}

/// The message in an error body, whatever its shape.
fn error_text(v: &Value) -> Option<String> {
    let e = if v.is_array() { v.get(0)? } else { v };
    [
        e.pointer("/error/message"),
        e.pointer("/response/error/message"),
        e.get("message"),
        e.get("detail"),
        e.get("error"),
    ]
    .into_iter()
    .flatten()
    .find_map(|x| x.as_str())
    .map(|s| clip(s, 400))
}

fn error_code(v: &Value) -> &str {
    v.pointer("/error/code")
        .or_else(|| v.pointer("/response/error/code"))
        .and_then(|c| c.as_str())
        .unwrap_or("")
}

/// What to tell the person, with what they can do about it.
fn explain(p: Provider, status: u16, body: &Value) -> String {
    let said = error_text(body).unwrap_or_default();
    let name = p.name();
    let lead = match (error_code(body), status) {
        ("subscription_sharing_usage_limit_exceeded", _) => return "You've reached a usage limit of your ChatGPT plan, or the one set for this app. See chatgpt.com/settings/usage.".into(),
        ("subscription_sharing_user_not_eligible", _) => return "This ChatGPT account or workspace can't use its plan in other apps.".into(),
        (_, 401) if p == Provider::Chatgpt => return "ChatGPT signed this account out. Connect it again.".into(),
        (_, 401) => format!("{name} refused the API key."),
        (_, 402) => format!("{name} says there is no credit left on this account."),
        (_, 403) => format!("{name} doesn't allow this."),
        (_, 404) => format!("{name} doesn't have this model, or this account can't use it."),
        (_, 413) => "This chat got too long for the model. Start a new one.".into(),
        (_, 429) => format!("{name} is limiting how much this account can use right now."),
        (_, 500..=599) => format!("{name} has a problem right now. Try again in a moment."),
        _ => format!("{name} returned an error."),
    };
    if said.is_empty() {
        lead
    } else {
        format!("{lead} It said: {said}")
    }
}

// ---------------------------------------------------------------- requests

pub struct Request<'a> {
    pub system: &'a str,
    pub tools: &'a [Spec],
    pub turns: &'a [Turn],
}

/// A tool as the model sees it.
pub struct Spec {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
}

/// What this model kept for itself (its reasoning, signed) goes back exactly as
/// it came, but only to the same model on the same account.
fn own<'a>(t: &Target, raw: &'a Option<Raw>) -> Option<&'a Value> {
    raw.as_ref()
        .filter(|r| r.conn == t.conn && r.model == t.model)
        .map(|r| &r.content)
        .filter(|c| !c.as_array().is_some_and(|a| a.is_empty()))
}

/// Ids made by one service aren't always valid at another.
fn safe_id(id: &str) -> String {
    let s: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    if s.is_empty() {
        "call".into()
    } else {
        s
    }
}

fn result_of(t: &Tool) -> &str {
    if t.output.is_empty() {
        "(no output)"
    } else {
        &t.output
    }
}

fn user_text(text: &str, note: &Option<String>) -> String {
    match note {
        Some(n) => format!("<context>{n}</context>\n\n{text}"),
        None => text.to_string(),
    }
}

/// Claude 4.6 and later decide for themselves how much to think.
fn adaptive(model: &str) -> bool {
    !(model.contains("claude-3")
        || model.contains("-4-5")
        || model.contains("-4-1")
        || model.contains("-4-0")
        || model.contains("-4-2025"))
}

fn messages_body(t: &Target, r: &Request) -> Value {
    let mut messages = vec![];
    for turn in r.turns {
        match turn {
            Turn::User { text, note, .. } => {
                messages.push(json!({ "role": "user", "content": user_text(text, note) }))
            }
            Turn::Assistant {
                text, tools, raw, ..
            } => {
                let own = own(t, raw);
                let id = |x: &Tool| {
                    if own.is_some() {
                        x.id.clone()
                    } else {
                        safe_id(&x.id)
                    }
                };
                let content = own.cloned().unwrap_or_else(|| {
                    let mut c = vec![];
                    if !text.trim().is_empty() {
                        c.push(json!({ "type": "text", "text": text.trim_end() }));
                    }
                    for x in tools {
                        c.push(json!({ "type": "tool_use", "id": id(x), "name": x.name, "input": x.input }));
                    }
                    Value::Array(c)
                });
                if content.as_array().is_some_and(|c| c.is_empty()) {
                    continue;
                }
                messages.push(json!({ "role": "assistant", "content": content }));
                if !tools.is_empty() {
                    let results: Vec<Value> = tools
                        .iter()
                        .map(|x| json!({ "type": "tool_result", "tool_use_id": id(x), "content": result_of(x), "is_error": x.failed() }))
                        .collect();
                    messages.push(json!({ "role": "user", "content": results }));
                }
            }
        }
    }
    let tools: Vec<Value> = r
        .tools
        .iter()
        .map(|s| json!({ "name": s.name, "description": s.description, "input_schema": s.schema }))
        .collect();
    let mut body = json!({
        "model": t.model,
        "max_tokens": 32000,
        "stream": true,
        "cache_control": { "type": "ephemeral" },
        "system": r.system,
        "tools": tools,
        "messages": messages,
    });
    if adaptive(&t.model) {
        body["thinking"] = json!({ "type": "adaptive", "display": "summarized" });
    }
    body
}

/// Reasoning models of OpenAI's: o1, o3, gpt-5 and later.
fn reasons(model: &str) -> bool {
    let number = |s: &str| {
        s.chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse::<u32>()
            .ok()
    };
    model.strip_prefix("gpt-").and_then(number).unwrap_or(0) >= 5
        || model.strip_prefix('o').and_then(number).is_some()
}

/// Function tools on a ChatGPT plan have to be in a namespace.
const NAMESPACE: &str = "ribbon";

fn responses_body(t: &Target, r: &Request) -> Value {
    let plan = t.provider == Provider::Chatgpt;
    let mut input = vec![];
    for turn in r.turns {
        match turn {
            Turn::User { text, note, .. } => input.push(json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": user_text(text, note) }] })),
            Turn::Assistant { text, tools, raw, .. } => {
                let own = own(t, raw).and_then(|v| v.as_array());
                let id = |x: &Tool| if own.is_some() { x.id.clone() } else { safe_id(&x.id) };
                if let Some(items) = own {
                    input.extend(items.iter().cloned());
                } else {
                    if !text.trim().is_empty() {
                        input.push(json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": text }] }));
                    }
                    for x in tools {
                        let mut c = json!({ "type": "function_call", "call_id": id(x), "name": x.name, "arguments": x.input.to_string() });
                        if plan {
                            c["namespace"] = json!(NAMESPACE);
                        }
                        input.push(c);
                    }
                }
                for x in tools {
                    input.push(json!({ "type": "function_call_output", "call_id": id(x), "output": result_of(x) }));
                }
            }
        }
    }
    let tools: Vec<Value> = r
        .tools
        .iter()
        .map(|s| json!({ "type": "function", "name": s.name, "description": s.description, "parameters": s.schema, "strict": false }))
        .collect();
    let tools = if plan {
        json!([{ "type": "namespace", "name": NAMESPACE, "description": "Game servers on this panel.", "tools": tools }])
    } else {
        Value::Array(tools)
    };
    let mut body = json!({
        "model": t.model,
        "instructions": r.system,
        "input": input,
        "tools": tools,
        "store": false,
        "stream": true,
    });
    if plan || reasons(&t.model) {
        body["include"] = json!(["reasoning.encrypted_content"]);
    }
    body
}

fn chat_body(t: &Target, r: &Request) -> Value {
    let mut messages = vec![json!({ "role": "system", "content": r.system })];
    for turn in r.turns {
        match turn {
            Turn::User { text, note, .. } => {
                messages.push(json!({ "role": "user", "content": user_text(text, note) }))
            }
            Turn::Assistant {
                text, tools, raw, ..
            } => {
                let own = own(t, raw);
                let id = |x: &Tool| {
                    if own.is_some() {
                        x.id.clone()
                    } else {
                        safe_id(&x.id)
                    }
                };
                if own.is_none() && text.trim().is_empty() && tools.is_empty() {
                    continue;
                }
                messages.push(own.cloned().unwrap_or_else(|| {
                    let mut m = json!({ "role": "assistant", "content": text });
                    if !tools.is_empty() {
                        m["tool_calls"] = tools
                            .iter()
                            .map(|x| json!({ "id": id(x), "type": "function", "function": { "name": x.name, "arguments": x.input.to_string() } }))
                            .collect();
                    }
                    m
                }));
                for x in tools {
                    messages.push(
                        json!({ "role": "tool", "tool_call_id": id(x), "content": result_of(x) }),
                    );
                }
            }
        }
    }
    let tools: Vec<Value> = r
        .tools
        .iter()
        .map(|s| json!({ "type": "function", "function": { "name": s.name, "description": s.description, "parameters": s.schema } }))
        .collect();
    json!({ "model": t.model, "messages": messages, "tools": tools, "stream": true })
}

// ---------------------------------------------------------------- reading the stream

/// Splits a server-sent event stream into its `data:` payloads.
#[derive(Default)]
struct Sse {
    buf: Vec<u8>,
    data: String,
}

impl Sse {
    fn feed(&mut self, bytes: &[u8], out: &mut Vec<String>) {
        self.buf.extend_from_slice(bytes);
        while let Some(end) = self.buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                if !self.data.is_empty() {
                    out.push(std::mem::take(&mut self.data));
                }
            } else if let Some(d) = line.strip_prefix("data:") {
                if !self.data.is_empty() {
                    self.data.push('\n');
                }
                self.data.push_str(d.strip_prefix(' ').unwrap_or(d));
            }
        }
    }
}

fn parse_input(text: &str) -> Result<Value, String> {
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    match serde_json::from_str::<Value>(text) {
        Ok(v) if v.is_object() => Ok(v),
        _ => Err(clip(text, 500)),
    }
}

/// Collects one answer in any of the three formats.
struct Reader {
    wire: Wire,
    text: String,
    /// Anthropic: content blocks. Responses: output items.
    items: Vec<Value>,
    /// Anthropic: a tool's arguments while they arrive, by block.
    partial: Vec<String>,
    /// Chat Completions: the assistant message being put together.
    message: Map<String, Value>,
    calls: Vec<Value>,
    stop: Stop,
    finished: bool,
    error: Option<Value>,
}

fn append(o: &mut Map<String, Value>, key: &str, piece: &str) {
    match o.get_mut(key) {
        Some(Value::String(s)) => s.push_str(piece),
        _ => {
            o.insert(key.into(), json!(piece));
        }
    }
}

impl Reader {
    fn new(wire: Wire) -> Self {
        Reader {
            wire,
            text: String::new(),
            items: vec![],
            partial: vec![],
            message: Map::new(),
            calls: vec![],
            stop: Stop::Done,
            finished: false,
            error: None,
        }
    }

    fn say(&mut self, s: &str, on: &mut (dyn FnMut(Delta) + Send)) {
        if !s.is_empty() {
            self.text.push_str(s);
            on(Delta::Text(s));
        }
    }

    fn event(&mut self, v: &Value, on: &mut (dyn FnMut(Delta) + Send)) {
        match self.wire {
            Wire::Messages => self.messages(v, on),
            Wire::Responses => self.responses(v, on),
            Wire::Chat => self.chat(v, on),
        }
    }

    fn messages(&mut self, v: &Value, on: &mut (dyn FnMut(Delta) + Send)) {
        let at = v["index"].as_u64().unwrap_or(0) as usize;
        match v["type"].as_str().unwrap_or("") {
            "content_block_start" => {
                // Text blocks after the first start a new paragraph.
                if v["content_block"]["type"] == "text" && !self.text.is_empty() {
                    self.say("\n\n", on);
                }
                self.items.push(v["content_block"].clone());
                self.partial.push(String::new());
            }
            "content_block_delta" => {
                let d = &v["delta"];
                let piece = |k: &str| d[k].as_str().unwrap_or("").to_string();
                let Some(block) = self.items.get_mut(at).and_then(|b| b.as_object_mut()) else {
                    return;
                };
                match d["type"].as_str().unwrap_or("") {
                    "text_delta" => {
                        let s = piece("text");
                        append(block, "text", &s);
                        self.say(&s, on);
                    }
                    "thinking_delta" => {
                        let s = piece("thinking");
                        append(block, "thinking", &s);
                        on(Delta::Thought(&s));
                    }
                    "signature_delta" => append(block, "signature", &piece("signature")),
                    "input_json_delta" => self.partial[at].push_str(&piece("partial_json")),
                    _ => {}
                }
            }
            "content_block_stop" => {
                if self.items.get(at).is_some_and(|b| b["type"] == "thinking") {
                    on(Delta::Thought("\n\n"));
                }
            }
            "message_delta" => match v["delta"]["stop_reason"].as_str() {
                Some("max_tokens") | Some("model_context_window_exceeded") => {
                    self.stop = Stop::Length
                }
                Some("refusal") => {
                    self.stop = Stop::Refused(
                        v["delta"]["stop_details"]["explanation"]
                            .as_str()
                            .map(|s| clip(s, 300))
                            .unwrap_or_default(),
                    )
                }
                _ => {}
            },
            "message_stop" => self.finished = true,
            "error" => self.error = Some(v.clone()),
            _ => {}
        }
    }

    fn responses(&mut self, v: &Value, on: &mut (dyn FnMut(Delta) + Send)) {
        match v["type"].as_str().unwrap_or("") {
            "response.output_text.delta" | "response.refusal.delta" => {
                self.say(v["delta"].as_str().unwrap_or(""), on)
            }
            "response.reasoning_summary_text.delta" => {
                on(Delta::Thought(v["delta"].as_str().unwrap_or("")))
            }
            "response.output_item.added" => {
                if v["item"]["type"] == "message" && !self.text.is_empty() {
                    self.say("\n\n", on);
                }
            }
            "response.output_item.done" => {
                let mut item = v["item"].clone();
                // Nothing is stored at OpenAI, so its ids mean nothing next time.
                if let Some(o) = item.as_object_mut() {
                    o.remove("status");
                    if o.get("type").is_some_and(|t| t != "reasoning") {
                        o.remove("id");
                    }
                }
                self.items.push(item);
            }
            "response.completed" => self.finished = true,
            "response.incomplete" => {
                self.finished = true;
                self.stop = if v["response"]["incomplete_details"]["reason"] == "content_filter" {
                    Stop::Refused(String::new())
                } else {
                    Stop::Length
                };
            }
            "response.failed" | "error" => self.error = Some(v.clone()),
            _ => {}
        }
    }

    fn chat(&mut self, v: &Value, on: &mut (dyn FnMut(Delta) + Send)) {
        if v.get("error").is_some_and(|e| !e.is_null()) {
            self.error = Some(v.clone());
            return;
        }
        let Some(choice) = v["choices"].get(0) else {
            return;
        };
        for (k, x) in choice["delta"].as_object().into_iter().flatten() {
            match (k.as_str(), x) {
                ("content", Value::String(s)) => self.say(s, on),
                ("tool_calls", Value::Array(a)) => a.iter().for_each(|c| self.tool_delta(c)),
                // Reasoning some services want back with the tool results.
                ("reasoning_content" | "reasoning", Value::String(s)) => {
                    append(&mut self.message, k, s);
                    on(Delta::Thought(s));
                }
                ("reasoning_details", Value::Array(a)) => {
                    match self.message.get_mut(k) {
                        Some(Value::Array(have)) => have.extend(a.iter().cloned()),
                        _ => {
                            self.message.insert(k.clone(), x.clone());
                        }
                    };
                }
                _ => {}
            }
        }
        match choice["finish_reason"].as_str() {
            Some("length") => self.stop = Stop::Length,
            Some("content_filter") => self.stop = Stop::Refused(String::new()),
            _ => {}
        }
        if choice["finish_reason"].is_string() {
            self.finished = true;
        }
    }

    fn tool_delta(&mut self, c: &Value) {
        let new_id = c["id"].as_str().filter(|s| !s.is_empty());
        let at = match c["index"].as_u64() {
            Some(i) => i as usize,
            // Services that leave the index out send whole calls.
            None if new_id.is_some() || self.calls.is_empty() => self.calls.len(),
            None => self.calls.len() - 1,
        }
        .min(self.calls.len());
        if at == self.calls.len() {
            if at >= 64 {
                return;
            }
            self.calls.push(json!({ "id": "", "type": "function", "function": { "name": "", "arguments": "" } }));
        }
        let call = self.calls[at].as_object_mut().expect("an object");
        for (k, x) in c.as_object().into_iter().flatten() {
            match k.as_str() {
                "index" => {}
                "function" => {
                    let f = call["function"].as_object_mut().expect("an object");
                    if let Some(n) = x["name"].as_str().filter(|n| !n.is_empty()) {
                        f.insert("name".into(), json!(n));
                    }
                    if let Some(a) = x["arguments"].as_str() {
                        append(f, "arguments", a);
                    }
                }
                "id" if new_id.is_none() => {}
                // Anything else belongs to the service (Gemini's signatures).
                _ if !x.is_null() => {
                    call.insert(k.clone(), x.clone());
                }
                _ => {}
            }
        }
    }

    fn finish(mut self) -> Reply {
        let mut calls = vec![];
        let raw = match self.wire {
            Wire::Messages => {
                for (b, args) in self.items.iter_mut().zip(&self.partial) {
                    if b["type"] == "tool_use" {
                        let input = parse_input(args);
                        b["input"] = input.clone().unwrap_or_else(|_| json!({}));
                        calls.push(Call {
                            id: b["id"].as_str().unwrap_or("").into(),
                            name: b["name"].as_str().unwrap_or("").into(),
                            input,
                        });
                    }
                }
                // The API refuses empty text blocks it sent itself.
                self.items.retain(|b| {
                    b["type"] != "text" || !b["text"].as_str().unwrap_or("").is_empty()
                });
                Value::Array(self.items)
            }
            Wire::Responses => {
                for i in self.items.iter().filter(|i| i["type"] == "function_call") {
                    calls.push(Call {
                        id: i["call_id"].as_str().unwrap_or("").into(),
                        name: i["name"].as_str().unwrap_or("").into(),
                        input: parse_input(i["arguments"].as_str().unwrap_or("")),
                    });
                }
                self.items
                    .retain(|i| i["type"] != "reasoning" || i["encrypted_content"].is_string());
                Value::Array(self.items)
            }
            Wire::Chat => {
                for (n, c) in self.calls.iter_mut().enumerate() {
                    if c["id"].as_str().unwrap_or("").is_empty() {
                        c["id"] = json!(format!("call_{}_{n}", crate::crypto::random_string(8)));
                    }
                    let input = parse_input(c["function"]["arguments"].as_str().unwrap_or(""));
                    // Some services refuse to read back arguments that aren't JSON.
                    if input.is_err() || c["function"]["arguments"] == "" {
                        c["function"]["arguments"] = json!("{}");
                    }
                    calls.push(Call {
                        id: c["id"].as_str().unwrap_or("").into(),
                        name: c["function"]["name"].as_str().unwrap_or("").into(),
                        input,
                    });
                }
                self.message.insert("role".into(), json!("assistant"));
                self.message.insert("content".into(), json!(self.text));
                if !self.calls.is_empty() {
                    self.message
                        .insert("tool_calls".into(), Value::Array(self.calls));
                }
                Value::Object(self.message)
            }
        };
        // Half an answer isn't acted on, nor sent back as it came.
        let whole = self.stop == Stop::Done;
        Reply {
            text: self.text,
            calls: if whole { calls } else { vec![] },
            raw: whole.then_some(raw),
            stop: self.stop,
        }
    }
}

/// Ask the model for the next turn. `stop` turning true ends it with what has
/// arrived so far.
pub async fn complete(
    t: &Target,
    r: &Request<'_>,
    stop: &mut watch::Receiver<bool>,
    on: &mut (dyn FnMut(Delta) + Send),
) -> Result<Reply, Failure> {
    let wire = t.provider.wire();
    let (path, body) = match wire {
        Wire::Messages => ("/messages", messages_body(t, r)),
        Wire::Responses => ("/responses", responses_body(t, r)),
        Wire::Chat => ("/chat/completions", chat_body(t, r)),
    };
    let send = authorize(t, HTTP.post(endpoint(t, path)))
        .header("accept", "text/event-stream")
        .json(&body)
        .send();
    let cancelled = || Reply {
        stop: Stop::Cancelled,
        ..Default::default()
    };
    let resp = tokio::select! {
        r = send => r.map_err(|e| failure(e, false))?,
        _ = stop.wait_for(|s| *s) => return Ok(cancelled()),
    };
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok());
        let text = resp.text().await.unwrap_or_default();
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        tracing::warn!(status, provider = t.provider.name(), model = %t.model, error = %clip(&text, 300), "the AI service refused a request");
        return Err(Failure {
            status,
            message: explain(t.provider, status, &body),
            retry_after,
            started: false,
        });
    }
    let mut reader = Reader::new(wire);
    let mut sse = Sse::default();
    let mut stream = resp.bytes_stream();
    let mut events = vec![];
    loop {
        let chunk = tokio::select! {
            c = stream.next() => c,
            _ = stop.wait_for(|s| *s) => {
                return Ok(Reply { text: reader.text, ..cancelled() });
            }
        };
        let end = chunk.is_none();
        match chunk {
            Some(c) => sse.feed(
                &c.map_err(|e| failure(e, !reader.text.is_empty()))?,
                &mut events,
            ),
            None => sse.feed(b"\n\n", &mut events),
        }
        for e in events.drain(..) {
            if e.trim() == "[DONE]" {
                reader.finished = true;
            } else if let Ok(v) = serde_json::from_str::<Value>(&e) {
                reader.event(&v, on);
            }
        }
        if let Some(e) = reader.error.take() {
            let kind = e.pointer("/error/type").and_then(|t| t.as_str());
            return Err(Failure {
                status: if kind == Some("overloaded_error") {
                    529
                } else {
                    502
                },
                message: match error_code(&e) {
                    "" => error_text(&e)
                        .map(|m| format!("{} stopped with an error: {m}", t.provider.name()))
                        .unwrap_or_else(|| explain(t.provider, 502, &Value::Null)),
                    _ => explain(t.provider, 400, &e),
                },
                retry_after: None,
                started: !reader.text.is_empty(),
            });
        }
        if reader.finished || end {
            break;
        }
    }
    if !reader.finished {
        return Err(Failure {
            status: 0,
            message: "The connection to the AI service was lost.".into(),
            retry_after: None,
            started: !reader.text.is_empty(),
        });
    }
    Ok(reader.finish())
}

// ---------------------------------------------------------------- models

/// OpenAI lists everything it has; these can't hold a conversation with tools.
fn chats(id: &str) -> bool {
    const NOT: &[&str] = &[
        "audio",
        "realtime",
        "image",
        "tts",
        "transcribe",
        "embedding",
        "search",
        "instruct",
        "moderation",
        "whisper",
        "dall-e",
        "sora",
        "babbage",
        "davinci",
        "live",
    ];
    (id.starts_with("gpt-") || id.starts_with("chatgpt") || reasons(id))
        && !NOT.iter().any(|n| id.contains(n))
}

pub fn parse_models(p: Provider, v: &Value) -> Vec<Model> {
    let list = ["data", "models"]
        .iter()
        .find_map(|k| v[*k].as_array())
        .cloned()
        .unwrap_or_default();
    let mut out: Vec<Model> = list
        .iter()
        .filter(|m| p != Provider::Chatgpt || m["visibility"] == "list")
        .filter_map(|m| {
            let id = m["slug"].as_str().or_else(|| m["id"].as_str())?;
            let id = id.strip_prefix("models/").unwrap_or(id);
            let name = m["display_name"]
                .as_str()
                .or_else(|| m["name"].as_str())
                .unwrap_or(id);
            Some(Model {
                id: clip(id, 180),
                name: clip(name, 100),
            })
        })
        .filter(|m| p != Provider::Openai || chats(&m.id))
        .collect();
    if p == Provider::Openai {
        out.sort_by(|a, b| b.id.cmp(&a.id));
    }
    out
}

/// The models this key can use. Also how a new connection is checked.
pub async fn models(t: &Target) -> Result<Vec<Model>, String> {
    let path = if t.provider == Provider::Anthropic {
        "/models?limit=100"
    } else {
        "/models"
    };
    let resp = authorize(t, HTTP.get(endpoint(t, path)))
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| failure(e, false).message)?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(explain(t.provider, status.as_u16(), &body));
    }
    let list = parse_models(t.provider, &body);
    if list.is_empty() {
        return Err("The service answered, but without any model that can be used here.".into());
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(wire: Wire, events: &[Value]) -> (Reply, String, String) {
        let (mut text, mut thought) = (String::new(), String::new());
        let mut r = Reader::new(wire);
        for e in events {
            r.event(e, &mut |d| match d {
                Delta::Text(s) => text.push_str(s),
                Delta::Thought(s) => thought.push_str(s),
            });
        }
        assert!(r.finished);
        (r.finish(), text, thought)
    }

    fn target(p: Provider, model: &str) -> Target {
        Target {
            provider: p,
            url: String::new(),
            secret: "k".into(),
            conn: "c1".into(),
            model: model.into(),
        }
    }

    fn turns(raw: Option<Raw>) -> Vec<Turn> {
        vec![
            Turn::user("restart it", None, None),
            Turn::Assistant {
                text: "On it.".into(),
                thought: String::new(),
                tools: vec![Tool {
                    id: "a:1".into(),
                    name: "power".into(),
                    input: json!({ "action": "restart" }),
                    output: "done".into(),
                    ..Default::default()
                }],
                raw,
                error: None,
                model: String::new(),
            },
        ]
    }

    #[test]
    fn sse_in_pieces() {
        let mut s = Sse::default();
        let mut out = vec![];
        for part in [
            "event: x\r\nda",
            "ta: {\"a\":1}\r\n\r",
            "\n: ping\n\ndata: [DO",
            "NE]\n\n",
        ] {
            s.feed(part.as_bytes(), &mut out);
        }
        assert_eq!(out, ["{\"a\":1}", "[DONE]"]);
        // A character cut in two by the network.
        let bytes = "data: é\n\n".as_bytes();
        out.clear();
        s.feed(&bytes[..7], &mut out);
        s.feed(&bytes[7..], &mut out);
        assert_eq!(out, ["é"]);
    }

    #[test]
    fn anthropic_stream() {
        let (r, text, thought) = read(
            Wire::Messages,
            &[
                json!({"type":"message_start","message":{}}),
                json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hm"}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig"}}),
                json!({"type":"content_block_stop","index":0}),
                json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
                json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hi"}}),
                json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"t1","name":"power","input":{}}}),
                json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"action\":"}}),
                json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"start\"}"}}),
                json!({"type":"message_delta","delta":{"stop_reason":"tool_use"}}),
                json!({"type":"message_stop"}),
            ],
        );
        assert_eq!((text.as_str(), thought.trim()), ("Hi", "hm"));
        assert_eq!(r.calls[0].input, Ok(json!({ "action": "start" })));
        let raw = r.raw.unwrap();
        assert_eq!(
            raw[0],
            json!({"type":"thinking","thinking":"hm","signature":"sig"})
        );
        assert_eq!(raw[2]["input"]["action"], "start");
    }

    #[test]
    fn cut_off_answers_run_nothing() {
        for (reason, stop) in [
            ("max_tokens", Stop::Length),
            ("refusal", Stop::Refused(String::new())),
        ] {
            let (r, ..) = read(
                Wire::Messages,
                &[
                    json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t1","name":"power","input":{}}}),
                    json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}}),
                    json!({"type":"message_delta","delta":{"stop_reason":reason}}),
                    json!({"type":"message_stop"}),
                ],
            );
            assert!(r.calls.is_empty() && r.raw.is_none());
            assert_eq!(r.stop, stop);
        }
    }

    #[test]
    fn responses_stream() {
        let (r, text, _) = read(
            Wire::Responses,
            &[
                json!({"type":"response.output_item.done","item":{"type":"reasoning","id":"rs","encrypted_content":"x","summary":[]}}),
                json!({"type":"response.output_text.delta","delta":"Hi"}),
                json!({"type":"response.output_item.done","item":{"type":"message","id":"m","status":"completed","role":"assistant","content":[]}}),
                json!({"type":"response.output_item.done","item":{"type":"function_call","id":"f","call_id":"c","name":"power","arguments":"not json"}}),
                json!({"type":"response.completed","response":{}}),
            ],
        );
        assert_eq!(text, "Hi");
        assert_eq!(r.calls[0].input, Err("not json".into()));
        let raw = r.raw.unwrap();
        assert_eq!(raw[0]["id"], "rs");
        assert!(raw[1].get("id").is_none() && raw[2].get("id").is_none());
    }

    #[test]
    fn chat_stream() {
        let d = |v: Value| json!({ "choices": [{ "delta": v }] });
        let (r, text, _) = read(
            Wire::Chat,
            &[
                d(json!({"role":"assistant","content":"He"})),
                d(json!({"content":"y"})),
                d(
                    json!({"tool_calls":[{"index":0,"id":"c1","function":{"name":"power","arguments":""},"extra_content":{"google":{"thought_signature":"s"}}}]}),
                ),
                d(
                    json!({"tool_calls":[{"index":0,"function":{"arguments":"{\"action\":\"stop\"}"}}]}),
                ),
                d(json!({"tool_calls":[{"index":1,"id":"c2","function":{"name":"list_servers"}}]})),
                json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
            ],
        );
        assert_eq!(text, "Hey");
        assert_eq!(r.calls.len(), 2);
        assert_eq!(r.calls[0].input, Ok(json!({ "action": "stop" })));
        let raw = r.raw.unwrap();
        assert_eq!(
            raw["tool_calls"][0]["extra_content"]["google"]["thought_signature"],
            "s"
        );
        assert_eq!(raw["tool_calls"][1]["function"]["arguments"], "{}");
    }

    #[test]
    fn own_words_go_back_only_to_their_model() {
        let raw = |model: &str| {
            Some(Raw {
                conn: "c1".into(),
                model: model.into(),
                content: json!([{ "type": "thinking" }, { "type": "tool_use", "id": "a:1" }]),
            })
        };
        let t = target(Provider::Anthropic, "claude-opus-5-6");
        let r = |turns: &[Turn]| {
            messages_body(
                &t,
                &Request {
                    system: "s",
                    tools: &[],
                    turns,
                },
            )["messages"]
                .clone()
        };
        let same = r(&turns(raw("claude-opus-5-6")));
        assert_eq!(same[1]["content"][0]["type"], "thinking");
        assert_eq!(same[2]["content"][0]["tool_use_id"], "a:1");
        let other = r(&turns(raw("claude-sonnet-5-6")));
        assert_eq!(other[1]["content"][0]["type"], "text");
        assert_eq!(other[1]["content"][1]["id"], "a_1");
        assert_eq!(other[2]["content"][0]["tool_use_id"], "a_1");
    }

    #[test]
    fn plan_requests_follow_the_preview_rules() {
        let tools = [Spec {
            name: "power",
            description: "",
            schema: json!({}),
        }];
        let b = responses_body(
            &target(Provider::Chatgpt, "gpt-6.1-sol"),
            &Request {
                system: "s",
                tools: &tools,
                turns: &turns(None),
            },
        );
        assert_eq!(b["tools"][0]["type"], "namespace");
        assert_eq!(b["tools"][0]["tools"][0]["name"], "power");
        assert_eq!((&b["store"], &b["stream"]), (&json!(false), &json!(true)));
        assert_eq!(b["input"][2]["namespace"], "ribbon");
        assert_eq!(b["input"][3]["type"], "function_call_output");
        for k in [
            "max_output_tokens",
            "temperature",
            "user",
            "previous_response_id",
            "metadata",
        ] {
            assert!(b.get(k).is_none());
        }
        let b = responses_body(
            &target(Provider::Openai, "gpt-4o"),
            &Request {
                system: "s",
                tools: &tools,
                turns: &turns(None),
            },
        );
        assert_eq!(b["tools"][0]["name"], "power");
        assert!(b.get("include").is_none());
    }

    #[test]
    fn model_rules() {
        assert!(
            adaptive("claude-opus-5-6")
                && adaptive("claude-sonnet-4-6")
                && adaptive("claude-haiku-5-5")
        );
        assert!(!adaptive("claude-haiku-4-5-20251001") && !adaptive("claude-3-5-haiku-latest"));
        assert!(reasons("gpt-6.1-sol") && reasons("o3") && reasons("gpt-5"));
        assert!(!reasons("gpt-4o") && !reasons("omni-moderation-latest"));
        let v = json!({"data":[{"id":"gpt-6"},{"id":"gpt-image-2"},{"id":"text-embedding-3"},{"id":"gpt-4o-audio"}]});
        assert_eq!(parse_models(Provider::Openai, &v).len(), 1);
        let v = json!({"models":[{"slug":"a","display_name":"A","visibility":"list"},{"slug":"b","visibility":"hide"}]});
        assert_eq!(
            parse_models(Provider::Chatgpt, &v),
            [Model {
                id: "a".into(),
                name: "A".into()
            }]
        );
    }
}
