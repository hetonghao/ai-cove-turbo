# Turbo 多智能体接入与恢复

在「配置 → 模型候选」维护一份常用模型，为每个模型选择 API 端点。你可以把同一模型应用到多个智能体，也能只更新其中一个。删除候选会保留各智能体已采用的版本。

## 首次使用

1. 打开 Turbo，在「运行偏好」确认本地通道可用。通道只监听 `127.0.0.1:44175`。没有 Codex 也能使用其他智能体。端口被占用时先检查占用原因，再重试。Turbo 不会改用其他端口或结束占用进程。
2. 打开「上游」，为 AI Cove 设置密钥，或添加自有 HTTPS 上游。填写基址与认证方式。`https://relay.example/gateway/v1` 和 `https://relay.example/gateway` 会得到相同的基址。不要填完整的生成路径、查询参数、用户名或密钥。更换地址或认证方式需要新建上游。
3. 打开「模型候选」，可手动添加，也可从所选上游获取列表后勾选加入。候选里的模型就是你的清单。刷新发现结果不会增删候选。只知道模型 ID 时可以把上游和端点留待稍后选择。相同 ID 在不同上游分别保存。
4. 选择同一上游的一个或多个候选，点击「应用到智能体」。也可从「智能体 → 选择模型」开始。为每个目标独立选择默认模型、角色或端点覆盖。Pi 和 OpenCode 可以仅增加可选项。不同上游分批应用。
5. 「预览变更」会列出各目标的配置路径、受管字段、模型增减、默认项、角色及实际出站地址。不兼容项会说明原因。未声明或和目录提示不同的协议要单独勾选。点击「确认应用」才会写入。某一项失败时，可以只重新预览该项。
6. 重新加载相应客户端，发起一次你需要的请求。Turbo 不会为验证主动生成内容。智能体页按当前接入版本、模型和 API 统计近期成功请求。已写入的配置会先标为待验证。终端重载、角色归属和压缩效果都需要各自的证据。

只要配置示例时选「仅导出」。片段使用 `YOUR_API_KEY` 占位符。AI Cove 片段使用本地手工入口，其他上游片段直接指向所选 HTTPS 基址。请在目标工具中补齐凭据，只合并自己需要的字段。导出不创建绑定，不写入客户端，也不会自动撤销你手工合并的内容。

## 给同一上游的模型选不同接口

假设 `writer` 使用 Responses，`reviewer` 使用 Chat。把两项一起应用到 Pi 和 OpenCode，为 OpenCode 的 Plan 选择 `writer`、Build 选择 `reviewer`。要单独改用 Pi 的 Chat，在「智能体 → Pi → 调整 → 逐模型端点与移除设置」修改 `writer`，预览确认。OpenCode 和候选都保持原值。要更新候选本身，在清单里修改端点后重新应用给指定目标。

| API 端点 | 实际调用示例 | 约束 |
| --- | --- | --- |
| OpenAI Responses | `POST /v1/responses` | AI Cove 的 Codex 接入还可按偏好协商同路径 WebSocket |
| OpenAI Chat Completions | `POST /v1/chat/completions` | Pi 写入 `openai-completions`，OpenCode V1 使用独立供应商条目 |
| Anthropic Messages | `POST /v1/messages` | Claude Code 需要可用的 Claude 模型。计数请求单独处理 |
| Gemini Native | `POST /v1beta/models/gemini-2.5-flash:streamGenerateContent` | 非流式用 `:generateContent`。Pi 和 OpenCode 的基址需要带 `/v1beta` |

端点选择决定请求协议，HTTP 和 WebSocket 决定传输方式。切换传输不会改变模型端点。Turbo 不会替换模型、自动跨协议转换或换一家上游重发。自定义上游默认使用原生 HTTP 转发，AI Cove 专有压缩、图像处理和连接增强按实际能力使用。

## 实测范围

在 macOS arm64 使用真实 CLI 和 Turbo 的 Rust 配置、代理，分别对接回环模拟服务。每行表示实测成功的模型请求。上游是否开放了这个模型和接口取决于你的密钥与渠道权限。

| 客户端 | 实测版本 | 已验证端点 |
| --- | --- | --- |
| Codex CLI | 0.179.0 | Responses |
| Pi | 1.10.0 | Responses、Chat、Messages、Gemini |
| OpenCode V1 | 1.19.6 | Responses、Chat、Messages、Gemini |
| OpenCode V2 | 2.6.7 | Responses、Chat、Messages、Gemini |
| Claude Code | 2.1.358 | Messages |
| Gemini CLI | 0.74.1 | Gemini |

还验证了两版 OpenCode 的 Plan 和 Build，以及 Pi 在 Chat 请求里读取临时文件并返回工具结果。浏览器测试使用正式前端资源和模拟桌面命令。原生桌面进程与浏览器测试分开验收。

- Windows x64 的构建、系统存储和客户端回滚未验证。
- Codex Desktop 的加载和重启未验证。Codex CLI 这次使用 HTTP。
- 系统凭据库的真实写入和授权弹窗未验证。自动化测试使用隔离存储。
- 生产上游、真实计费请求和公网 WebSocket 压缩效果未验证。

