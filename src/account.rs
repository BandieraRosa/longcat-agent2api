//! 账号：API Key（对话）+ 可选网页 Cookie（额度）。两份凭据都只存在 secret 里，公开视图不带本体。

use agent2api_wasm_sdk::{self as sdk, http, json, Error, Result, Value};
use sha2::{Digest, Sha256};

use crate::{util, web, API_BASE};

const KEY_FIELDS: &[&str] = &["apiKey", "api_key", "key"];
const COOKIE_FIELDS: &[&str] = &["cookie", "webCookie"];
const TRIM: [char; 5] = ['"', '\'', ',', ';', '\u{0060}'];

/// 表单值可能出现在几种信封里：宿主的手工表单在 source.payload，账号编辑 / 导入在 secret，
/// 旧信封在 payload / inputs。逐个找，不认「只会有一种形状」。
pub fn form(params: &Value, keys: &[&str]) -> String {
    let envelopes: [&Value; 5] = [
        &params["source"]["payload"],
        &params["payload"],
        &params["inputs"],
        &params["secret"],
        params,
    ];
    for envelope in envelopes {
        if !envelope.is_object() {
            continue;
        }
        for nested in ["inputs", "payload"] {
            if envelope[nested].is_object() {
                let value = util::text(&envelope[nested], keys);
                if !value.is_empty() {
                    return value;
                }
            }
        }
        let value = util::text(envelope, keys);
        if !value.is_empty() {
            return value;
        }
    }
    String::new()
}

pub fn cookie(secret: &Value) -> String {
    util::text(secret, COOKIE_FIELDS)
}

pub fn api_key(secret: &Value) -> Result<String> {
    let key = util::text(secret, KEY_FIELDS);
    if key.is_empty() {
        return Err(Error::http(401, "LongCat 账号缺少 API Key，请重新添加").with_code("login_required"));
    }
    Ok(key)
}

pub fn identity(secret: &Value) -> Result<String> {
    let key = api_key(secret)?;
    Ok(format!("longcat-{}", &format!("{:x}", Sha256::digest(key.as_bytes()))[..16]))
}

pub fn view(secret: &Value) -> Value {
    let key = util::text(secret, KEY_FIELDS);
    let cookie = cookie(secret);
    let mut name = util::text(secret, &["name"]);
    if name.is_empty() {
        name = if key.is_empty() {
            "LongCat".into()
        } else {
            format!("LongCat {}", util::tail(&key, 4))
        };
    }
    json!({
        "name": name,
        "tokenTail": util::tail(&key, 4),
        "hasApiKey": !key.is_empty(),
        "hasCookie": !cookie.is_empty(),
        "webUserName": util::text(secret, &["userName"]),
        "longLived": true,
        "canRefresh": false,
        "available": !key.is_empty(),
    })
}

fn clean_cookie(raw: &str) -> Result<String> {
    let mut text = raw.trim().trim_start_matches('\u{feff}').trim();
    for prefix in ["Cookie:", "cookie:"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim();
        }
    }
    let joined: String = text.chars().filter(|ch| !matches!(ch, '\r' | '\n')).collect();
    let text = joined.trim().to_string();
    if text.is_empty() {
        return Ok(String::new());
    }
    if text.len() > 32 * 1024 || text.chars().any(char::is_control) || !text.contains('=') {
        return Err(Error::http(
            400,
            "Cookie 格式无效：请在浏览器开发者工具里复制请求头中 Cookie: 后面的整行内容",
        ));
    }
    Ok(text)
}

