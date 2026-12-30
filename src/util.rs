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
    for candidate in [
        body,
        &body["error"]["message"],
        &body["message"],
        &body["msg"],
        &body["error"],
        &body["error_desc"],
        &body["errorMsg"],
    ] {
        if let Some(text) = candidate.as_str().map(str::trim).filter(|text| !text.is_empty()) {
            return text.to_string();
        }
    }
    String::new()
}

fn error_message(status: u16, body: &Value) -> String {
    let message = detail(body);
    if message.is_empty() {
        format!("LongCat 接口 HTTP {status}")
    } else {
        message.chars().take(300).collect()
    }
}

fn upstream_code(body: &Value) -> Option<i64> {
    body["upstreamCode"]
        .as_i64()
        .or_else(|| body["upstream_code"].as_i64())
        .or_else(|| body["error"]["code"].as_i64())
        .or_else(|| body["code"].as_i64())
        .or_else(|| {
            body["error"]["code"]
                .as_str()
                .and_then(|raw| raw.trim().parse::<i64>().ok())
        })
        .or_else(|| body["code"].as_str().and_then(|raw| raw.trim().parse::<i64>().ok()))
}

fn reset_at(body: &Value) -> Option<i64> {
    body["resetAt"]
        .as_i64()
        .or_else(|| body["reset_at"].as_i64())
        .filter(|value| *value > 0 && *value <= (1_i64 << 53) - 1)
}

