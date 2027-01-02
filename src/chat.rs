//! 对话：请求体原样透传给 LongCat 的 OpenAI 兼容端点，SSE 帧原样回传，不改写、不聚合。
//! 首帧之前先看一眼：上游用 HTTP 200 包了一个 error 帧时，交给宿主去分类和换号，
//! 而不是先回 200 再在流里报错。
//! 仅在已见到非空 finish_reason、无错误帧且确实缺 `[DONE]` 时补发终态帧，
//! 对真正中断或带错误帧的流绝不伪造成功终态。

use agent2api_wasm_sdk::{self as sdk, http, json, Error, Result, Value};

use crate::{account, util, API_BASE};

const MAX_FIRST_EVENT: usize = 1024 * 1024;
const MAX_EVENT_BYTES: usize = 1024 * 1024;
const MAX_JSON: usize = 64 * 1024 * 1024;

/// 只读 SSE 状态嗅探器：跨分片跟踪 `finish_reason`、`[DONE]`、错误帧与尾部换行数（内存有界）。
#[derive(Default)]
struct SseTracker {
    line: Vec<u8>,
    data: Vec<u8>,
    line_bytes: usize,
    event_bytes: usize,
    skipping_event: bool,
    skip_lf: bool,
    first_line_seen: bool,
    tail_newlines: u8,
    saw_finish: bool,
    saw_done: bool,
    saw_error: bool,
}

impl SseTracker {
    fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if self.skip_lf {
                self.skip_lf = false;
                if byte == b'\n' {
                    continue;
                }
            }
            if byte == b'\r' || byte == b'\n' {
                self.tail_newlines = self.tail_newlines.saturating_add(1).min(2);
                self.consume_line();
                self.skip_lf = byte == b'\r';
            } else {
                self.tail_newlines = 0;
                self.line_bytes = self.line_bytes.saturating_add(1);
                self.event_bytes = self.event_bytes.saturating_add(1);
                if self.event_bytes > MAX_EVENT_BYTES {
                    self.line.clear();
                    self.data.clear();
                    self.skipping_event = true;
                }
                if !self.skipping_event {
                    self.line.push(byte);
                }
            }
        }
    }

    fn consume_line(&mut self) {
        if self.line_bytes > 0 {
            self.event_bytes = self.event_bytes.saturating_add(1);
            if self.event_bytes > MAX_EVENT_BYTES {
                self.line.clear();
                self.data.clear();
                self.skipping_event = true;
            }
        }
        if self.line_bytes == 0 {
            if !self.skipping_event {
                self.consume_data();
            }
            self.data.clear();
            self.event_bytes = 0;
            self.skipping_event = false;
        } else if !self.skipping_event {
            let line = if !self.first_line_seen {
                self.line
                    .strip_prefix(b"\xef\xbb\xbf")
                    .unwrap_or(&self.line)
            } else {
                &self.line
            };
            if let Some(event) = line.strip_prefix(b"event:") {
                if event.trim_ascii().eq_ignore_ascii_case(b"error") {
                    self.saw_error = true;
                }
            } else if let Some(payload) = line.strip_prefix(b"data:") {
                let payload = payload.strip_prefix(b" ").unwrap_or(payload);
                self.data.extend_from_slice(payload);
                self.data.push(b'\n');
            }
        }
        self.first_line_seen = true;
        self.line.clear();
        self.line_bytes = 0;
    }

    fn consume_data(&mut self) {
        let Ok(text) = std::str::from_utf8(&self.data) else {
            return;
        };
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if trimmed == "[DONE]" {
            self.saw_done = true;
            return;
        }
        let has_finish = self
            .data
            .windows(b"finish_reason".len())
            .any(|window| window == b"finish_reason");
        let has_error = self
            .data
            .windows(b"error".len())
            .any(|window| window == b"error");
        if !has_finish && !has_error {
            return;
        }
        let Ok(chunk) = serde_json::from_slice::<Value>(&self.data) else {
            return;
        };
        if chunk.get("error").is_some_and(|error| !error.is_null())
            || chunk["type"].as_str() == Some("error")
        {
            self.saw_error = true;
        }
        if chunk["choices"].as_array().is_some_and(|choices| {
            choices.iter().any(|choice| {
                choice["finish_reason"]
                    .as_str()
                    .is_some_and(|reason| !reason.is_empty())
            })
        }) {
            self.saw_finish = true;
        }
    }

    fn finish(&mut self) {
        if self.line_bytes > 0 {
            self.consume_line();
        }
        if !self.skipping_event {
            self.consume_data();
        }
        self.line.clear();
        self.data.clear();
        self.line_bytes = 0;
        self.event_bytes = 0;
        self.skipping_event = false;
        self.skip_lf = false;
    }

    fn synthetic_done(&self) -> Option<&'static [u8]> {
        if !(self.saw_finish && !self.saw_done && !self.saw_error) {
            return None;
        }
        Some(match self.tail_newlines {
            0 => b"\n\ndata: [DONE]\n\n",
            1 => b"\ndata: [DONE]\n\n",
            _ => b"data: [DONE]\n\n",
        })
    }
}

