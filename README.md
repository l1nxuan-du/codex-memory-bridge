# codex-memory-bridge

A fast, lossless Rust MCP server, `SessionStart` prompt-injection hook, and installer that bridges **OpenAI Codex's native local memory system** (`~/.codex/memories/`) to every other AI coding agent on your machine — managed cleanly through **Magpie Library**.

## Why?

OpenAI Codex maintains a rich, locally distilled memory store under `~/.codex/memories/` (User Profile, long-term `MEMORY.md`, rollout summaries, distilled skills, Chronicle/Skysight desktop activity summaries, and an append-only `extensions/ad_hoc/notes/` inbox). Without a bridge, other local agents (Antigravity, Claude Code, Claude Desktop, Hermes, DeepSeek Harness, etc.) either stay blind to Codex's memory or run competing memory stores that drift out of sync.

`codex-memory-bridge` replicates Codex's own native memory architecture (`openai/codex/codex-rs/ext/memories/` + `read_path_v2.md`) in a single ~1 MB Rust binary:

- **Zero mutation of Codex internals**: never touches `~/.codex/config.toml`, `~/.codex/skills/`, SQLite state DBs, `.git`, or core memory files.
- **Full bidirectional write-back**: writes timestamped markdown notes exclusively to `~/.codex/memories/extensions/ad_hoc/notes/YYYY-MM-DDTHH-MM-SS-<slug>.md` with `O_CREAT | O_EXCL` (`create_new(true)`), ready for Codex's native consolidator to absorb — and immediately visible via live overlay before consolidation runs.
- **Chronicle / Skysight Desktop Activity**: reads `~/.codex/memories/extensions/skysight/resources/` directly, stitches `6h` arcs with newer `10min` deltas, converts UTC filenames to local timezone, and supports bundle ID / section / keyword filtering.
- **Conflict-Free Auto-Takeover**: disables competing native memory in Hermes (`memory_enabled: false`, `user_profile_enabled: false`, `nudge_interval: 0`) and Claude Code (`autoMemoryEnabled: false`) only after verifying the `codex-memory` MCP is installed, while recording an exact reversible snapshot (`0600`) for one-command rollback.

## Architecture & Codex-Native Parity

| Capability | Codex Native Mechanism | `codex-memory-bridge` Equivalent |
| --- | --- | --- |
| Startup context injection | `prompts.rs` + `read_path_v2.md` (~2,500-token `memory_summary.md`) | `prompt-inject` via native `SessionStart` hooks (`~/.gemini/config/hooks.json`, `~/.claude/settings.json`), including a live overlay of pending `ad_hoc/notes/` |
| Memory retrieval & write-back | `memories.{list, read, search, add_ad_hoc_note}` | MCP stdio server (`codex-memory-bridge mcp`) exposing `memories_get_summary`, `memories_recent_activity`, `memories_list`, `memories_read`, `memories_search`, `memories_list_pending_notes`, `memories_add_ad_hoc_note` |
| Dead-pointer protection | Issue `#57091` fallback | Automatic fallback to live `rollout_summaries/` when `MEMORY.md` references pruned files |
| Secret redaction | Safety boundary | Built-in redaction for OpenAI/Anthropic/GitHub/AWS/Bearer/JWT/PEM secrets before returning content to external agents (opt-out with `--no-redact`) |
| Path confinement | Sandbox checks | Strict canonicalization + symlink escape rejection confined to `~/.codex/memories/` |

## Installation

### Prerequisites

- macOS (or Linux/Unix with `~/.codex/memories/` populated by Codex)
- Rust toolchain (`cargo`)
- Optional (recommended): **Magpie** for unified MCP & Skill distribution across local agents

### Build & Install

```bash
git clone https://github.com/l1nxuan-du/codex-memory-bridge.git
cd codex-memory-bridge
cargo test --locked
cargo build --release --locked

# Symlink binary to ~/.local/bin/codex-memory-bridge, register MCP (--local, direct)
# + Skill via Magpie (excluding codex), install SessionStart hooks, and take over
# conflicting native memory with an exact reversible backup:
./target/release/codex-memory-bridge install

# Verify status across all detected agents:
codex-memory-bridge status
```

### Install Options

```bash
# Preview every action without modifying any file:
codex-memory-bridge install --dry-run

# Read-only bridge (disables memories_add_ad_hoc_note) or exclude desktop activity:
codex-memory-bridge install --read-only
codex-memory-bridge install --exclude-skysight

# Override target agents (Codex is always rejected to prevent self-conflict):
codex-memory-bridge install --agents agy,antigravity,claude,claude-desktop,dsh,hermes

# Install without Magpie (hooks & takeover only if MCP is configured manually):
codex-memory-bridge install --skip-magpie
```

## Magpie Library Management

This repository ships both a standalone Rust CLI/MCP server and a standard Claude/Magpie plugin layout:

- `.claude-plugin/plugin.json` — plugin manifest (`codex-memory`)
- `.mcp.json` — MCP server definition (`codex-memory-bridge mcp`)
- `skills/codex-memory/SKILL.md` — agent skill teaching when and how to query/write Codex memories

When installed with `codex-memory-bridge install`:
- The MCP server is registered with `--local` and `direct` routing (`magpie library mcp router codex-memory direct`) using the absolute path `~/.local/bin/codex-memory-bridge`, so GUI apps (Antigravity, Claude Desktop) whose `launchd` `PATH` does not include `~/.local/bin` launch reliably without affecting synced remote/WSL machines.
- The `codex-memory` Skill is distributed to non-Codex agents (`agy`, `antigravity`, `claude`, `dsh`, `hermes`; `claude-desktop` receives MCP only).
- **Codex** is strictly excluded from both MCP and Skill distribution.

You can also inspect or manage the installation directly from Magpie:

```bash
magpie library mcp show codex-memory
magpie library mcp local codex-memory on
magpie library mcp router codex-memory direct
magpie library sync
```

## Rollback / Uninstall

Restore all taken-over agent configs (Hermes YAML, Claude Code `settings.json`, Antigravity `hooks.json`), remove Magpie entries created by the installer, and delete the binary symlink:

```bash
codex-memory-bridge uninstall
```

Existing Hermes / Claude native memory files on disk are never deleted during install or uninstall. Rollback metadata is stored with `0600` permissions in `~/.cache/codex-memory-bridge/takeover_backup.json` (outside `~/.codex`).

## License

MIT — see [LICENSE](LICENSE).
