# codex-memory-bridge

[English](README.md) | 简体中文

让其他 AI Agent 共享 Codex 的本地记忆。

## 兼容性

插件的分发与开关由 Magpie 控制，底层 harness 兼容层由本插件实现：

- **支持的 Harness**：Claude Code、Antigravity、Claude Desktop、Cursor、OpenCode、Hermes 等由 Magpie 管理、支持 MCP 的 Agent。
- **支持平台**：Apple 芯片 macOS、x64 Linux（glibc）和 x64 Windows（需 Node.js 18+）。

## 安装

在 Magpie 的「资源库 → Claude 插件」中导入 `l1nxuan-du/codex-memory-bridge`，按需开启对应 Agent 即可。首次使用时会自动下载并校验程序；移除插件不会影响已有的 Codex 记忆。

## 许可证

Copyright © 2026 linxuan-du · [BSD-3-Clause-Attribution](LICENSE)
