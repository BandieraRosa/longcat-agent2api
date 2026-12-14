//! LongCat（美团）独立 WASM 插件：API Key 对话透传 + 模型目录 + 网页会话额度查询。
//!
//! 两份凭据分工：API Key（Bearer）只发给 api.longcat.chat；网页 Cookie 只发给 longcat.chat
//! 的额度接口。任一方失效都不影响另一方：Cookie 过期只是读不到额度，对话照常。

mod account;
mod chat;
mod models;
mod usage;
mod util;
mod web;

use agent2api_wasm_sdk::{self as sdk, json, Result, Value};

pub const PROVIDER_ID: &str = "longcat";
pub const API_BASE: &str = "https://api.longcat.chat/openai/v1";

sdk::export_provider!(handle);

fn metadata() -> Value {
    use sdk::error_rules::{attach, class};
    let meta = json!({
        "id": PROVIDER_ID, "label": "LongCat", "order": 1,
        "capabilities": {
            "chat": true, "stateful": false, "refresh": false, "model_refresh": true,
            "usage": true, "checkin": false, "claims": false, "web_login": false,
            "sse_model_rewrite": false, "sse_strip_newline_chunks": false,
            "anonymous_default_session": false, "system_proxy_when_unset": false,
            "refresh_uses_account": true, "supports_default_model": false, "env_credentials": false
        },
        "login_methods": [{
            "kind": "token", "label": "粘贴 API Key", "placeholder": "LongCat API Key",
            "extra_fields": [{
                "key": "cookie", "type": "text", "label": "网页 Cookie（可选，用于查询额度）",
                "secret": true, "optional": true
            }]
        }],
        "account_features": { "identifier": ["id"], "long_lived": true, "usage": true },
        "default_models": []
    });
    attach(
        meta,
        vec![
            class("rate_limit", &[429], &[]),
            class("auth", &[401, 403], &[]),
            class("quota", &[402], &[]),
        ],
        vec![],
    )
}

fn handle(method: &str, params: Value) -> Result<Value> {
    match method {
        "init" => Ok(json!([metadata()])),
        "ping" => Ok(json!(true)),
        "provider.info" => Ok(metadata()),
        "admin.action" if params["action"] == "auth.methods" => Ok(account::methods(
            params["payload"]["locale"].as_str().unwrap_or("zh-CN"),
        )),
        "account.normalize" => account::normalize(&params),
        "account.view" => Ok(account::view(&params["secret"])),
        "account.identity" => Ok(json!(account::identity(&params["secret"])?)),
        // 静态 API Key 没有续期端点；刷新调用只是重新读同一把 Key。
        "token.ensure" | "token.refresh" => Ok(json!(account::ensure()?)),
        "token.expiring" => Ok(json!(false)),
        "models.list" => models::cached(),
        "models.refresh" => models::refresh(),
        "usage.query" => usage::query(),
        "conversation" => {
            chat::forward(&params)?;
            Ok(Value::Null)
        }
        "classify" => Ok(util::classify(
            params["status"]
                .as_u64()
                .and_then(|value| u16::try_from(value).ok())
                .unwrap_or(502),
            &params["body"],
        )),
        "is_error_response" => Ok(json!(
            params["status"].as_u64().unwrap_or(502) >= 400
                || params["body"].get("error").is_some_and(|value| !value.is_null())
        )),
        "error.policy" => Ok(json!({ "stop": false })),
        "retry.decision" => Ok(json!({ "action": "default" })),
        "retry_advice" => Ok(Value::Null),
        "cooldown_models" => Ok(json!({ "models": [] })),
        "reasoning_patch" => Ok(json!({
            "action": "skip", "reason": "保留 LongCat 上游的思考参数与历史思考块"
        })),
        "images.capabilities" => Ok(json!({ "generation": false, "editing": false })),
        _ => Err(sdk::Error::unsupported()),
    }
}
