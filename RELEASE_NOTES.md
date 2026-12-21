## 核心更新

1. 修复：`classify` RPC 改按宿主 `ErrorClass` 封闭四档契约（`quota_limited` / `token_expired` / `content_blocked` / `fatal`）返回，并补全 `message`、`upstream_code`、`reset_at` 字段。此前返回的 `quota` / `rate_limit` / `auth` / `transient` / `upstream` 无法被宿主解析，会导致上游错误原文丢失且额度/限流错误不触发账号冷却轮换。

## 其他更新

1. 修复：`detail()` 兼容纯字符串非 JSON 错误体与 `errorMsg` 字段；`error_code()` 补 `body["code"]` 兜底；`upstream_code()` 兼容 `upstreamCode` / `upstream_code` / 数字字符串 `code`；`reset_at()` 仅透传合法毫秒时间戳。
2. 修复：收紧额度关键词判定（避免 `403` 权限不足或参数不足被误判为额度错误），补齐内容策略拦截 `content_blocked` 判定与 `200` 流式错误帧鉴权/限流归类。
3. 更新：README 清单版本同步；新增 3 项错误分类与解析单测（共 5 项）。
4. 版本：0.1.1 → 0.1.2