## 每个智能体会修改什么

| 智能体 | 用户配置 | 应用范围 |
| --- | --- | --- |
| Codex | `~/.codex/config.toml` 与 `model-catalogs/ai_cove_turbo.json` | 单独的本地 Provider、模型目录和选定的默认项、审查或子智能体模型。保留原有 Provider、MCP 和登录。已有 profile 覆盖路由时先处理冲突 |
| OpenCode | `~/.config/opencode/opencode.json` 或 `opencode.jsonc` | V1 使用 `provider/agent` 并按协议拆分，V2 使用 `providers/agents` 和逐模型 `package`。可指定项目目录，项目文件仅写模型或角色偏好。两种配置混用时先选择对应版本 |
| Pi | `~/.pi/agent/models.json` 与 `settings.json` | 每个模型独立设置 `api` 和 `baseUrl`。只在明确选择默认项时写默认供应商和模型，保留 `auth.json` |
| Claude Code | `~/.claude/settings.json` | 只写指定的环境变量、主模型、选中别名和子智能体模型。每个所选模型都要分配用途。其他认证助手、现有代理或冲突的顶层模型会阻止应用 |
| Gemini CLI | `~/.gemini/.env` 与 `settings.json` | 选择一个默认模型并确认使用 API Key。保留原登录和其他设置。部分版本仅在可信工作区加载用户环境文件，Turbo 不会修改信任设置 |

路径以预览为准。受管配置识别客户端进程环境中提供的绝对路径覆盖，例如 `PI_CODING_AGENT_DIR`、`CODEX_HOME`、`CLAUDE_CONFIG_DIR`、`GEMINI_CLI_HOME`、`XDG_CONFIG_HOME` 和 `OPENCODE_CONFIG`。从图形界面启动的 Turbo 可能看不到终端里的环境变量。已有其他管理器、路径冲突或无法安全修改时，优先保留原配置并仅导出。

## 身份、故障与撤销

- 每个绑定使用自己的 `/t/{bindingId}` 前缀和随机本机令牌。真实上游密钥交给 macOS 钥匙串或 Windows 凭据管理器。Turbo 校验模型和端点，移除本机认证后再使用该上游的认证。不要把客户端的受管配置、令牌或恢复文件共享给他人。
- 原手工入口仍为 `http://127.0.0.1:44175/v1`，由调用方携带自己的上游认证。`GET /healthz` 只说明本地服务可用。受管入口的 `GET /v1/models` 只列出已分配模型。手工和旧版的记录单列，不能验证某个受管目标。
- 在「上游」更换或撤销密钥会使关联的本机令牌失效。更换后需重新预览并确认应用。删除自定义上游前，先移除它的候选并解除仍引用它的接入。正在执行的请求沿用原目标，续传只能在对应版本和模型中使用。
- 要移除一个已分配的模型，在对应智能体的「调整」中勾选移除，先解除默认项或角色引用。移除最后一个模型用「解除接入」。从候选清单移除不会替你执行这些操作。
- 预览之后外部修改会使提交失败。再次检测后查看冲突。Turbo 只恢复仍与自己写入值一致的字段。如果外部只替换地址或密钥，检查这两项属于同一账户后再重试，避免把旧凭据还原到新地址。配置文件损坏时先备份，恢复有效格式后再重试。其他接入可继续使用。
- 关闭窗口时继续运行。明确退出或安装更新前归还接管前的连接字段，保留 Turbo 内的接入记录。重启只恢复仍匹配的已授权目标。若恢复失败，处理对应提示后再退出。

## 升级与回滚

旧版已保存的模型目录在首次迁移时全量导入一次，隐藏项也保留。新安装的清单为空。原目录显隐、顺序、上下文和推理偏好留在「Codex 目录设置」。受管 Codex 使用单独的应用快照，解除该接入后可再次编辑原目录。旧上游覆盖缺少明确授权时暂停，需在「上游」重新绑定。旧目录损坏时保留原文件并显示修复提示。

回滚前逐个解除新接入，检查各客户端没有遗留的本机受管地址，再正常退出 Turbo。确认 Codex 原 Provider、目录与登录可用后再换回旧版。保留应用数据目录中的 `routing/`，其中有候选、上游引用、目标快照和待恢复记录。不要删除整个配置目录或用另一台机器的认证文件覆盖。

## 维护与复验

复用 [cc-switch 4.0.62](https://github.com/farion1231/cc-switch/tree/bca0bb63986be5d99b1de4229e5a1ae3f73fe8ba) 的保序补丁、JSONC 编辑、原生配置校验、协议映射与回归样本。授权和恢复逻辑按 Turbo 的应用边界适配。原始摘要、移植差异和测试映射见 [来源清单](../../third_party/cc-switch/sources.json)，MIT 正文见 [许可文件](../../third_party/cc-switch/LICENSE)。

日常运行 `npm run check` 和 `npm test`。维护者可按[桌面验证步骤](../release/DESKTOP_RELEASE.md)复跑真实客户端、浏览器、故障隔离和来源检查。