struct Output {
    /// 上游回了完整 JSON（没按 stream 出帧）：收完后包成一帧再补 [DONE]。
    whole_json: bool,
    buffer: Vec<u8>,
    started: bool,
    done: bool,
    sse: SseTracker,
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
        if value.get("error").is_some_and(|error| !error.is_null())
            || value["type"].as_str() == Some("error")
        {
            return Some(util::http_error(util::stream_status(&value), &value));
        }
    }
    None
}

fn has_event_boundary(buffer: &[u8]) -> bool {
    buffer.windows(2).any(|pair| pair == b"\n\n")
        || buffer.windows(4).any(|quad| quad == b"\r\n\r\n")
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
            self.sse.feed(bytes);
            return sdk::stream_bytes(bytes);
        }
        self.buffer.extend_from_slice(bytes);
        if self.buffer.len() > MAX_FIRST_EVENT {
            return Err(Error::http(502, "LongCat 首个流式事件超过大小限制").with_code("protocol_error"));
        }
        let first_complete = has_event_boundary(&self.buffer);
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
            self.sse.feed(&buffer);
            sdk::stream_bytes(&buffer)?;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if self.whole_json {
            let value: Value = serde_json::from_slice(&self.buffer)
                .map_err(|_| Error::http(502, "LongCat 未返回有效 JSON").with_code("protocol_error"))?;
            if value.get("error").is_some_and(|error| !error.is_null())
                || value["type"].as_str() == Some("error")
            {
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
        self.sse.finish();
        if let Some(frame) = self.sse.synthetic_done() {
            sdk::stream_bytes(frame)?;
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
        let value: Value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        let class = util::classify(status, &value);
        let mut error = util::http_error(status, &value);
        util::redact(&mut error, &[&key]);
        // 仅在分类确认 token_expired 时才标 login_required；403 额度超限标 quota_exhausted，避免误判掉线。
        if class["kind"].as_str() == Some("token_expired") {
            error.code = Some("login_required".into());
        } else if status == 403 && class["kind"].as_str() == Some("quota_limited") {
            error.code = Some("quota_exhausted".into());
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
        sse: SseTracker::default(),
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

#[cfg(test)]
mod tests {
    use super::{first_event_error, has_event_boundary, SseTracker};

    #[test]
    fn event_boundary_accepts_lf_and_crlf() {
        assert!(has_event_boundary(b"data: ok\n\n"));
        assert!(has_event_boundary(b"data: ok\r\n\r\n"));
        assert!(!has_event_boundary(b"data: ok\r\n"));
        assert!(!has_event_boundary(b"data: ok\n"));
    }

    #[test]
    fn synthesizes_done_when_finish_seen_without_done_or_error() {
        let mut sse = SseTracker::default();
        sse.feed(b"data:{\"choices\":[{\"index\":0,\"delta\":{\"content\":\"\",\"role\":\"assistant\"},\"finish_reason\":\"stop\"}]}\n\n");
        sse.feed(b"data:{\"choices\":[],\"usage\":{\"total_tokens\":30}}\n\n");
        sse.finish();
        assert_eq!(sse.synthetic_done(), Some(b"data: [DONE]\n\n".as_slice()));
    }

    #[test]
    fn handles_split_chunks_and_crlf_and_missing_trailing_newlines() {
        let part1 = b"data: {\"choices\":[{\"finish_rea";
        let part2 = b"son\":\"stop\",\"index\":0,\"delta\":{}}]}\r";
        let part3 = b"\n\r\ndata: {\"choices\":[],\"usage\":{\"total_tokens\":5}}\n";
        let mut sse = SseTracker::default();
        sse.feed(part1);
        sse.feed(part2);
        sse.feed(part3);
        sse.finish();
        assert_eq!(sse.synthetic_done(), Some(b"\ndata: [DONE]\n\n".as_slice()));

        let mut no_nl = SseTracker::default();
        no_nl.feed(b"data: {\"choices\":[{\"finish_reason\":\"stop\"}]}");
        no_nl.finish();
        assert_eq!(
            no_nl.synthetic_done(),
            Some(b"\n\ndata: [DONE]\n\n".as_slice())
        );
    }

    #[test]
    fn does_not_synthesize_when_done_present_truncated_null_finish_or_errored() {
        let mut with_done = SseTracker::default();
        with_done.feed(b"data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
        with_done.finish();
        assert_eq!(with_done.synthetic_done(), None);

        let mut truncated = SseTracker::default();
        truncated.feed(b"data: {\"choices\":[{\"delta\":{\"content\":\"hi finish_reason stop\"}}]}\n\n");
        truncated.finish();
        assert_eq!(truncated.synthetic_done(), None);

        let mut null_finish = SseTracker::default();
        null_finish.feed(b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\n\n");
        null_finish.finish();
        assert_eq!(null_finish.synthetic_done(), None);

        let mut errored_after_finish = SseTracker::default();
        errored_after_finish.feed(b"data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\n");
        errored_after_finish.feed(b"data: {\"error\":{\"message\":\"upstream abort\"}}\n\n");
        errored_after_finish.finish();
        assert_eq!(errored_after_finish.synthetic_done(), None);

        let mut typed_error_after_finish = SseTracker::default();
        typed_error_after_finish.feed(b"data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\n");
        typed_error_after_finish.feed(b"data: {\"type\":\"error\",\"message\":\"boom\"}\n\n");
        typed_error_after_finish.finish();
        assert_eq!(typed_error_after_finish.synthetic_done(), None);

        let mut event_error = SseTracker::default();
        event_error.feed(b"data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\n");
        event_error.feed(b"event: error\ndata: {\"message\":\"boom\"}\n\n");
        event_error.finish();
        assert_eq!(event_error.synthetic_done(), None);
    }

    #[test]
    fn first_event_error_detects_error_object_and_typed_error_frames() {
        let error_obj = first_event_error(
            b"data: {\"error\":{\"message\":\"insufficient balance\"}}\n\n",
        )
        .expect("expected error object detection");
        assert_eq!(error_obj.status, Some(402));
        assert_eq!(error_obj.message, "insufficient balance");

        let typed_error =
            first_event_error(b"data: {\"type\":\"error\",\"message\":\"upstream boom\"}\n\n")
                .expect("expected typed error detection");
        assert_eq!(typed_error.status, Some(502));
        assert_eq!(typed_error.message, "upstream boom");

        assert!(first_event_error(b"data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n").is_none());
        assert!(first_event_error(b"data: {\"error\":null,\"choices\":[]}\n\n").is_none());
        assert!(first_event_error(b"data: [DONE]\n\n").is_none());
    }
}
