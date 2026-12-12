# codex-memory-bridge

[English](README.md) | 简体中文

让其他 AI Agent 共享 Codex 的本地记忆。

启用插件后，Agent 可以查阅用户偏好、项目决策、会话摘要和桌面活动记录，也可以按你的要求追加笔记。Codex 负责后续整理。

## 安装

在 Magpie 的「资源库 → Claude 插件」中导入 `l1nxuan-du/codex-memory-bridge`，勾选需要共享记忆的 Agent。确保 Agent 能从 `PATH` 找到 `node`（Node.js 18 或更高版本）。无需安装 Rust 或运行 npm。

首次连接 MCP 时，插件会从 [GitHub Releases](https://github.com/l1nxuan-du/codex-memory-bridge/releases) 下载与插件版本匹配的程序，支持 Apple 芯片的 macOS、x64 Linux（glibc）和 x64 Windows。插件根据同一版本的 `SHA256SUMS.txt` 校验程序，再缓存到 `CLAUDE_PLUGIN_DATA/bin`。后续启动会校验缓存，可离线使用。若首次连接超时，下载完成后重新连接即可。

在 Magpie 中更新或移除插件即可。移除插件会保留 Codex 的记忆文件。如需单独使用 CLI 或在其他平台编译，可在仓库根目录执行 `cargo install --path . --locked`，并将 MCP 客户端的启动命令设为 `codex-memory-bridge mcp`。

## 使用

直接与 Agent 对话即可。

- 我上次在这个项目里做到了哪里？
- 帮我回顾一下今天上午的工作。
- 请记住，我喜欢先看结论，再看详细分析。

## 许可证

Copyright © 2026 linxuan-du · [BSD-3-Clause-Attribution](LICENSE)
