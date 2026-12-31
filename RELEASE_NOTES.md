## 核心更新

1. 修复：区分 HTTP `403` 额度超限（`quota_limited` / `quota_exhausted`）与真实鉴权失效（`token_expired` / `login_required`），避免额度耗尽误触发掉线告警。
2. 修复：在 `chat.rs` 中新增有界 `SseTracker`，仅在已见非空 `finish_reason`、无错误帧且确实缺 `data: [DONE]` 时于 EOF 安全补发终态帧；对真实中断或错误流绝不伪造成功终态。

## 其他更新

1. 修复：保留非 JSON 上游错误响应原文，避免网关丢失排障信息。
2. 更新：单测覆盖扩展至 12 项；清单与中英文 README 版本同步。
3. 版本：0.1.2 → 0.1.3
