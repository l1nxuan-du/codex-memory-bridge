<h1 align="center">Codex Memory Bridge</h1>

<p align="center">Use your local Codex memory in other AI coding assistants.</p>

<p align="center"><a href="README.zh-CN.md">简体中文</a></p>

## Installation

You need Node.js 18+ and Codex local memory enabled. Choose one installation method.

### Install with Magpie

In [Magpie Library](https://usemagpie.ai/docs/library), open **Claude plugins**, import `l1nxuan-du/codex-memory-bridge`, select the clients you want to enable, and restart them.

### Install directly in Claude Code

In a [Claude Code terminal session](https://code.claude.com/docs/en/plugins/install#install-from-a-git-address) (v2.1.337+), type the following command.

```text
/plugin install l1nxuan-du/codex-memory-bridge
```

## Usage

Start a new session and ask about a decision from an earlier project. The assistant can search your local Codex memory for relevant details.

The assistant can also save lasting preferences and project decisions for Codex to consolidate later.

## Contributing

[Report an issue](https://github.com/l1nxuan-du/codex-memory-bridge/issues) or open a pull request. Before submitting a pull request, run `node --test tests/plugin.test.mjs` from the repository root.

## License

[BSD-3-Clause-Attribution](LICENSE) · Copyright © 2026 linxuan-du
