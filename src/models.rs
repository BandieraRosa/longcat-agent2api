//! 模型目录：线上 GET /models（API Key），失败时保留宿主缓存的上一份。

use agent2api_wasm_sdk::{self as sdk, http, json, Error, Result, Value};

use crate::{account, util, API_BASE};

fn model(item: &Value) -> Option<Value> {
    let id = item["id"].as_str()?.trim();
    if id.is_empty() {
        return None;
    }
    let lower = id.to_ascii_lowercase();
    let context = item["context_length"]
        .as_i64()
        .or_else(|| item["context_window"].as_i64())
        .or_else(|| item["max_input_tokens"].as_i64())
        .filter(|value| *value > 0)
        .unwrap_or(1_000_000);
    Some(json!({
        "id": id, "name": id, "context_length": context, "maxInputTokens": context,
        "supportsToolCall": true, "supportsReasoning": true,
        "supportsImages": lower.contains("2.5") || lower.contains("vl") || lower.contains("vision"),
    }))
}

pub fn cached() -> Result<Value> {
    let list = sdk::catalog::cached()?;
    Ok(if list.is_object() {
        list
    } else {
        json!({ "models": [], "meta": { "remote": false, "refreshed_at": 0 } })
    })
}

pub fn refresh() -> Result<Value> {
    let key = account::ensure()?;
    let response = http::open_timeout(
        "GET",
        &format!("{API_BASE}/models"),
        json!({ "authorization": format!("Bearer {key}"), "accept": "application/json" }),
        None,
        15_000,
    )?;
    let status = response.status;
    let bytes = response.bytes(4 * 1024 * 1024)?;
    if !(200..300).contains(&status) {
        let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let mut error = util::http_error(status, &body);
        util::redact(&mut error, &[&key]);
        if matches!(status, 401 | 403) {
            error.code = Some("login_required".into());
        }
        return Err(error);
    }
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| Error::http(502, "LongCat 模型目录不是有效 JSON"))?;
    let models: Vec<Value> = value["data"].as_array().into_iter().flatten().filter_map(model).collect();
    if models.is_empty() {
        return Ok(sdk::catalog::failed("LongCat 模型目录为空"));
    }
    Ok(sdk::catalog::refreshed(models))
}
