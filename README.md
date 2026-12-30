<h1 align="center">Codex Memory Bridge</h1>

<p align="center">Use your local Codex memory in other AI coding assistants.</p>

<p align="center"><a href="README.zh-CN.md">简体中文</a></p>

## Installation

Reading [local Codex memory](https://developers.openai.com/codex/memories/) requires Node.js 18+ and supports V1 and V2. If `CODEX_HOME` is an absolute path, substitute it for `~/.codex` throughout this guide. Choose one installation method.

### Install with Magpie

In [Magpie Library](https://usemagpie.ai/docs/library), open **Claude plugins**, import `l1nxuan-du/codex-memory-bridge`, select the clients you want to enable, and restart them.

### Install directly in Claude Code

In a [Claude Code terminal session](https://code.claude.com/docs/en/plugins/install#install-from-a-git-address) (v2.1.337+), type the following command.

```text
/plugin install l1nxuan-du/codex-memory-bridge
```

## Confirm memory is readable

Start a new session and ask about a recent project or preference from Codex memory. In clients with Claude-compatible hooks, check that `SessionStart` loaded `codex-memory`. Clients that receive only the skill read memory on demand. If the summary is too long, the assistant receives an excerpt and can read the full file as needed.

Reads and notes use the same store. The bridge follows [`memories.version`](https://developers.openai.com/codex/config-reference/) in the global `~/.codex/config.toml` to select V1 (`memories/`) or V2 (`memories_v2/`). Without an explicit version, it uses V1 if `memories/` exists or `dual_write = false`, and V2 otherwise. Use a simple `[memories]` table or dotted keys. The startup hook does not select stores via project overrides, profiles or inline tables. When parsing version settings, it skips injection and reports triple-quoted strings anywhere in the file, even in unrelated settings.

The assistant adds a note to the selected store only when you explicitly ask it to remember, correct, or forget something. Codex consolidates notes later. Disabling the plugin leaves Codex memory intact.

<details>
<summary>Upgrading from 1.x</summary>

You can keep using V1 without migrating. Switching to V2 does not copy or search V1 memory. To access retained V1 files again, set `version = "v1"` under the global `[memories]` table and start a new session. The bridge does not synchronize notes between stores.

When upgrading to 2.0, if you manually configured Antigravity, find the top-level `codex-memory` entry in `~/.gemini/config/hooks.json`. Confirm that its command sets `entry` to the path ending in `codex-memory/scripts/session-start.mjs` and runs `node "$entry" antigravity`. Remove only that entry and restart the client. This hook is retired.

</details>

<details>
<summary>Optional background memory generation</summary>

This is off by default. Before configuring it, note what enabling it does:

- **Where conversations go:** Both existing and future conversations matching your rules are copied into Codex history as Codex threads (filtered to conversation text through an assistant reply, excluding separate tool and reasoning blocks).
- **Model processing scope:** Imported conversation text may be processed by the model configured in Codex during subsequent native background jobs.
- **Revoking authorization:** Removing a project or source from `memory-bridge.json`, or deleting the file, stops future imports. The bridge rechecks the file before each submission. If its contents change or it becomes unavailable during a scan, the batch stops with an error. The next scan reads the new rules. Requests already submitted may still complete. Codex retains imported threads and generated memories.

Prerequisites: `codex` on `PATH` (tested with 0.180.0), and Node.js 22.16+ for compressed DSH sessions and Antigravity indexes.

V1 and V2 both support background imports. Keep your current version. The global and effective project settings must both allow memory generation. [Codex ignores untrusted project configuration](https://developers.openai.com/codex/config-basic/). If needed, merge these settings into the corresponding tables in `~/.codex/config.toml`.

```toml
[features]
memories = true

[memories]
generate_memories = true
```

In `~/.codex/memory-bridge.json`, authorize one project and source at a time. Start minimal and add other sources only as needed. Project paths match exactly and exclude subdirectories. Use `exclude` to skip specific session IDs.

```json
{
  "projects": {
    "/Users/me/DEV/example": ["claude"]
  },
  "exclude": ["session-id-to-skip"]
}
```

The bridge checks local session records in the source directories for matching project paths and skips unsupported sessions.

- `claude` uses [`CLAUDE_CONFIG_DIR`](https://code.claude.com/docs/en/env-vars) from the sync process environment (default `~/.claude`). A custom directory must be absolute. The bridge never falls back to the default directory when a custom one is set. It supports ordinary sessions, filtering marked local command input, output and system notifications. The bridge skips entire branches marked with `forkedFrom`. If your client copies history without preserving its origin, add the copy’s ID to `exclude` as well.
- `cursor` requires a matching absolute project path (`cwd`) in the transcript. Sessions identified solely by directory name are unsupported.
- `dsh` supports independent v4 sessions under `DSH_HOME` (default `~/.dsh`).
- `agy` and `antigravity` support single-workspace sessions from the Antigravity CLI and desktop app respectively.

### Triggers

- **Clients with a compatible `SessionStart` hook:** Background scans start automatically at session startup. No Codex hook is needed.
- **Skill-only clients:** To trigger scans without a Claude-compatible hook, merge the following [Codex startup hook](https://developers.openai.com/codex/hooks/) into `~/.codex/config.toml`, substitute a stable absolute plugin path, then review and trust the command in the Codex CLI with `/hooks`.

```toml
[[hooks.SessionStart]]
matcher = "startup|resume"
[[hooks.SessionStart.hooks]]
type = "command"
command = 'node "/absolute/plugin/path/scripts/sync.mjs" --background'
async = true
```

- **Manual sync (on demand only):** Run `node scripts/sync.mjs` from the plugin root. It prints JSON with `status`, `imported`, `unchanged`, and `errors`, so you do not need to inspect `~/.codex/memory-bridge/status.json`. Status values are `unconfigured` (no config file), `no_sources` (no authorized project or source), `busy` (another sync is running; `status.json` is left untouched), `no_changes` (scan finished with nothing new), `imported` (new segments imported), and `error` (see `errors` and non-zero exit code). The first three do not run a scan. Invalid arguments exit non-zero without scanning or changing previous results. Pass `--background` alone for silent background runs.

### Import vs. memory generation

- **Import succeeds:** Eligible messages (respecting Codex idle and age settings, defaulting to at least 6 hours idle and activity within 10 days) are imported through [Codex App Server](https://developers.openai.com/codex/app-server/) as separate Codex threads—one for the initial import and one per new batch. For Claude, Cursor and DSH, a turn with pending tool calls waits for the follow-up answer.
- **Duplicates and conflicts:** For copies with the same source, project and session ID, only the longest matching transcript is imported. The bridge skips and reports conflicting copies, changes to imported history, and replies that continue a previously imported turn. For files previously imported directly through Codex, continue importing updates through Codex.
- **Memory generation:** During subsequent normal Codex use, native background jobs decide what to extract and when to consolidate. A successful import does not guarantee a memory is generated. Switching versions does not reimport the same conversations. If you enable `dual_write` on V1, Codex can process the same thread for both stores.

Remove any manually added startup hooks before uninstalling.

</details>

## Contributing

[Report an issue](https://github.com/l1nxuan-du/codex-memory-bridge/issues) or open a pull request. Before submitting a pull request, run `node --test` from the repository root. With Node.js 22.16+ and Codex CLI on macOS or Linux, run `BRIDGE_TEST_CODEX=1 node --test` to include isolated native imports.

## License

[BSD-3-Clause-Attribution](LICENSE) · Copyright © 2026 linxuan-du
