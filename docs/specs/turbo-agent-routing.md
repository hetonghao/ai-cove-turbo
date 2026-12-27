# Turbo 多智能体接入与恢复

在「配置 → 模型候选」维护一份常用模型，为每个模型选择 API 端点。你可以把同一模型应用到多个智能体，也能只更新其中一个。删除候选会保留各智能体已采用的版本。

## 首次使用

1. Turbo 先启动本机通道 `http://127.0.0.1:44175`。没有配置 AI Cove 时，首次设置页可保存全局密钥并选择模型，也可选「先用原生直连」。跳过后可以随时从「运行偏好」的钥匙按钮继续设置。
2. 在「智能体 → 管理智能体」勾选常用客户端。首次启动只读参考 CC Switch 的应用选择、顺序和配置目录。没有有效选择时提供全部 19 款。Turbo 单独保存 `routing/visible-apps.json`，不修改 CC Switch 的设置或数据库。
3. 在「模型候选」手动添加模型，或用全局密钥或一把专属密钥从 AI Cove 获取可用列表。勾选哪些就加入哪些。模型 ID 相同的已有候选保留原设置。拖动把手排序，在「编辑」里选择 API 端点、输入类型、上下文和思考强度。新建或未声明输入类型时，默认勾选文本和图片。支持音频的模型可以再勾选音频。已有类型会保留，至少选一项。没有明确窗口时可留空。
4. 选择「应用到智能体」，勾选模型，再选智能体。也能从「智能体 → 管理 → 可选模型」开始。在「预览变更」中核对文件、协议、默认项、角色和模型差异，勾选并确认应用。OpenCode 缺少现有配置时需选择 V1 或 V2。只要示例时点击「仅导出」，片段使用本机地址和 `YOUR_API_KEY` 占位符。
5. 按提示重新加载客户端。实际使用后，已分配模型的验证计数按本次配置版本、模型和端点更新。配置写入后、收到首个匹配请求前显示待验证。Turbo 不会为验证主动生成内容。

## 已配置的智能体

启动、重新检测或保存显示选择时，Turbo 会在已选择的智能体里查找 AI Cove 地址。它识别 `api.ai-cove.com`、`long-api.ai-cove.com`、`ai-cove.com` 的 HTTPS API 路径和当前 Turbo 回环端口。仅名称相同、其他代理、无效配置和关闭的网关不会触发接管。在同一文件中，其他服务的配置保持原样。普通状态刷新只读。

- **Turbo 接管** 会把检测到的 AI Cove 请求转到本机通道，保留客户端的模型、角色和默认选择。Pi 和 OpenCode V2 的逐模型地址也会处理。Codex 沿用已有通道和模型目录。DeepSeek Harness 的 Web 和 Desktop 共用目录时只处理一次。
- **原生直连** 让智能体沿用自己的设置。未检测到 AI Cove 的智能体默认选择这个模式。列表中的「已检测到配置」表明 Turbo 读到了本机设置。Turbo 无法据此判断用户是否已登录、密钥是否有效或请求是否成功。
- **Antigravity** 处于原生直连时只显示检测结果。此时密钥和模型由客户端管理，Turbo 不提供密钥或模型分配入口，也不会读取 Google 登录凭据。已启用并接管的 AI Cove 网关可以在管理表单中调整。
- 点击智能体右侧的「管理」。**已配置** 按模型 ID 合并客户端原有的 AI Cove 模型和 Turbo 写入的模型。默认模型带有「默认」标记。展开「配置来源与位置」可查看原始档案和端点。尚未加入候选的模型可逐个或批量加入，同一模型有多个协议时请核对端点。仅保存在 CC Switch 数据库且尚未应用到客户端的卡片不会被读取。
- **可选模型** 只显示当前智能体尚未配置和勾选的候选。勾选后模型移入**本次已选**，取消勾选会放回原位。点击「下一步」预览，再确认应用。不同智能体可使用同一候选。要将候选的新参数应用给已有模型，可以从「模型候选 → 应用到智能体」重新分配。
- 模型列表默认按候选顺序排列。未在候选中的已配置模型按原有相对顺序排在后面。拖动候选会更新 Turbo 内的显示顺序，确认应用后才会更新目标配置。按协议分组的客户端在各组内保持候选顺序。Antigravity 的 Gemini 网关保留默认模型优先的规则。
- 在 Codex 的「管理」表单里首次向旧版目录添加模型，会保留原来启用的模型和默认项。在「智能体 → Codex → 管理 → 调整」展开目标设置，可为 Codex 单独调整顺序、显示和上下文。手动顺序优先。原有全局窗口冲突和目录差异在「Codex 配置维护」处理。
- 取消勾选智能体只隐藏入口，已有接管仍然生效。「解除接入」移除指定的手动分配。要同时停止自动接管和手动分配，请在管理表单中点击「原生直连」并确认。手动填过旧版 Turbo 本机地址的应用将改回 AI Cove 的 HTTPS 地址。下次启动仍会遵守直连选择。

