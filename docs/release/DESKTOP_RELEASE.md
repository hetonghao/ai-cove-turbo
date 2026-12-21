# AI Cove Turbo 桌面发布

## 构建平台

`.github/workflows/desktop-release.yml` 使用以下原生运行器。

- `macos-15`：macOS arm64
- `windows-latest`：Windows x64

两个平台分别并行执行检查测试和签名打包。每项任务在恢复 Rust 缓存前校验应用版本和标签。四项全部成功后，Ubuntu 汇总任务合并并校验 `latest.json`，上传 `ai-cove-turbo-downloads` 并发布 GitHub Release。Windows 的 NSIS 安装器和 updater 共用 `.exe` 及其 `.exe.sig`。

`main` 的 `rust-cache.yml` 在依赖、工具链或缓存配置变化时预热，支持手动补齐。只改应用版本时跳过编译。macOS 发布依赖使用同一 Tauri CLI 的 `--no-bundle` 编译，按正式目标系统版本构建，不签名。保存缓存前按对应构建模式清除应用自身产物。标签任务只读缓存，缺失时从头编译。

## 签名 Secrets

工作流只读取以下 GitHub Actions Secrets，不生成、不写入仓库：

- `AI_COVE_TURBO_TAURI_SIGNING_PRIVATE_KEY`
- `AI_COVE_TURBO_TAURI_SIGNING_PRIVATE_KEY_PASSWORD`

并读取以下 GitHub Actions Repository Variable：

- `AI_COVE_TURBO_TAURI_SIGNING_PUBLIC_KEY`

仓库管理员在 GitHub Secrets 中配置私钥，在 Repository Variable 中配置公钥。打包步骤通过 `--config tauri-release-config.json` 注入公钥并启用更新包。本地开发构建不要求私钥，未注入公钥时显示“未配置”。

## 正式下载地址

合并后的 updater manifest 使用：

```text
https://ai-cove.com/downloads/turbo/latest.json
```

平台脚本将清单内的 updater URL 改为 `versions/<版本>/<更新包>`。官网安装包使用固定文件名和 `?channel=stable`。Node1 先上传版本文件和签名，再更新稳定别名，最后写入版本清单和根清单。

## 正式发版

用户指定 `VERSION`（例如 `v2.4.1`）后，在 AI Cove 平台根目录执行一条命令。

```bash
./deploy/release-all.sh turbo-publish start "$VERSION" --wait
```

干净 `main` 上的全部本地提交自动随版推送，无需逐笔评估。未提交改动先列清单，仅暂存已授权内容，核对 `turbo-publish plan "$VERSION"` 后在启动命令追加 `--approve <确认码>`。版本、提交或待提交内容变化会使确认码失效。脚本在隔离目录运行版本检查和前端测试，通过后生成版本提交，原子推送 `main` 与新标签。只使用匹配该标签和提交的官方签名产物。

断线后运行 `./deploy/release-all.sh turbo-publish status --wait` 接回进度。故障排除后用 `./deploy/release-all.sh turbo-publish resume --wait` 续发。`cache_mismatch` 表示全部文件内容和类型通过、缓存头未通过严格验收，禁止因此重复上传。完整说明见平台的 `deploy/docs/OPS_MANUAL.md`。

## 当前客户端接入状态

- `src-tauri/tauri.conf.json` 已配置正式 updater endpoint、平台图标和安装目标。
- `tauri-plugin-updater` 已注册，前端可检查、下载并安装签名更新；未注入独立公钥的本地构建会明确显示“未配置”。
- 发布版本须在 `package.json`、`package-lock.json`、`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock`、`src-tauri/tauri.conf.json` 和 `src/index.html` 一致。
- 私钥和对应公钥不能为空；签名私钥有密码时必须提供对应 Secret。macOS 构建另用临时签名身份 `-`，并运行 `codesign --verify --deep --strict`。

## WebSocket 发布验证

普通测试使用本地模拟上游验证 Upgrade、标准透明 `permessage-deflate` 头透传、私有 `ai-cove-zstd.v1` 双向 text/binary、固定跨语言解码向量、私有握手剥离 Extensions、拒绝私有能力后的透明重连、连接关闭、禁用与 HTTP zstd 回退。具备 AI Cove 凭证且服务端私有协议已部署时再显式运行线上门禁：

```bash
cargo test --manifest-path src-tauri/Cargo.toml \
  live_ai_cove_websocket_handshake_passes_through_turbo -- --ignored

cargo test --manifest-path src-tauri/Cargo.toml \
  live_codex_request_uses_turbo_websocket -- --ignored
```

两个线上测试都使用隔离配置或环境变量，不应修改用户真实的 `~/.codex/config.toml`。此前标准 WebSocket 门禁已通过，脱敏记录见 `docs/verification/2026-08-03-websocket-live.md`；该记录早于私有 zstd 实现，不能作为公网腿 zstd 已生效的证据。

私有模式下，Codex→Turbo 回环握手不接受 `permessage-deflate`，Turbo→AI Cove 只提出 `ai-cove-zstd.v1` 且不提出 Extensions；只有服务端未接受该 subprotocol 时，Turbo 才重连标准透明 WS 并恢复 Codex 原始 `permessage-deflate` 头。发布前必须以 `websocketZstdVerified=true`、公网发送字节指标和服务端聚合字节共同证明真实 zstd 已发生；不新增第三个用户开关。
