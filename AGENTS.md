# Turbo Agent 工作规范

## 正式发版

在 AI Cove 多仓库工作区，用户明确指定 Turbo 正式版本后，从平台根目录执行 `./deploy/release-all.sh turbo-publish start "$VERSION" --wait`。脚本负责改版本、测试、推送、跟踪签名构建、发布 COS 和验收。不要手工全局替换版本号、重打标签或重新上传已发布内容。

干净 `main` 上全部本地提交随版推送，Agent 无需判断影响范围。未提交改动先列清单，只暂存已授权内容，核对 `turbo-publish plan "$VERSION"` 再带 `--approve <确认码>` 启动。范围变化时停下核对。中断后用 `turbo-publish status --wait` 查进度，详见 `docs/release/DESKTOP_RELEASE.md`。

## 运行中 Turbo 保护

开发、调试和验证期间，现有 Turbo 进程是保护对象，优先使用只读检查、单元测试、静态检查和隔离构建完成验证。

- 新 Turbo 实例只有在已确认配置、端口和数据目录完全隔离，且不会读取、覆盖或接管现有实例资源时才能启动。
- 保持正在运行的 Turbo 进程持续运行；不执行会影响它们的启动、退出、终止、重启或批量进程操作。

## Rust/Tauri 调试产物

本节适用于会生成 `src-tauri/target` 的 `cargo check`、`cargo test`、`cargo clippy`、benchmark、`tauri dev` 及相关验证任务。

### 调试前

1. 判断本次 Debug 产物是否需要跨后续命令复用。
2. 一次性验证优先使用任务专属目录，例如设置 `CARGO_TARGET_DIR=/tmp/ai-cove-turbo-target-<task-id>`，让临时产物与共享工作区隔离。
3. 若使用共享 `src-tauri/target`，明确记录本次需要保留的 `debug` 或 `release` 产物。

### 调试后完成条件

调试只有在以下条件同时满足时才算完成：

- 验证命令已经结束；
- 没有正在运行的 `cargo`、`rustc` 或 `tauri` 进程，也没有打开目标目录中文件的进程；
- 后续步骤不再需要本次生成的 Debug 产物。

满足条件后立即清理：

- 任务专属 `/tmp/...` target：删除整个任务目录；
- 共享 target：删除 `src-tauri/target/debug`，保留仍需交付或复用的 `src-tauri/target/release`。

每次调试交付前，在进度或结果中明确写出“已清理”的路径；确需保留时写出路径、当前大小、保留原因和下一次清理节点。
