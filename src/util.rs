//! 小工具：取字段、拼错误、脱敏、错误分类。零 unwrap / expect / panic。

use agent2api_wasm_sdk::{json, Error, Value};

pub fn text(value: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|key| value[*key].as_str().map(str::trim).filter(|text| !text.is_empty()))
        .unwrap_or("")
        .to_string()
}

pub fn tail(text: &str, count: usize) -> String {
    text.chars().rev().take(count).collect::<Vec<_>>().into_iter().rev().collect()
}

/// 数字：JSON 数值或数值字符串；只认有限、非负、量级正常的读数。
pub fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|raw| raw.trim().parse::<f64>().ok()))
        .filter(|value| value.is_finite() && *value >= 0.0 && *value <= 1e15)
}

fn detail(body: &Value) -> String {
    for candidate in [&body["error"]["message"], &body["message"], &body["msg"], &body["error"], &body["error_desc"]] {
        if let Some(text) = candidate.as_str().map(str::trim).filter(|text| !text.is_empty()) {
            return text.to_string();
        }
    }
    String::new()
}

fn error_code(body: &Value) -> String {
    body["error"]["type"]
        .as_str()
        .or_else(|| body["error"]["code"].as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

pub fn http_error(status: u16, body: &Value) -> Error {
    let message = detail(body);
    let message = if message.is_empty() {
        format!("LongCat 接口 HTTP {status}")
    } else {
        message.chars().take(300).collect()
    };
    let code = error_code(body);
    let mut error = Error::http(status, message);
    if !code.is_empty() {
        error.code = Some(code);
    }
    error.upstream_code = body["error"]["code"].as_i64().or_else(|| body["code"].as_i64());
    error
}

pub fn redact_text(text: &str, secrets: &[&str]) -> String {
    let mut output = text.to_string();
    for secret in secrets.iter().filter(|secret| secret.len() >= 8) {
        output = output.replace(secret, "[redacted]");
    }
    output.chars().take(4096).collect()
}

pub fn redact(error: &mut Error, secrets: &[&str]) {
    error.message = redact_text(&error.message, secrets);
}

/// 宿主侧失败（沙箱、取消、超时、账号变更）：不是上游的回答，原样上抛，不吞。
pub fn host_failure(error: &Error) -> bool {
    matches!(
        error.code.as_deref(),
        Some(
            "forbidden"
                | "aborted"
                | "ABORT_ERR"
                | "cancelled"
                | "timeout"
                | "plugin_unavailable"
                | "plugin_resource_limit"
                | "plugin_protocol_error"
                | "account_changed"
        )
    ) || error.status == Some(499)
}

/// 流式响应 HTTP 200 但帧里带 error：按文本归类出对外的 HTTP 状态。
pub fn stream_status(value: &Value) -> u16 {
    let haystack = format!(
        "{} {} {}",
        value["error"]["code"].as_str().unwrap_or(""),
        value["error"]["type"].as_str().unwrap_or(""),
        value["error"]["message"].as_str().unwrap_or("")
    )
    .to_ascii_lowercase();
    if let Some(code) = value["error"]["code"].as_i64().filter(|code| matches!(code, 400..=599)) {
        return code as u16;
    }
    let quota = ["insufficient", "quota", "balance"];
    let rate = ["rate limit", "rate_limit", "too many requests"];
    let auth = ["api key", "api_key", "unauthor", "forbidden", "auth"];
    if quota.iter().any(|word| haystack.contains(word)) {
        return 402;
    }
    if rate.iter().any(|word| haystack.contains(word)) {
        return 429;
    }
    if auth.iter().any(|word| haystack.contains(word)) {
        return 401;
    }
    502
}

pub fn classify(status: u16, body: &Value) -> Value {
    let haystack = format!("{} {}", detail(body), error_code(body)).to_ascii_lowercase();
    let quota = status == 402
        || ["insufficient", "quota", "balance"].iter().any(|word| haystack.contains(word));
    let (kind, retryable) = if quota {
        ("quota", false)
    } else if status == 429 {
        ("rate_limit", true)
    } else if status == 401 || status == 403 {
        ("auth", false)
    } else if status >= 500 || status == 408 {
        ("transient", true)
    } else {
        ("upstream", false)
    };
    json!({ "kind": kind, "status": status, "retryable": retryable })
}

pub fn error_event(error: &Error) -> Value {
    json!({ "error": { "message": error.message, "status": error.status.unwrap_or(502), "type": "upstream_error",
        "code": error.code, "upstreamCode": error.upstream_code } })
}
