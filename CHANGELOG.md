# Changelog

## 2.0.0 — 2026-12-30

- Read V1 and V2 memory and append notes to the selected store only on explicit request. Long summaries now include a marked excerpt.
- Optionally import authorized conversations for native background processing on V1 or V2. Unsupported sessions include marked Claude branches and Cursor transcripts without an explicit project path.
- Recheck authorization before submitting each conversation. Scan Claude and Cursor histories locally to avoid recording unrelated connector metadata. Honor `CLAUDE_CONFIG_DIR`.
- Defer unfinished tool turns, reconcile session copies before importing, and skip transcripts already imported directly by Codex.
- Retire the manual Antigravity startup hook. See [upgrade instructions](README.md#confirm-memory-is-readable).

## 1.0.0

- Load local Codex memory through a Claude-compatible startup hook and skill, with an optional Antigravity integration.
