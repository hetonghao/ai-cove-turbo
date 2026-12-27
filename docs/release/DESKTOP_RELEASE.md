# AI Cove Turbo 桌面发布

## 构建平台

`.github/workflows/desktop-release.yml` 使用以下原生运行器。

- `macos-15`：macOS arm64
- `windows-latest`：Windows x64

两个平台分别并行执行检查测试和签名打包。每项任务在恢复 Rust 缓存前校验应用版本和标签。四项全部成功后，Ubuntu 汇总任务合并并校验 `latest.json`，上传 `ai-cove-turbo-downloads` 并发布 GitHub Release。Windows 的 NSIS 安装器和 updater 共用 `.exe` 及其 `.exe.sig`。

`main` 的 `rust-cache.yml` 在依赖、工具链或缓存配置变化时预热，支持手动补齐。只改应用版本时跳过编译。macOS 发布依赖使用同一 Tauri CLI 的 `--no-bundle` 编译，按正式目标系统版本构建，不签名。保存缓存前按对应构建模式清除应用自身产物。标签任务只读缓存，缺失时从头编译。

## 多智能体接入验证

[操作说明与当前证据范围](../specs/turbo-agent-routing.md)区分应用配置、CLI 出站和公网增强。两个系统分别记录平台、Git 提交、凭据库授权、拒绝授权、文件恢复及回滚。安装标识保持 `com.aicove.turbo`。macOS 的 CLI 结果只能用于对应平台。

在独立的 Turbo 检出目录中使用 Node 22 和任务专属 Rust 构建目录。保持现有实例、用户配置和正式发布通道不变。`E` 指向仓库外的验收目录，浏览器脚本临时占用 `127.0.0.1:41738`，端口冲突时停止。

```sh
export CARGO_TARGET_DIR="$(mktemp -d /tmp/ai-cove-turbo-target-qa.XXXXXXXX)"
export E="$(mktemp -d /tmp/ai-cove-turbo-evidence.XXXXXXXX)"
npm ci
npm run check
npm test
node scripts/check-cc-switch.mjs --verify-upstream
npx playwright install chromium
node scripts/agent-ui-qa.mjs assignment
node scripts/agent-ui-qa.mjs conflict
node scripts/agent-ui-qa.mjs shell
node scripts/agent-ui-qa.mjs setup
node scripts/agent-ui-qa.mjs modes
node scripts/agent-ui-qa.mjs states
node scripts/agent-ui-qa.mjs batch
node scripts/agent-ui-qa.mjs references
node scripts/agent-ui-qa.mjs shell-conflict
node scripts/agent-client-qa.mjs isolation-faults
npm run desktop:build -- --no-bundle
```

以下真实 CLI 场景适用于提供 `sandbox-exec` 的 macOS arm64。将对应版本 Codex CLI、Pi 的绝对路径分别放入 `TURBO_QA_CODEX`、`TURBO_QA_PI`，默认读取 `/opt/homebrew/bin/codex` 和 `/opt/homebrew/bin/pi`。其他 CLI 仅安装到该任务的临时目录。模拟上游使用假密钥，子进程使用临时主目录并只允许回环连接。Gemini 测试仅信任本次创建的空测试目录。

```sh
npm install --prefix "$CARGO_TARGET_DIR/clients" --ignore-scripts --no-audit --no-fund --save-exact \
  opencode-darwin-arm64@1.19.6 @opencode/cli-darwin-arm64@2.6.7 \
  @anthropic-ai/claude-code-darwin-arm64@2.1.358 @google/gemini-cli@0.74.1
node scripts/agent-client-qa.mjs native-matrix
TURBO_QA_EVIDENCE="$E" node --test tests/agent-support-docs.test.mjs
```

最后一项按 `tests/agent-support-docs.test.mjs` 记录的 macOS arm64 客户端入口文件 SHA-256 逐条核验。更新客户端时先独立计算受测文件摘要，再更新版本和测试常量。最后一项需在已提交且干净的当前版本上运行，核对两版 OpenCode 和其他客户端的哈希、版本、角色、工具回合、协议和出站路径。证据保存在 `$E/22-native` 与 `$E/opencode-v2/22-native`。确认构建、测试和文件占用已结束后，清理本次任务的 `CARGO_TARGET_DIR`。未覆盖的系统或真实服务保持未验证标记。

### 升级自动接管

使用同一组隔离客户端，先在临时主目录生成含假密钥的 AI Cove 直连配置，再启动接管。所有待测地址都已指向回环代理后，才启动受沙箱保护的 CLI。独立保存两种运行方式的证据。

```sh
TURBO_QA_UPGRADE=1 E="$E/upgrade" node scripts/agent-client-qa.mjs native-matrix
TURBO_QA_UPGRADE=1 E="$E/upgrade" node scripts/agent-client-qa.mjs local-agents
```

`inspect_local_cove_models` 是可选的只读检查，仅读取 `TURBO_INVENTORY_HOME` 下可见应用的连接与模型摘要。登录相关标记仅反映客户端配置，无法确认登录会话。测试不初始化真实桌面进程或写入凭据库。

升级模式下的 MiniMax Code 样本在模型参数中使用 YAML 锚点与别名。测试检查接管后的三种端点请求和退出后保留的引用。浏览器的 `states` 场景使用桌面窗口的默认和最小尺寸，检查长模型名、空候选清单、仅检测的 Antigravity 及保存提示。

### 本机智能体补充验证

核对 CC Switch 是否仍为最新稳定版时，使用 `node scripts/check-cc-switch.mjs --latest-stable --verify-upstream`。联网核验会检查官方发布记录、来源文件摘要和图标字节。常规测试使用随代码保存的清单。升级上游时，先检查新版本的应用、文件格式和锁规则，再更新来源摘要与回归样本。

开发机上已有 MiniMax Code、DeepSeek Harness 和 Antigravity CLI 时，使用 `node scripts/agent-client-qa.mjs local-agents`。可通过 `TURBO_QA_MCODE`、`TURBO_QA_DSH`、`TURBO_QA_AGY` 指定可执行文件。测试使用临时目录、假密钥与回环模拟上游。MiniMax 运行官方供应商测试，其他两款运行一次性对话。结果位于 `$E/clients/22-native` 和 `$E/agy-gemini/22-native`。`TURBO_QA_AGY_MODEL` 可指定要复查的 Gemini 模型，默认 `gemini-4-argon`。

要核对本机安装检测，运行 `TURBO_INVENTORY_HOME="$HOME" cargo test --locked --manifest-path src-tauri/Cargo.toml --lib inspect_local_inventory -- --ignored --nocapture`。该命令只输出应用 ID 与安装、配置、显示、报错状态。所有实际写入测试都使用临时目录。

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
