<h1 align="center">Codex Memory Bridge</h1>

<p align="center">在其他 AI 编程助手中沿用本机的 Codex 记忆。</p>

<p align="center"><a href="README.md">English</a></p>

## 安装

读取记忆需要 Node.js 18+，支持 [Codex 本地记忆](https://developers.openai.com/codex/memories/) V1 和 V2。设置了绝对路径 `CODEX_HOME` 时，以下所有 `~/.codex` 路径都以该目录为准。以下安装方式任选其一。

### 通过 Magpie 安装

在 [Magpie Library](https://usemagpie.ai/docs/library) 的 **Claude plugins** 中导入 `l1nxuan-du/codex-memory-bridge`，勾选目标客户端，然后重启所选客户端。

### 在 Claude Code 中直接安装

在 [Claude Code 终端会话](https://code.claude.com/docs/en/plugins/install#install-from-a-git-address)（v2.1.337 及以上）中输入以下命令：

```text
/plugin install l1nxuan-du/codex-memory-bridge
```

## 确认记忆可读

新建会话，询问一个 Codex 记忆中已有的近期项目或偏好。在支持 Claude 兼容钩子的客户端，检查 `SessionStart` 是否加载了 `codex-memory`。只分发技能的客户端按需读取记忆。摘要过长时，助手会先收到部分摘要，必要时再读取全文。

读取和追加笔记使用同一个库。桥接器按全局 `~/.codex/config.toml` 的 [`memories.version`](https://developers.openai.com/codex/config-reference/) 选择 V1（`memories/`）或 V2（`memories_v2/`）。未指定时，已有 `memories/` 或设置了 `dual_write = false` 就用 V1，否则用 V2。请使用普通 `[memories]` 表或点分键。启动钩子不支持项目覆盖、profile 或内联表选库。需要解析版本设置时，若配置文件中含三引号字符串，即使在其他配置项中，钩子也会停止注入并说明原因。

只有你明确要求记住、更正或忘记某件事时，助手才应向当前库追加一条笔记，交由 Codex 稍后整理。停用插件会保留 Codex 记忆。

<details>
<summary>从旧版升级</summary>

继续使用 V1 无需迁移。切换到 V2 后，桥接器不会复制或跨库检索旧记忆。若要重新访问保留的 V1 文件，将全局 `[memories]` 下的 `version` 设为 `"v1"` 并新建会话。两个库中的新笔记不会自动互相同步。

从旧版升级到 2.0 时，若曾手动接入 Antigravity，请在 `~/.gemini/config/hooks.json` 中找到顶层 `codex-memory` 项。确认其命令将 `entry` 指向 `codex-memory/scripts/session-start.mjs` 并调用 `node "$entry" antigravity` 后，只删除该项并重启。该入口已停用。

</details>

<details>
<summary>可选的后台整理</summary>

默认关闭。配置前请先了解开启后的影响：

- **对话去向：** 符合授权范围的已有对话和新产生的对话都会被复制到 Codex 历史中，成为 Codex 线程（正文截至最后一条助手回复，过滤独立的工具和推理块）。
- **模型处理范围：** 导入的对话正文可能由 Codex 配置的模型在后续原生后台任务中处理。
- **撤销授权：** 从 `memory-bridge.json` 中移除项目或来源，或直接删除该文件，可停止后续导入。每次提交前都会复查授权文件。扫描期间发现内容变化、文件删除或无法读取时，当前批次停止并报错，下次扫描重新读取授权。已经提交的请求仍可能完成，已导入的线程和已生成的记忆仍由 Codex 保留。

前提条件：运行插件的环境中能执行 `codex`（已验证 0.180.0）。压缩的 DSH 会话和 Antigravity 索引请使用 Node.js 22.16+。

V1 和 V2 均支持后台导入，无需切换版本。全局配置和 Codex 实际加载的项目配置都须允许生成记忆。[未信任项目的配置](https://developers.openai.com/codex/config-basic/)不会生效。如需开启，在 `~/.codex/config.toml` 的对应表中合并以下设置，避免重复表头。

```toml
[features]
memories = true

[memories]
generate_memories = true
```

在 `~/.codex/memory-bridge.json` 中按项目逐来源授权。示例只列一个项目和一个来源，其他来源按需添加。路径精确匹配，不包含子目录。`exclude` 排除指定的会话 ID。

```json
{
  "projects": {
    "/Users/me/DEV/example": ["claude"]
  },
  "exclude": ["session-id-to-skip"]
}
```

扫描会在本地检查来源目录中的会话记录，按记录里的项目路径筛选，跳过不支持的会话。

- `claude` 读取启动同步进程时的 [`CLAUDE_CONFIG_DIR`](https://code.claude.com/docs/en/env-vars)（默认 `~/.claude`）。自定义目录须用绝对路径，不回退到默认目录。支持普通会话，跳过有明确标记的本地命令输入输出和系统通知。带 `forkedFrom` 标记的分支整段跳过。若客户端复制历史时移除了来源标记，请把副本 ID 也加入 `exclude`。
- `cursor` 仅支持正文记录中含匹配项目绝对路径 `cwd` 的会话。仅凭目录名推断项目的会话不支持。
- `dsh` 支持 `DSH_HOME`（默认 `~/.dsh`）下的独立 v4 会话。
- `agy` 和 `antigravity` 分别支持 Antigravity CLI 和桌面端的单工作区会话。

### 触发方式

- **已有兼容 `SessionStart` 钩子的客户端：** 会话启动时自动在后台扫描，无需再配 Codex 钩子。
- **仅分发技能的客户端：** 如需自动触发扫描，将以下 [Codex 启动钩子](https://developers.openai.com/codex/hooks/)合并到 `~/.codex/config.toml`，替换为本机稳定的插件绝对路径，然后在 Codex CLI 的 `/hooks` 中核对并信任该命令。

```toml
[[hooks.SessionStart]]
matcher = "startup|resume"
[[hooks.SessionStart.hooks]]
type = "command"
command = 'node "/absolute/plugin/path/scripts/sync.mjs" --background'
async = true
```

- **手动同步（仅按需执行）：** 在插件根目录运行 `node scripts/sync.mjs`。命令会直接输出包含 `status`、`imported`、`unchanged` 和 `errors` 的 JSON，无需再查 `~/.codex/memory-bridge/status.json`。`status` 取值为：`unconfigured`（未配置）、`no_sources`（无授权项目或来源）、`busy`（已有任务运行，不覆盖 `status.json`）、`no_changes`（扫描完成但无新增）、`imported`（已导入新片段）、`error`（见 `errors`，退出码非零）。前三种均未执行扫描。传入无效参数会直接报错并非零退出，不扫描也不改上次结果。仅在静默后台调用时单独传入 `--background`。

### 导入与生成记忆

- **导入成功：** 按 Codex 的空闲时间和最大会话年龄筛选（默认空闲至少 6 小时、最近 10 天内活跃），通过 [Codex App Server](https://developers.openai.com/codex/app-server/) 写入 Codex 线程。首次导入和此后每批新增对话各自显示为一条线程。有待完成工具调用的 Claude、Cursor 和 DSH 对话会暂缓导入当前轮，等待后续答复。
- **去重和冲突：** 同一来源、项目和会话 ID 的副本只导入最长的一份。副本内容分歧、已导入的前文被改写，或新增答复属于已导入的上一轮时，跳过该会话并报错。已通过 Codex 直接导入的原始文件，后续请继续通过 Codex 更新。
- **生成记忆：** 之后正常使用 Codex 时，原生后台任务决定是否提取、何时合并。导入成功不保证生成记忆。切换版本不会重复导入同一段对话。V1 开启 `dual_write` 时，Codex 可以为两个库分别处理同一线程。

卸载前请移除手动添加的启动钩子。

</details>

## 参与贡献

欢迎[提交问题](https://github.com/l1nxuan-du/codex-memory-bridge/issues)或发起 PR。提交 PR 前，请在仓库根目录运行 `node --test`。在 macOS 或 Linux 上使用 Node.js 22.16+ 和 Codex CLI 时，运行 `BRIDGE_TEST_CODEX=1 node --test` 可一并测试隔离的原生导入。

## 许可证

[BSD-3-Clause-Attribution](LICENSE) · Copyright © 2026 linxuan-du
