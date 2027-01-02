## 核心更新

1. 修复：非流式 `application/json` 响应回退时，将 `chat.completion`（`choices[].message`）转换为标准流式 `chat.completion.chunk`（`choices[].delta`，保留 `reasoning_content`、`tool_calls`、`finish_reason` 与 `usage`）后再补发 `data: [DONE]`。

## 其他更新

1. 更新：发布工作流增加 `cargo test --locked` 单测门禁，并新增 `whole_json_chunks` 单测。
2. 版本：0.1.4 → 0.1.5
