# codex-memory-bridge

English | [简体中文](README.zh-CN.md)

Share Codex’s local memory with other AI agents.

Agents can look up your preferences, project decisions, session summaries and desktop activity. They can also append notes at your request. Codex handles consolidation.

## Installation

From the repository root, install the executable and make sure it is on your `PATH`.

```bash
cargo install --path . --locked
```

In Magpie, open **Library → Claude plugins**, import this repository and enable the plugin for the agents you want to share memory with.

## Usage

Ask your agent directly.

- Where did I leave off on this project?
- What did I work on this morning?
- Please remember that I prefer the conclusion first, followed by the details.

## License

Copyright © 2026 linxuan-du · [BSD-3-Clause-Attribution](LICENSE)