### MiniMax Code 显示「接管未完成」时

MiniMax Code 即使从未登录，也可能已有 AI Cove 的供应商和模型配置。Turbo 只按已确认的 AI Cove 地址接管。普通连接字段可单独更新，模型参数里的 YAML 锚点、引用和注释会保留。

如果连接设置本身用了共享引用，Turbo 会保留原文件。点击「查看处理方式」后，可按需选择以下操作。

- **保留原配置** 会记住选择。以后启动和重新检测都会跳过自动接管，随时可从「管理」重新开启。
- **仅导出** 用已经识别的模型及协议生成配置片段，无需先加入候选。先备份文件，把片段中的供应商合并到现有 `custom_provider` 下，再用自己的 AI Cove 密钥替换 `YOUR_API_KEY`。重新加载客户端后选择对应模型。导出不改写文件。如果模型端点缺失或冲突，可在「模型候选」确认端点后，从「应用到智能体」中选择「仅导出」。
- **重试接管** 适合已经调整过文件的情况。可展开「技术详情」复制配置路径。在 MiniMax Code 里将要修改的连接设置改为独立的 `options` 块，再返回 Turbo 重试。如果文件本身无法读取，请先修复格式，再选择「重新检测」。

## 密钥

通过「运行偏好」设置全局密钥。通过智能体管理表单的钥匙按钮设置该应用的专属密钥，也可改用全局密钥。原生直连时，保存密钥不会改写登录。新分配模型优先使用专属密钥，其次使用全局密钥。

首次发现已有 AI Cove 配置时，Turbo 尝试把可明确归属的 API 密钥迁入该智能体的系统凭据库条目。它只处理客户端明确引用的已有密钥，不会把某个智能体的密钥自动共享给其他智能体。遇到多把不同的密钥或外部命令引用时，原配置继续使用客户端自己的认证。Turbo 不执行取密钥命令。用户明确设置过密钥或选择改用全局密钥后，自动识别不会覆盖该选择。

## 给不同模型选择接口

假设 `writer` 使用 Responses，`reviewer` 使用 Chat。把两项一起应用到 Pi 和 OpenCode，为 OpenCode 的 Plan 选择 `writer`、Build 选择 `reviewer`。要单独改用 Pi 的 Chat，在「智能体 → Pi → 管理 → 调整 → 逐模型端点与移除设置」修改 `writer`，预览确认。OpenCode 和候选都保持原值。要更新候选本身，在该行点「编辑」修改端点，保存后重新应用给指定目标。

| API 端点 | 实际调用示例 | 约束 |
| --- | --- | --- |
| OpenAI Responses | `POST /v1/responses` | AI Cove 的 Codex 接入还可按偏好协商同路径 WebSocket |
| OpenAI Chat Completions | `POST /v1/chat/completions` | Pi 写入 `openai-completions`，OpenCode V1 使用独立供应商条目 |
| Anthropic Messages | `POST /v1/messages` | Claude Code 需要可用的 Claude 模型。计数请求单独处理 |
| Gemini Native | `POST /v1beta/models/gemini-2.5-flash:streamGenerateContent` | 非流式用 `:generateContent`。Pi 和 OpenCode 的基址需要带 `/v1beta` |

端点选择决定请求协议，HTTP 和 WebSocket 决定传输方式。切换传输不会改变模型端点。Turbo 不会替换模型、自动跨协议转换或换一家上游重发。AI Cove 的压缩、图像处理和连接增强按实际能力使用。

## 查看压缩和请求结果

「模型候选」显示当前传输偏好。打开「压缩模式」后，以上四种端点都可使用「压缩 HTTP」。Turbo 对尚未编码、请求体至少 1,024 字节的 JSON POST 请求尝试 zstd 压缩，仅在体积变小时发送压缩结果。支持 WebSocket 的 Responses 模型可显示「WS 可用」。

「实时」侧栏的「常规 HTTP」汇总直接发送及按策略或能力选择 HTTP 的请求。每条记录的「传输方式」显示实际传输结果。附图变小也能节省流量，只有请求体经过压缩才会显示「压缩 HTTP」。

- 模型前的图标表示发起请求的智能体。悬停或用键盘聚焦模型可查看名称。Turbo 优先读取接入目标，旧版 Codex 通道可通过客户端标记识别。无法确定来源时显示通用图标。仅有客户端标记的记录不会用于验证手动分配。
- Pi 等客户端可能在读到流式响应的结束事件后立即停止读取。Turbo 已确认协议完成时保留上游成功状态。中途断开仍记为 499，上游返回的错误保留原状态码。
- 旧版部分 499 记录缺少判断完成状态的依据，显示「结果未确认」。原始记录和历史统计保持不变。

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

