//! 额度：Token 包（主读数）+ 加油包（带到期）。读不到的字段不补零，两类都读不到就报错而不是显示零余额。
//!
//! 额度一律以 **k（千 Token）** 为单位：读数按 ÷1000 写进数值字段，单位串统一是
//! [`UNIT`]，展示串也带 `k` —— 不再用「万 / 亿」这种隐含量级词。换算只发生在输出层，
//! 剩余比例仍按上游给的原始 Token 算，单位变化不改变量级判断。

use agent2api_wasm_sdk::{self as sdk, json, Error, Result, Value};

use crate::{account, util, web, PROVIDER_ID};

const NO_COOKIE: &str = "未填写网页 Cookie，读不到额度：LongCat 的 API Key 查不了额度，请在账号里补上 longcat.chat 的登录 Cookie";

/// 额度单位：k（千 Token）。数值字段是 k 数，比如 1000 万 Token 报成 10000。
const UNIT: &str = "k Token";

/// Token 数 → k 数，保留两位小数（9 165 488 → 9165.49）。
fn kilo(value: f64) -> f64 {
    (value / 1000.0 * 100.0).round() / 100.0
}

/// Token 数 → 带 k 的展示串（9 165 488 → `9165.49k`），尾随零去掉。
fn ktext(value: f64) -> String {
    let text = format!("{:.2}", value / 1000.0);
    format!("{}k", text.trim_end_matches('0').trim_end_matches('.'))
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
            "provider": PROVIDER_ID, "unit": UNIT, "windows": [], "available": null,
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
            "label": primary_label, "window": "tokens", "key": "tokens", "unit": UNIT,
            "amount": kilo(used), "remaining": kilo(left), "limit": kilo(total),
            "remainingPercent": percent(left, total),
            "resetsAt": null,
            "display": format!("剩余 {} / 共 {} Token（已用 {}）", ktext(left), ktext(total), ktext(used)),
        }));
        sources.push(json!({
            "id": "tokens", "provider": PROVIDER_ID, "label": primary_label, "unit": UNIT,
            "remaining": kilo(left), "total": kilo(total), "used": kilo(used),
        }));
        available += left;
    }
    if fuel_count > 0 {
        let reset = fuel_reset.filter(|at| *at > sdk::now());
        let when = reset.map(|at| format!("，最早 {} 到期", month_day(at))).unwrap_or_default();
        windows.push(json!({
            "label": "加油包", "window": "fuel", "key": "fuel", "unit": UNIT,
            "amount": kilo(fuel_used), "remaining": kilo(fuel_left), "limit": fuel_total.map(kilo),
            "remainingPercent": fuel_total.and_then(|total| percent(fuel_left, total)),
            "resetsAt": reset,
            "display": format!("剩余 {} Token（{} 个包{}）", ktext(fuel_left), fuel_count, when),
        }));
        sources.push(json!({
            "id": "fuel", "provider": PROVIDER_ID, "label": "加油包", "unit": UNIT,
            "remaining": kilo(fuel_left), "total": fuel_total.map(kilo), "used": kilo(fuel_used),
        }));
        available += fuel_left;
    }
    if windows.is_empty() {
        return Err(Error::http(502, "LongCat 未返回可用额度读数，未当成零额度"));
    }
    account::unchanged(&record)?;

    let user_name = web::display_name(&user);
    let mut result = json!({
        "provider": PROVIDER_ID, "unit": UNIT, "windows": windows,
        "available": kilo(available), "quotaSources": sources, "warnings": warnings,
        "subscription": { "planName": "LongCat", "status": "active" },
    });
    if !user_name.is_empty() {
        result["user"] = json!(user_name);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::{kilo, ktext};

    #[test]
    fn kilo_reports_thousands_of_tokens() {
        assert_eq!(kilo(9_165_488.0), 9165.49);
        assert_eq!(kilo(10_000_000.0), 10_000.0);
        assert_eq!(kilo(834_512.0), 834.51);
        assert_eq!(kilo(0.0), 0.0);
    }

    #[test]
    fn ktext_says_k_explicitly() {
        assert_eq!(ktext(9_165_488.0), "9165.49k");
        assert_eq!(ktext(10_000_000.0), "10000k");
        assert_eq!(ktext(834_512.0), "834.51k");
        assert_eq!(ktext(500.0), "0.5k");
        assert_eq!(ktext(0.0), "0k");
    }
}
