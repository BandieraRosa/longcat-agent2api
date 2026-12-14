//! 对话：请求体原样透传给 LongCat 的 OpenAI 兼容端点，SSE 帧原样回传，不改写、不聚合。
//! 首帧之前先看一眼：上游用 HTTP 200 包了一个 error 帧时，交给宿主去分类和换号，
//! 而不是先回 200 再在流里报错。

use agent2api_wasm_sdk::{self as sdk, http, json, Error, Result, Value};

use crate::{account, util, API_BASE};

const MAX_FIRST_EVENT: usize = 1024 * 1024;
const MAX_JSON: usize = 64 * 1024 * 1024;

struct Output {
    /// 上游回了完整 JSON（没按 stream 出帧）：收完后包成一帧再补 [DONE]。
    whole_json: bool,
    buffer: Vec<u8>,
    started: bool,
    done: bool,
}

fn first_event_error(buffer: &[u8]) -> Option<Error> {
    let text = String::from_utf8_lossy(buffer);
    for line in text.lines() {
        let Some(data) = line.trim().strip_prefix("data:") else { continue };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(data) else { continue };
        if value.get("error").is_some_and(|error| !error.is_null()) {
            return Some(util::http_error(util::stream_status(&value), &value));
        }
    }
    None
}

impl Output {
    fn push(&mut self, bytes: &[u8]) -> Result<()> {
        if self.whole_json {
            if self.buffer.len().saturating_add(bytes.len()) > MAX_JSON {
                return Err(Error::http(502, "LongCat 响应超过大小限制").with_code("protocol_error"));
            }
            self.buffer.extend_from_slice(bytes);
            return Ok(());
        }
        if self.started {
            return sdk::stream_bytes(bytes);
        }
        self.buffer.extend_from_slice(bytes);
        if self.buffer.len() > MAX_FIRST_EVENT {
            return Err(Error::http(502, "LongCat 首个流式事件超过大小限制").with_code("protocol_error"));
        }
        let first_complete = self.buffer.windows(2).any(|pair| pair == b"\n\n");
        if first_complete || self.buffer.len() > 256 * 1024 {
            self.start()?;
        }
        Ok(())
    }

    fn start(&mut self) -> Result<()> {
        if let Some(error) = first_event_error(&self.buffer) {
            return Err(error);
        }
        sdk::stream_head(200)?;
        self.started = true;
        let buffer = std::mem::take(&mut self.buffer);
        if !buffer.is_empty() {
            sdk::stream_bytes(&buffer)?;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if self.whole_json {
            let value: Value = serde_json::from_slice(&self.buffer)
                .map_err(|_| Error::http(502, "LongCat 未返回有效 JSON").with_code("protocol_error"))?;
            if value.get("error").is_some_and(|error| !error.is_null()) {
                return Err(util::http_error(util::stream_status(&value), &value));
            }
            sdk::stream_head(200)?;
            self.started = true;
            sdk::stream_event(&value)?;
            sdk::stream_bytes(b"data: [DONE]\n\n")?;
            self.done = true;
            return Ok(());
        }
        if !self.started {
            if self.buffer.is_empty() {
                return Err(Error::http(502, "LongCat 未返回任何内容"));
            }
            self.start()?;
        }
        self.done = true;
        Ok(())
    }
}

pub fn forward(params: &Value) -> Result<()> {
    let record = sdk::account()?;
    let key = account::api_key(&record["secret"])?;
    let body = params["body"].clone();
    if !body.is_object() {
        return Err(Error::http(400, "LongCat 请求体必须是 JSON 对象"));
    }
    if body["model"].as_str().is_none_or(|model| model.trim().is_empty()) {
        return Err(Error::http(400, "LongCat 请求缺少 model"));
    }
    let mut response = http::open(
        "POST",
        &format!("{API_BASE}/chat/completions"),
        json!({
            "authorization": format!("Bearer {key}"),
            "content-type": "application/json",
            "accept": "text/event-stream",
        }),
        Some(&body),
    )?;
    account::unchanged(&record)?;

    if !(200..300).contains(&response.status) {
        let status = response.status;
        let bytes = response.bytes(1024 * 1024)?;
        let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let mut error = util::http_error(status, &value);
        util::redact(&mut error, &[&key]);
        if matches!(status, 401 | 403) {
            error.code = Some("login_required".into());
        }
        return Err(error);
    }
    let content_type = response.headers["content-type"].as_str().unwrap_or("").to_ascii_lowercase();
    if content_type.contains("text/html") {
        return Err(Error::http(502, "LongCat 返回了网页而不是模型回答").with_code("protocol_error"));
    }
    let mut output = Output {
        whole_json: content_type.contains("application/json"),
        buffer: Vec::new(),
        started: false,
        done: false,
    };
    let result = (|| -> Result<()> {
        while let Some(bytes) = response.read()? {
            account::unchanged(&record)?;
            output.push(&bytes)?;
        }
        account::unchanged(&record)?;
        output.finish()
    })();
    result.map_err(|mut error| {
        util::redact(&mut error, &[&key]);
        if error.status.is_none() {
            error.status = Some(502);
        }
        // 已经开始输出才补错误帧；首帧前直接返回结构化错误，留给宿主分类和轮换。
        if output.started && !output.done {
            let _ = sdk::stream_event(&util::error_event(&error));
        }
        error
    })
}