## 新增客户端实测

在 macOS arm64 的临时主目录中，使用真实程序、假密钥和本机模拟上游。配置检查覆盖全部 19 款应用的 47 个兼容组合，另有 29 个不兼容组合会在预览时拒绝。配置检查会生成、写入、重载绑定并撤销文件。这项检查无法证明真实客户端或生产上游支持某个模型。

| 客户端 | 方式 | 实测成功的协议 |
| --- | --- | --- |
| MiniMax Code 0.9.2 | `mcode provider test` 确认供应商可用，并核对代理收到的请求。完整 `exec` 对话需要登录，未验证 | Responses、Chat、Messages |
| DeepSeek Harness 0.3.0-rc.5 | Headless 加载已应用的供应商，在临时会话中选择模型并完成对话 | Responses、Chat、Messages |
| Antigravity CLI 1.6.4 | 通过原生网关完成对话，确认退出后保留客户端添加的插件配置 | Chat、Gemini Native |

Antigravity 的 Gemini 测试中，`gemini-4-argon` 成功。`gemini-2.5-flash` 在客户端启动会话时超时，未到达生成端点。选择该组合会收到提示，Turbo 不会擅自换模。其余 11 款新增应用尚未使用真实客户端验证。

## 每个智能体会修改什么

| 智能体 | 用户配置 | 应用范围 |
| --- | --- | --- |
| Codex | `~/.codex/config.toml` 与 `model-catalogs/ai_cove_turbo.json` | 单独的本地 Provider、模型目录和选定的默认项、审查或子智能体模型。保留原有 Provider、MCP 和登录。已有 profile 覆盖路由时先处理冲突 |
| OpenCode | `~/.config/opencode/opencode.json` 或 `opencode.jsonc` | V1 使用 `provider/agent` 并按协议拆分，V2 使用 `providers/agents` 和逐模型 `package`。可指定项目目录，项目文件仅写模型或角色偏好。两种配置混用时先选择对应版本 |
| Pi | `~/.pi/agent/models.json` 与 `settings.json` | 每个模型独立设置 `api` 和 `baseUrl`。只在明确选择默认项时写默认供应商和模型，保留 `auth.json` |
| Claude Code | `~/.claude/settings.json` | 只写指定的环境变量、主模型、选中别名和子智能体模型。每个所选模型都要分配用途。其他认证助手、现有代理或冲突的顶层模型会阻止应用 |
| Gemini CLI | `~/.gemini/.env` 与 `settings.json` | 选择一个默认模型并确认使用 API Key。保留原登录和其他设置。部分版本仅在可信工作区加载用户环境文件，Turbo 不会修改信任设置 |
| Claude Desktop | macOS 的 `~/Library/Application Support/Claude` 与 `Claude-3p`，Windows 的本地 Claude 配置目录 | Messages。新建 Turbo 网关档案并设置部署模式和当前档案，保留其他条目。使用受支持的 Claude 模型 ID，重启应用后生效 |
| Grok Build | `~/.grok/config.toml` | Responses。每个模型使用独立配置表，明确指定默认模型 |
| OpenClaw | `~/.openclaw/openclaw.json` | 四种协议。写入 `models.providers` 并保留原有注释和其他供应商。可指定默认模型 |
| Hermes | `~/.hermes/config.yaml` | Responses、Chat、Messages。写入 `custom_providers`，保留原生 `providers` 和其他配置段 |
| MiniMax Code | `~/.minimax/config.yaml` | Responses、Chat、Messages。按协议向 `custom_provider` 追加供应商，默认模型由客户端选择 |
| Kimi Code | `~/.kimi-code/config.toml` | 四种协议。追加供应商和带供应商前缀的模型。缺少上下文窗口时沿用 CC Switch 的 131072，支持指定默认项 |
| DeepSeek Harness | `~/.dsh/profiles/` 中的 `cordis.patch.yml` 和 `~/.dsh/.credentials.yaml` | Responses、Chat、Messages。Web 与 Desktop 共用供应商，已有的 Headless 与 ACP 同步更新。凭据引用只指向本机令牌。保留登录记录、其他插件和显式凭据选项。全局补丁会覆盖供应商时阻止写入 |
| Antigravity | `~/.gemini/config/config.json` | Chat 或 Gemini Native。CLI 与桌面版共用一个网关和默认模型。同次应用需要统一协议。Gemini 模式通过已授权的 `GET /v1beta/models` 读取已分配的模型 |
| Oh My Pi | `~/.omp/agent/models.yml`，也识别 `models.yaml` 与命名配置 | 四种协议。只追加 `providers`，默认模型和登录由客户端管理 |
| Copilot CLI | `~/.copilot/providers.json` | Responses、Chat、Messages。按供应商名称和模型 ID 追加自带模型，保留官方登录 |
| WorkBuddy | `~/.workbuddy/models.json` 或 `~/.workbuddy-ai/models.json` | Chat。按模型 ID 添加完整端点，仅在已有非空允许列表时同步添加 ID |
| CodeBuddy CLI | `~/.codebuddy/models.json` | Chat。使用严格 JSON，保留用户已有模型和允许列表，重复 ID 会提示冲突 |
| ZCode | `~/.zcode/v2/provider_config.json` | Responses、Chat、Messages。添加个人供应商规则，保留原有顺序与模型规则 |
| Qoder CLI | `~/.qoder-cn/settings.json` 或 `~/.qoder/settings.json` | Responses、Chat、Messages。追加原生供应商与模型，可设置默认模型，区分国内版和国际版 |