fn error_code(body: &Value) -> String {
    body["error"]["type"]
        .as_str()
        .or_else(|| body["error"]["code"].as_str())
        .or_else(|| body["code"].as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

pub fn http_error(status: u16, body: &Value) -> Error {
    let message = error_message(status, body);
    let code = error_code(body);
    let mut error = Error::http(status, message);
    if !code.is_empty() {
        error.code = Some(code);
    }
    error.upstream_code = upstream_code(body);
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

fn is_quota(haystack: &str) -> bool {
    [
        "quota",
        "balance",
        "credit",
        "insufficient_funds",
        "insufficient funds",
    ]
    .iter()
    .any(|word| haystack.contains(word))
}

fn is_content_blocked(haystack: &str) -> bool {
    [
        "blocked by security policy",
        "unapproved channel",
        "illegal api invocation",
    ]
    .iter()
    .any(|pattern| haystack.contains(pattern))
}

fn is_rate_limit(haystack: &str) -> bool {
    ["rate limit", "rate_limit", "ratelimit", "too many requests"]
        .iter()
        .any(|word| haystack.contains(word))
}

fn is_auth(haystack: &str) -> bool {
    ["api key", "api_key", "unauthor", "forbidden", "auth"]
        .iter()
        .any(|word| haystack.contains(word))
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
    if is_quota(&haystack) {
        return 402;
    }
    if is_rate_limit(&haystack) {
        return 429;
    }
    if is_auth(&haystack) {
        return 401;
    }
    502
}

/// 宿主 classify RPC：严格返回 `agent2api_provider_protocol::ErrorClass` 封闭四档契约
/// （`quota_limited` / `token_expired` / `content_blocked` / `fatal`）。
pub fn classify(status: u16, body: &Value) -> Value {
    let raw = detail(body);
    let message = error_message(status, body);
    let upstream_code = upstream_code(body);
    let haystack = format!("{raw} {}", error_code(body)).to_ascii_lowercase();
    if status == 402 {
        return json!({
            "kind": "quota_limited",
            "reset_at": reset_at(body),
            "message": message,
            "upstream_code": upstream_code,
            "status": 402,
        });
    }
    if status == 403 && is_quota(&haystack) {
        return json!({
            "kind": "quota_limited",
            "reset_at": reset_at(body),
            "message": message,
            "upstream_code": upstream_code,
            "status": 403,
        });
    }
    if status == 401 || status == 403 || (status == 200 && is_auth(&haystack)) {
        return json!({
            "kind": "token_expired",
            "message": message,
        });
    }
    let quota = is_quota(&haystack);
    let rate_limit = status == 429 || (status == 200 && is_rate_limit(&haystack));
    if quota || rate_limit {
        let mapped_status = if status == 200 {
            if quota { 402 } else { 429 }
        } else {
            status
        };
        return json!({
            "kind": "quota_limited",
            "reset_at": reset_at(body),
            "message": message,
            "upstream_code": upstream_code,
            "status": mapped_status,
        });
    }
    if status >= 400 && is_content_blocked(&haystack) {
        return json!({
            "kind": "content_blocked",
            "status": status,
            "message": message,
            "upstream_code": upstream_code,
        });
    }
    json!({
        "kind": "fatal",
        "status": status,
        "message": message,
        "upstream_code": upstream_code,
    })
}

pub fn error_event(error: &Error) -> Value {
    json!({ "error": { "message": error.message, "status": error.status.unwrap_or(502), "type": "upstream_error",
        "code": error.code, "upstreamCode": error.upstream_code } })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classify_matches_host_error_class_contract() {
        assert_eq!(
            classify(401, &json!({ "error": { "message": "Invalid API key" } })),
            json!({ "kind": "token_expired", "message": "Invalid API key" })
        );
        assert_eq!(
            classify(403, &json!({ "error": { "message": "Insufficient permissions" } }))["kind"],
            "token_expired"
        );
        assert_eq!(
            classify(402, &json!({})),
            json!({
                "kind": "quota_limited",
                "reset_at": null,
                "message": "LongCat 接口 HTTP 402",
                "upstream_code": null,
                "status": 402,
            })
        );
        assert_eq!(
            classify(
                429,
                &json!({ "error": { "message": "Too many requests", "code": "1005" }, "resetAt": 1797833999000_i64 })
            ),
            json!({
                "kind": "quota_limited",
                "reset_at": 1797833999000_i64,
                "message": "Too many requests",
                "upstream_code": 1005,
                "status": 429,
            })
        );
        assert_eq!(
            classify(400, &json!({ "error": { "message": "blocked by security policy" } })),
            json!({
                "kind": "content_blocked",
                "status": 400,
                "message": "blocked by security policy",
                "upstream_code": null,
            })
        );
        assert_eq!(
            classify(502, &json!("Bad Gateway")),
            json!({
                "kind": "fatal",
                "status": 502,
                "message": "Bad Gateway",
                "upstream_code": null,
            })
        );
        assert_eq!(
            classify(400, &json!({ "error": { "message": "bad param", "code": "invalid_request" } })),
            json!({
                "kind": "fatal",
                "status": 400,
                "message": "bad param",
                "upstream_code": null,
            })
        );
        assert_eq!(
            classify(200, &json!({ "error": { "message": "rate limit exceeded" } }))["status"],
            429
        );
        assert_eq!(
            classify(200, &json!({ "error": { "message": "insufficient balance" } }))["status"],
            402
        );
        assert_eq!(
            classify(200, &json!({ "error": { "message": "Invalid API key" } }))["kind"],
            "token_expired"
        );
    }

    #[test]
    fn http_error_parses_string_code_and_error_msg() {
        let error = http_error(400, &json!({ "errorMsg": "bad input", "code": "40012" }));
        assert_eq!(error.status, Some(400));
        assert_eq!(error.message, "bad input");
        assert_eq!(error.upstream_code, Some(40012));
        assert_eq!(error.code.as_deref(), Some("40012"));
    }

    #[test]
    fn stream_status_maps_error_frames() {
        assert_eq!(stream_status(&json!({ "error": { "message": "insufficient balance" } })), 402);
        assert_eq!(stream_status(&json!({ "error": { "message": "rate limit" } })), 429);
        assert_eq!(stream_status(&json!({ "error": { "message": "invalid api key" } })), 401);
        assert_eq!(stream_status(&json!({ "error": { "code": 503, "message": "down" } })), 503);
        assert_eq!(stream_status(&json!({ "error": { "message": "other" } })), 502);
    }

    #[test]
    fn classify_distinguishes_403_quota_from_auth() {
        assert_eq!(
            classify(
                403,
                &json!({
                    "error": { "message": "API key quota exceeded", "code": "40301" },
                    "reset_at": 1797833999000_i64,
                })
            ),
            json!({
                "kind": "quota_limited",
                "reset_at": 1797833999000_i64,
                "message": "API key quota exceeded",
                "upstream_code": 40301,
                "status": 403,
            })
        );
        assert_eq!(
            classify(403, &json!({ "error": { "message": "Insufficient permissions" } })),
            json!({
                "kind": "token_expired",
                "message": "Insufficient permissions",
            })
        );
        assert_eq!(
            classify(403, &json!({ "error": { "message": "insufficient balance" } }))["kind"],
            "quota_limited"
        );
    }

    #[test]
    fn classify_preserves_plain_string_body() {
        assert_eq!(
            classify(403, &json!("  quota exceeded  ")),
            json!({
                "kind": "quota_limited",
                "reset_at": null,
                "message": "quota exceeded",
                "upstream_code": null,
                "status": 403,
            })
        );
        assert_eq!(
            classify(403, &json!("access denied")),
            json!({
                "kind": "token_expired",
                "message": "access denied",
            })
        );
        assert_eq!(
            classify(502, &json!("upstream timeout")),
            json!({
                "kind": "fatal",
                "status": 502,
                "message": "upstream timeout",
                "upstream_code": null,
            })
        );
    }

    #[test]
    fn classify_detects_content_blocked() {
        for phrase in [
            "blocked by security policy",
            "unapproved channel",
            "illegal api invocation",
        ] {
            assert_eq!(
                classify(400, &json!({ "error": { "message": phrase } })),
                json!({
                    "kind": "content_blocked",
                    "status": 400,
                    "message": phrase,
                    "upstream_code": null,
                })
            );
        }
        assert_eq!(
            classify(200, &json!({ "error": { "message": "blocked by security policy" } }))["kind"],
            "fatal"
        );
    }
}
