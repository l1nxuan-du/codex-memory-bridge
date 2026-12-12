# codex-memory-bridge

English | [简体中文](README.zh-CN.md)

Share Codex’s local memory with other AI agents.

Agents can look up your preferences, project decisions, session summaries and desktop activity. They can also append notes at your request. Codex handles consolidation.

## Installation

In Magpie, open **Library → Claude plugins**, import `l1nxuan-du/codex-memory-bridge` and select the agents that should have access. Each agent needs `node` (Node.js 18 or newer) on its `PATH`. No Rust or npm install is required.

On the first MCP connection, the plugin downloads the matching [GitHub Release](https://github.com/l1nxuan-du/codex-memory-bridge/releases) for Apple Silicon macOS, x64 Linux (glibc) or x64 Windows. It verifies the binary against the release’s `SHA256SUMS.txt` and caches it under `CLAUDE_PLUGIN_DATA/bin`. Later connections verify the cached file and work offline. If the first connection times out, reconnect once the download finishes.

Update or remove the plugin in Magpie. Removing it leaves your Codex memories untouched. For a standalone CLI or another platform, run `cargo install --path . --locked` from the repository root and configure your MCP client to run `codex-memory-bridge mcp` directly.

## Usage

Ask your agent directly.

- Where did I leave off on this project?
- What did I work on this morning?
- Please remember that I prefer the conclusion first, followed by the details.

## License

Copyright © 2026 linxuan-du · [BSD-3-Clause-Attribution](LICENSE)