路径以预览为准。受管配置识别客户端进程环境中提供的绝对路径覆盖，例如 `PI_CODING_AGENT_DIR`、`CODEX_HOME`、`CLAUDE_CONFIG_DIR`、`GEMINI_CLI_HOME`、`XDG_CONFIG_HOME` 和 `OPENCODE_CONFIG`。从图形界面启动的 Turbo 可能看不到终端里的环境变量。已有其他管理器、路径冲突或无法安全修改时，优先保留原配置并仅导出。

## 身份、故障与撤销

- 原有配置默认保留客户端认证。手动分配和明确设置的密钥使用受管本机令牌，Turbo 从 macOS 钥匙串或 Windows 凭据管理器读取密钥。系统锁定时暂停对应接入，解锁后可重试。不要分享客户端配置、令牌或恢复文件。
- 手工入口为 `http://127.0.0.1:44175/v1`，由调用方携带自己的认证。`GET /healthz` 只说明本机通道可用。手动分配的 `GET /v1/models` 只列出该目标获准使用的模型。自动接管的客户端仍可查询原生模型列表。
- 模型发现按密钥分别保存短时提示。401 会暂停对应认证，403 或缺少列表接口时可手动填写模型 ID。更换或移除密钥后，原本使用它的手动分配需重新预览并确认。其他智能体的专属密钥继续生效。
- 要移除一个已分配的模型，在对应智能体的「调整」中勾选移除，先解除默认项或角色引用。移除最后一个模型用「解除接入」。从候选清单移除不会替你执行这些操作。
- 预览之后外部修改会使提交失败。再次检测后查看冲突。Turbo 只恢复仍与自己写入值一致的字段。如果外部只替换地址或密钥，检查这两项属于同一账户后再重试，避免把旧凭据还原到新地址。配置文件损坏时先备份，恢复有效格式后再重试。如果某个客户端在外部编辑过的供应商里仍然引用本机令牌或地址，Turbo 会保留整组配置并暂停接入。按提示核对该供应商后重试。其他接入可继续使用。
- 关闭窗口时继续运行。明确退出或安装更新前归还接管前的连接字段，保留 Turbo 内的接入记录。重启只恢复仍匹配的已授权目标。若恢复失败，处理对应提示后再退出。

## 升级与回滚

旧版已保存的 Codex 目录首次全量迁入模型候选，保留曾隐藏的条目。智能体页只展示已启用和明确引用的模型。已有多来源清单合并前保存到 `routing/candidates.before-ai-cove.json`，同一 ID 优先保留原 AI Cove 候选。旧版自定义上游绑定保持停用，其凭据不会改作 AI Cove 密钥。旧目录损坏时保留原文件，修复后只补入缺失项。

回滚前逐个切回原生直连，检查各客户端没有遗留的本机受管地址，再正常退出 Turbo。确认 Codex 原 Provider、目录与登录可用后再换回旧版。保留应用数据目录中的 `routing/`，其中有候选、上游引用、目标快照和待恢复记录。不要删除整个配置目录或用另一台机器的认证文件覆盖。

## 维护与复验

复用 [cc-switch 4.0.63](https://github.com/farion1231/cc-switch/tree/8bd49eb5993e3e291353d111dc171e35b515ff4c) 的 19 款应用清单、显示偏好、图标、路径检测、配置补丁、JSONC 与 YAML 编辑、原生配置校验、协议映射与回归样本。授权和恢复逻辑按 Turbo 的应用边界适配。原始摘要、移植差异和测试映射见 [来源清单](../../third_party/cc-switch/sources.json)，MIT 正文见 [许可文件](../../third_party/cc-switch/LICENSE)。

日常运行 `npm run check` 和 `npm test`。维护者可按[桌面验证步骤](../release/DESKTOP_RELEASE.md)复跑真实客户端、浏览器、故障隔离和来源检查。
