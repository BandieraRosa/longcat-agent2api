//! 额度：Token 包（主读数）+ 加油包（带到期）。读不到的字段不补零，两类都读不到就报错而不是显示零余额。

use agent2api_wasm_sdk::{self as sdk, json, Error, Result, Value};

use crate::{account, util, web, PROVIDER_ID};

const NO_COOKIE: &str = "未填写网页 Cookie，读不到额度：LongCat 的 API Key 查不了额度，请在账号里补上 longcat.chat 的登录 Cookie";

fn rounded(value: f64, digits: usize) -> String {
    let text = if digits == 2 { format!("{:.2}", value) } else { format!("{:.1}", value) };
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn tokens(value: f64) -> String {
    if value >= 1e8 {
        format!("{} 亿", rounded(value / 1e8, 2))
    } else if value >= 1e4 {
        format!("{} 万", rounded(value / 1e4, 1))
    } else {
        let plain = (value.round() as i64).to_string();
        let mut grouped = String::new();
        for (index, ch) in plain.chars().rev().enumerate() {
            if index > 0 && index % 3 == 0 && ch.is_ascii_digit() {
                grouped.push(',');
            }
            grouped.push(ch);
        }
        grouped.chars().rev().collect()
    }
}

/// 到期时间：Unix 秒 / 毫秒、RFC3339、或控制台的「YYYY-MM-DD HH:mm:ss」（按北京时间）。
fn expiry(value: &Value) -> Option<i64> {
    if let Some(number) = util::number(value) {
        if number >= 1e12 {
            return Some(number as i64);
        }
        if number >= 1e9 {
            return Some((number * 1000.0) as i64);
        }
        return None;
    }
    let raw = value.as_str()?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(at) = chrono::DateTime::parse_from_rfc3339(raw) {
        return Some(at.timestamp_millis());
    }
    let zone = chrono::FixedOffset::east_opt(8 * 3600)?;
    chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S")
        .ok()?
        .and_local_timezone(zone)
        .single()
        .map(|at| at.timestamp_millis())
}

fn month_day(at_ms: i64) -> String {
    let zone = chrono::FixedOffset::east_opt(8 * 3600);
    match (chrono::DateTime::<chrono::Utc>::from_timestamp_millis(at_ms), zone) {
        (Some(at), Some(zone)) => at.with_timezone(&zone).format("%m-%d").to_string(),
        _ => String::new(),
    }
}

fn percent(left: f64, total: f64) -> Option<f64> {
    (total > 0.0).then(|| ((left / total * 100.0).clamp(0.0, 100.0) * 1000.0).round() / 1000.0)
}

pub fn query() -> Result<Value> {
    let record = sdk::account()?;
    let _key = account::api_key(&record["secret"])?;
    let cookie = account::cookie(&record["secret"]);
    if cookie.is_empty() {
        return Ok(json!({
            "provider": PROVIDER_ID, "unit": "tokens", "windows": [], "available": null,
            "note": NO_COOKIE, "warnings": [NO_COOKIE],
        }));
    }

    let user = web::current_user(&cookie)?;
    account::unchanged(&record)?;
    let mut warnings: Vec<String> = Vec::new();

    // 主读数：当前生效的 Token 包批次；没有就退到旧用量接口。
    let summary = web::token_pack_summary(&cookie);
    if let Err(error) = &summary {
        if web::is_expired(error) {
            return Err(error.clone());
        }
    }
    let lot = summary
        .as_ref()
        .ok()
        .map(|value| value["currentLot"].clone())
        .unwrap_or(Value::Null);
    let lot_total = util::number(&lot["totalToken"]);
    let lot_active = lot["status"].as_str().is_some_and(|status| status.eq_ignore_ascii_case("ACTIVE"))
        && lot_total.is_some_and(|total| total > 0.0);
    let (total, used, primary_label) = if lot_active {
        (
            lot_total,
            Some(util::number(&lot["consumedToken"]).unwrap_or(0.0)),
            "Token 包",
        )
    } else {
        match web::token_usage(&cookie) {
            Ok(payload) => {
                let usage = if payload["usage"].is_object() { &payload["usage"] } else { &payload };
                match util::number(&usage["totalToken"]) {
                    Some(total) => (
                        Some(total),
                        util::number(&usage["usedToken"])
                            .or_else(|| util::number(&usage["availableToken"]).map(|left| (total - left).max(0.0))),
                        "Token 额度",
                    ),
                    None => {
                        warnings.push("LongCat 用量接口未返回 totalToken，未当成零额度".into());
                        (None, None, "Token 额度")
                    }
                }
            }
            Err(error) if web::is_expired(&error) => return Err(error),
            Err(error) if util::host_failure(&error) => return Err(error),
            Err(error) => {
                warnings.push(util::redact_text(&format!("用量暂未读取：{}", error.message), &[&cookie]));
                (None, None, "Token 额度")
            }
        }
    };

    // 加油包：各包剩余相加，取最近的到期时间。
    let mut fuel_left = 0.0;
    let mut fuel_used = 0.0;
    let mut fuel_total: Option<f64> = None;
    let mut fuel_count: u32 = 0;
    let mut fuel_reset: Option<i64> = None;
    match web::fuel_packages(&cookie) {
        Ok(payload) => {
            fuel_total = util::number(&payload["totalQuota"]);
            for pack in payload["list"].as_array().into_iter().flatten() {
                let left = util::number(&pack["availableToken"]);
                if let (Some(left), Some(quota)) = (left, util::number(&pack["totalToken"])) {
                    fuel_used += (quota - left).max(0.0);
                }
                if let Some(left) = left {
                    fuel_left += left;
                    fuel_count += 1;
                }
                if let Some(at) = expiry(&pack["expireTime"]) {
                    fuel_reset = Some(fuel_reset.map_or(at, |old: i64| old.min(at)));
                }
            }
        }
        Err(error) if web::is_expired(&error) => return Err(error),
        Err(error) if util::host_failure(&error) => return Err(error),
        Err(error) => warnings.push(util::redact_text(&format!("加油包暂未读取：{}", error.message), &[&cookie])),
    }

    let mut windows: Vec<Value> = Vec::new();
    let mut sources: Vec<Value> = Vec::new();
    let mut available = 0.0;
    if let Some(total) = total {
        let used = used.unwrap_or(0.0);
        let left = (total - used).max(0.0);
        windows.push(json!({
            "label": primary_label, "window": "tokens", "key": "tokens", "unit": "tokens",
            "amount": used, "remaining": left, "limit": total, "remainingPercent": percent(left, total),
            "resetsAt": null,
            "display": format!("剩余 {} / 共 {} Token（已用 {}）", tokens(left), tokens(total), tokens(used)),
        }));
        sources.push(json!({
            "id": "tokens", "provider": PROVIDER_ID, "label": primary_label, "unit": "tokens",
            "remaining": left, "total": total, "used": used,
        }));
        available += left;
    }
    if fuel_count > 0 {
        let reset = fuel_reset.filter(|at| *at > sdk::now());
        let when = reset.map(|at| format!("，最早 {} 到期", month_day(at))).unwrap_or_default();
        windows.push(json!({
            "label": "加油包", "window": "fuel", "key": "fuel", "unit": "tokens",
            "amount": fuel_used, "remaining": fuel_left, "limit": fuel_total,
            "remainingPercent": fuel_total.and_then(|total| percent(fuel_left, total)),
            "resetsAt": reset,
            "display": format!("剩余 {} Token（{} 个包{}）", tokens(fuel_left), fuel_count, when),
        }));
        sources.push(json!({
            "id": "fuel", "provider": PROVIDER_ID, "label": "加油包", "unit": "tokens",
            "remaining": fuel_left, "total": fuel_total, "used": fuel_used,
        }));
        available += fuel_left;
    }
    if windows.is_empty() {
        return Err(Error::http(502, "LongCat 未返回可用额度读数，未当成零额度"));
    }
    account::unchanged(&record)?;

    let user_name = web::display_name(&user);
    let mut result = json!({
        "provider": PROVIDER_ID, "unit": "tokens", "windows": windows,
        "available": available.round() as i64, "quotaSources": sources, "warnings": warnings,
        "subscription": { "planName": "LongCat", "status": "active" },
    });
    if !user_name.is_empty() {
        result["user"] = json!(user_name);
    }
    Ok(result)
}
