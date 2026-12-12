# codex-memory-bridge

[English](README.md) | 简体中文

让其他 AI Agent 共享 Codex 的本地记忆。

启用插件后，Agent 可以查阅用户偏好、项目决策、会话摘要和桌面活动记录，也可以按你的要求追加笔记。Codex 负责后续整理。

## 安装

在仓库根目录执行以下命令，并确保 `PATH` 包含可执行文件所在的目录。

```bash
cargo install --path . --locked
```

在 Magpie 的「资源库 → Claude 插件」中导入本仓库，为需要共享记忆的 Agent 启用插件。

## 使用

直接与 Agent 对话即可。

- 我上次在这个项目里做到了哪里？
- 帮我回顾一下今天上午的工作。
- 请记住，我喜欢先看结论，再看详细分析。

## 许可证

Copyright © 2026 linxuan-du · [BSD-3-Clause-Attribution](LICENSE)
