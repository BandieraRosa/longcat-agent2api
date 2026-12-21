# LongCat for Agent2API

An independent **WASM provider plugin** that connects Meituan LongCat to Agent2API. It provides OpenAI-compatible chat forwarding, online model discovery, and optional web-session usage snapshots (reported in k units).

## Features

- **API Key accounts** with declarative login forms.
- **OpenAI-compatible chat** through `/openai/v1/chat/completions`, including SSE streaming and non-stream responses.
- **Online model catalog** via `/openai/v1/models`.
- **Optional quota snapshots** for the active Token pack and fuel packages, including available capacity, usage, and expiry information.
- **Quota in k units**: readings are always in k (thousands of tokens) — numeric fields are divided by 1000, the unit label is `k Token`, and display strings carry the suffix too (`9165.49k / 10000k Token`). No 万/亿 magnitude words. Remaining percentages still use the raw upstream token counts.
- **Separate credential scopes**: the API Key is sent only to `api.longcat.chat`; the optional web Cookie is used only for LongCat's web usage endpoints.
- **Bounded responses, error classification, and credential redaction** using the Agent2API WASM SDK.
- **No executable web UI**, WASI, native subprocesses, host filesystem access, or automatic credential discovery.

## Install

### From GitHub (recommended)

In Agent2API, open **Plugins → More actions → Install sandbox plugin from GitHub repository**, then enter:

```text
BandieraRosa/longcat-agent2api
```

Alternatively, download `longcat-agent2api-<version>-wasm32-unknown-unknown.zip` from [Releases](https://github.com/BandieraRosa/longcat-agent2api/releases) and use **Plugins → More actions → Install from file**.

This repository has the `agent2api-plugin` topic and the root manifests required by the community indexer. Inclusion depends on the indexer's validation and refresh schedule; it is not an immediate or official endorsement.

### Add an account

1. Create an API Key on the [LongCat platform](https://longcat.chat/platform).
2. Add a LongCat account in Agent2API and paste the API Key. It remains in the account's encrypted secret data, not in public account views.
3. Optionally, sign in to `longcat.chat` in your browser and paste the contents of a request's `Cookie` header to enable quota snapshots.

The optional Cookie is used only for usage queries. Expiry or failure of web usage queries does not prevent chat requests. Without a Cookie, the plugin reports that no web usage reading is configured rather than treating the balance as zero.

API Keys and Cookies must never be posted to this repository, issues, pull requests, or public logs.

## Capabilities and limits

- The chat request body is forwarded to LongCat's OpenAI-compatible endpoint. Supported tools, reasoning, image input, and model behavior ultimately depend on the selected upstream model.
- The plugin does not implement automatic token renewal, daily check-in, claim rewards, image generation, or image editing.
- The quota views are snapshots of web APIs and are not an official billing statement.
- `wasm.json` intentionally declares `"verified": false`. Installation, successful compilation, and local use are not a claim of comprehensive acceptance testing.
- This is an independent community package. It is not endorsed by Meituan or the Agent2API maintainers, and it is not signed with the official Agent2API signing key.
- LongCat names and logos remain the property of their respective owners.

## Build

Requires a current Rust toolchain. The SDK is fetched from the official Agent2Providers repository as declared in `Cargo.toml` and `Cargo.lock`.

```bash
rustup target add wasm32-unknown-unknown
cargo build --locked --release --target wasm32-unknown-unknown
```

The compiled module is `target/wasm32-unknown-unknown/release/longcat_agent2api.wasm`. A distribution ZIP contains `pack.json`, `wasm.json`, `longcat.wasm`, `assets/`, `licenses/`, and the license notices at its root.

Tags matching `v*` run the [release workflow](.github/workflows/wasm-release.yml), build the same target, and publish the ZIP and SHA-256 file to a GitHub Release.

## Manifest

- Package ID: `longcat-agent2api`
- Provider ID: `longcat`
- Package version: `0.1.2`
- ABI: `1`
- Network allowlist: `https://api.longcat.chat`, `https://longcat.chat`, and `https://www.longcat.chat`

## License and attribution

The plugin is distributed under **AGPL-3.0-only**, consistent with `Cargo.toml`. See [LICENSE](LICENSE), [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md), and [licenses/](licenses/).

[简体中文](README.zh-CN.md)
