# LongCat for Agent2API

独立 **WASM 提供商插件**，将美团 LongCat 接入 Agent2API，支持 OpenAI 兼容对话、在线模型目录，以及可选的网页登录额度快照（以 k 为单位）。

## 功能

- **API Key 账号**：使用声明式登录表单。
- **OpenAI 兼容对话**：通过 `/openai/v1/chat/completions` 转发，支持 SSE 流式及非流式响应。
- **在线模型目录**：通过 `/openai/v1/models` 拉取。
- **可选额度快照**：当前生效 Token 包与加油包的剩余额度、已用量及到期信息。
- **额度以 k 为单位**：读数一律按 k（千 Token）给出 —— 数值字段按 ÷1000 写入、单位串是 `k Token`、展示串也带 k（`剩余 9165.49k / 共 10000k Token`），不再用「万 / 亿」这类隐含量级词。剩余比例仍按上游原始 Token 计算。
- **凭据分域**：API Key 仅发送到 `api.longcat.chat`；可选网页 Cookie 仅用于 LongCat 网页额度接口。
- **限制响应大小、错误分类与凭据脱敏**：全部使用 Agent2API WASM SDK。
- **不携带可执行网页**，不使用 WASI、本机进程、宿主文件系统或隐式本机凭据读取。

## 安装

### 从 GitHub 安装（推荐）

打开 Agent2API 的「插件 → 更多操作 → 从 GitHub 仓库安装沙箱插件」，输入：

```text
BandieraRosa/longcat-agent2api
```

也可从 [Releases](https://github.com/BandieraRosa/longcat-agent2api/releases) 下载 `longcat-agent2api-<版本>-wasm32-unknown-unknown.zip`，使用「插件 → 更多操作 → 从文件安装」。

本仓库具有 `agent2api-plugin` Topic，根目录包含社区巡检所需的清单文件。能否上架及何时上架取决于巡检校验和刷新周期，不代表立即或官方收录。

### 添加账号

1. 在 [LongCat 平台](https://longcat.chat/platform) 创建 API Key。
2. 在 Agent2API 中添加 LongCat 账号并粘贴 API Key。Key 保存在账号的加密 secret 数据中，不进入公开账号视图。
3. 如需额度查询，在浏览器登录 `longcat.chat`，复制某个请求中 `Cookie` 请求头的内容，填入可选项。

Cookie 只用于额度查询。Cookie 失效或网页额度查询失败不会阻断对话。未填写 Cookie 时，插件会说明未配置网页额度读数，**不会把余额当作 0**。

不得把 API Key 或 Cookie 提交到本仓库、Issue、PR 或公开日志。

## 能力与限制

- 对话请求体转发至 LongCat OpenAI 兼容接口。工具调用、思考、图片输入及实际回答行为取决于所选上游模型。
- 插件不实现自动续期、每日签到、活动领取、生图或图片编辑。
- 额度快照来自网页接口，不是官方账单或结算证明。
- `wasm.json` 明确保留 `"verified": false`。能够安装、编译成功及本机使用不等于通过完整验收。
- 本包是独立社区插件，不代表美团或 Agent2API 官方，未使用 Agent2API 官方签名密钥。
- LongCat 的名称和商标归各自权利人所有。

## 从源码构建

需要当前 Rust 工具链。SDK 按 `Cargo.toml` 与 `Cargo.lock` 从官方 Agent2Providers 仓库获取。

```bash
rustup target add wasm32-unknown-unknown
cargo build --locked --release --target wasm32-unknown-unknown
```

编译模块位于 `target/wasm32-unknown-unknown/release/longcat_agent2api.wasm`。标准发行 ZIP 的根目录包含 `pack.json`、`wasm.json`、`longcat.wasm`、`assets/`、`licenses/` 和许可声明。

推送 `v*` 标签时，[发布工作流](.github/workflows/wasm-release.yml) 会构建相同目标并向 GitHub Release 上传 ZIP 与 SHA-256 文件。

## 清单

- 包 ID：`longcat-agent2api`
- Provider ID：`longcat`
- 包版本：`0.1.2`
- ABI：`1`
- 网络白名单：`https://api.longcat.chat`、`https://longcat.chat`、`https://www.longcat.chat`

## 许可证与第三方声明

本插件按 **AGPL-3.0-only** 分发，与 `Cargo.toml` 一致。详见 [LICENSE](LICENSE)、[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) 与 [licenses/](licenses/)。

[English](README.md)
