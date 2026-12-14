//! LongCat 网页端的额度接口。
//!
//! LongCat 的公开 API（api.longcat.chat）没有任何额度 / 余额接口，额度只能在 longcat.chat
//! 的网页登录会话里读。这里的请求序列与字段名参照 CodexBar 项目的 longcat 实现（非官方文档）：
//!   1. GET  /api/v1/user-current                                  校验会话、取账号名
//!   2. POST /api/pay/quota/metering/token-packs/summary           当前 Token 包批次（主读数）
//!   3. GET  /api/lc-platform/v1/tokenUsage                        旧用量接口（上一步没有生效批次时兜底）
//!   4. GET  /api/lc-platform/v1/pending-fuel-packages             加油包（各自带到期时间）
//! 只带网页 Cookie，绝不带 API Key；任一请求返回 401 / 403 即视为登录态失效。

use agent2api_wasm_sdk::{http, json, Error, Result, Value};

use crate::util;

pub const WEB_ORIGIN: &str = "https://longcat.chat";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub fn expired() -> Error {
    Error::http(401, "LongCat 网页登录已失效，请重新登录 longcat.chat 后更新 Cookie").with_code("login_required")
}

pub fn is_expired(error: &Error) -> bool {
    error.status == Some(401) && error.code.as_deref() == Some("login_required")
}

fn headers(cookie: &str, with_body: bool) -> Value {
    let mut headers = json!({
        "cookie": cookie,
        "accept": "application/json, text/plain, */*",
        "origin": WEB_ORIGIN,
        "referer": format!("{WEB_ORIGIN}/platform/usage"),
        "accept-language": "zh-CN,zh;q=0.9,en;q=0.8",
        "user-agent": USER_AGENT,
    });
    if with_body {
        headers["content-type"] = json!("application/json");
    }
    headers
}

fn call(cookie: &str, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
    let response = http::open_timeout(
        method,
        &format!("{WEB_ORIGIN}{path}"),
        headers(cookie, body.is_some()),
        body,
        12_000,
    )?;
    let status = response.status;
    let bytes = response.bytes(2 * 1024 * 1024)?;
    if status == 401 || status == 403 {
        return Err(expired());
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| {
        if (200..300).contains(&status) {
            Error::http(502, "LongCat 网页接口未返回有效 JSON")
        } else {
            util::http_error(status, &Value::Null)
        }
    })?;
    if !(200..300).contains(&status) {
        return Err(util::http_error(status, &value));
    }
    if let Some(code) = value["code"]
        .as_i64()
        .or_else(|| value["code"].as_str().and_then(|raw| raw.trim().parse::<i64>().ok()))
    {
        if code == 401 || code == 403 {
            return Err(expired());
        }
        if code != 0 && code != 200 {
            let mut error = util::http_error(502, &value);
            if error.message.starts_with("LongCat 接口") {
                error.message = format!("LongCat 网页接口返回错误码 {code}");
            }
            return Err(error);
        }
    }
    Ok(if value["data"].is_object() { value["data"].clone() } else { value })
}

pub fn current_user(cookie: &str) -> Result<Value> {
    call(cookie, "GET", "/api/v1/user-current", None)
}

pub fn token_pack_summary(cookie: &str) -> Result<Value> {
    call(cookie, "POST", "/api/pay/quota/metering/token-packs/summary", Some(&json!({})))
}

pub fn token_usage(cookie: &str) -> Result<Value> {
    call(cookie, "GET", "/api/lc-platform/v1/tokenUsage", None)
}

pub fn fuel_packages(cookie: &str) -> Result<Value> {
    call(cookie, "GET", "/api/lc-platform/v1/pending-fuel-packages", None)
}

/// 账号显示名：字段名没有公开文档，按常见命名逐个试。
pub fn display_name(user: &Value) -> String {
    util::text(
        user,
        &["nickname", "nickName", "name", "username", "userName", "email", "mobile", "phone"],
    )
}