pub fn normalize(params: &Value) -> Result<Value> {
    let key = form(params, KEY_FIELDS);
    let key = key.trim_matches(TRIM).trim().to_string();
    if key.is_empty() {
        return Err(Error::http(400, "请粘贴 LongCat API Key（longcat.chat/platform → API Key）"));
    }
    if key.len() > 512 || key.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err(Error::http(400, "LongCat API Key 格式无效：不应含空格或换行"));
    }

    // 尽力校验：只有上游明确拒绝才判定 Key 无效；网络失败不拦着添加。
    let probe = http::open_timeout(
        "GET",
        &format!("{API_BASE}/models"),
        json!({ "authorization": format!("Bearer {key}"), "accept": "application/json" }),
        None,
        8_000,
    );
    match probe {
        Ok(response) if matches!(response.status, 401 | 403) => {
            let _ = response.bytes(64 * 1024);
            return Err(Error::http(401, "LongCat API Key 无效或已被禁用，请在 longcat.chat/platform 重新生成")
                .with_code("login_required"));
        }
        Ok(_) => {}
        Err(ref error) if util::host_failure(error) && error.code.as_deref() != Some("timeout") => {
            return Err(error.clone())
        }
        Err(_) => {}
    }

    let cookie = clean_cookie(&form(params, COOKIE_FIELDS))?;
    let mut user_name = String::new();
    if !cookie.is_empty() {
        match web::current_user(&cookie) {
            Ok(user) => user_name = web::display_name(&user),
            Err(ref error) if web::is_expired(error) => {
                return Err(Error::http(
                    401,
                    "LongCat 网页 Cookie 已失效，请重新登录 longcat.chat 后再复制",
                )
                .with_code("login_required"))
            }
            Err(ref error) if util::host_failure(error) => return Err(error.clone()),
            Err(_) => {}
        }
    }

    let explicit = util::text(params, &["name"]);
    let name = if !explicit.is_empty() {
        explicit
    } else if !user_name.is_empty() {
        format!("LongCat {user_name}")
    } else {
        format!("LongCat {}", util::tail(&key, 4))
    };
    if name.chars().count() > 100
        || name.chars().any(char::is_control)
        || name.contains(&key)
        || (!cookie.is_empty() && name.contains(&cookie))
    {
        return Err(Error::http(400, "账号备注过长、包含控制字符或凭据本体"));
    }

    let mut secret = json!({ "apiKey": key, "cookie": cookie, "name": name });
    if !user_name.is_empty() {
        secret["userName"] = json!(user_name);
    }
    Ok(json!({ "identity": identity(&secret)?, "secret": secret, "public": view(&secret), "desktop": false }))
}

/// 操作期间账号被改过就放弃本次结果，不把旧凭据的读数写回新账号。
pub fn unchanged(before: &Value) -> Result<()> {
    let after = sdk::account()?;
    if ["id", "provider", "identity", "secret"]
        .iter()
        .any(|key| before[*key] != after[*key])
    {
        return Err(Error::http(409, "LongCat 账号在操作期间已变化，请重试").with_code("account_changed"));
    }
    Ok(())
}

pub fn ensure() -> Result<String> {
    let record = sdk::account()?;
    let key = api_key(&record["secret"])?;
    unchanged(&record)?;
    Ok(key)
}

pub fn methods(locale: &str) -> Value {
    let (label, key_label, cookie_label, instructions) = match locale {
        "en" => (
            "Paste API Key",
            "API Key",
            "Web Cookie (optional, for usage query)",
            "Copy the API Key from longcat.chat/platform. To show quota, sign in to longcat.chat in a browser and paste the Cookie header of a request there.",
        ),
        "zh-Hant" => (
            "貼上 API Key",
            "API Key",
            "網頁 Cookie（可選，用於查詢額度）",
            "從 longcat.chat/platform 複製 API Key。要顯示額度，請先在瀏覽器登入 longcat.chat，再貼上請求裡的 Cookie。",
        ),
        _ => (
            "粘贴 API Key",
            "API Key",
            "网页 Cookie（可选，用于查询额度）",
            "从 longcat.chat/platform 复制 API Key。要显示额度，请先在浏览器登录 longcat.chat，再把请求头里 Cookie: 后面的整行贴进来。",
        ),
    };
    json!({ "methods": [{
        "methodIndex": 0, "type": "api", "label": label,
        "prompts": [
            { "key": "apiKey", "type": "text", "label": key_label, "secret": true },
            { "key": "cookie", "type": "text", "label": cookie_label, "secret": true, "optional": true }
        ],
        "instructions": instructions
    }] })
}
