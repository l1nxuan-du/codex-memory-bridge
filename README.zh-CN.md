<h1 align="center">Codex Memory Bridge</h1>

<p align="center">在其他 AI 编程助手中沿用本机的 Codex 记忆。</p>

<p align="center"><a href="README.md">English</a></p>

## 安装

需要 Node.js 18+，并已启用 Codex 本地记忆。两种安装方式任选其一。

### 通过 Magpie 安装

在 [Magpie Library](https://usemagpie.ai/docs/library) 的 **Claude plugins** 中导入 `l1nxuan-du/codex-memory-bridge`，勾选目标客户端，然后重启所选客户端。

### 在 Claude Code 中直接安装

在 [Claude Code 终端会话](https://code.claude.com/docs/en/plugins/install#install-from-a-git-address)（v2.1.337 及以上）中输入以下命令：

```text
/plugin install l1nxuan-du/codex-memory-bridge
```

## 使用方法

新建会话后，直接询问之前的项目决策，助手可以按需搜索相关记录。

助手也可以主动记录长期偏好和项目决策，交由 Codex 稍后整理。

## 参与贡献

欢迎[提交问题](https://github.com/l1nxuan-du/codex-memory-bridge/issues)或发起 PR。提交 PR 前，请在仓库根目录运行 `node --test tests/plugin.test.mjs`。

## 许可证

[BSD-3-Clause-Attribution](LICENSE) · Copyright © 2026 linxuan-du
