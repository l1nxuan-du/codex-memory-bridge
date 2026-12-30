import { readFileSync, lstatSync } from 'node:fs'
import { join } from 'node:path'
import { spawn } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { localMemoryRoot, syncConfig } from './paths.mjs'

// Claude Code caps each hook string separately, before JSON escaping.
// https://code.claude.com/docs/en/hooks
const CLAUDE_CONTEXT_LIMIT = 10_000

const args = process.argv.slice(2)
const format = args.length === 1 ? args[0] : ''
// Old Magpie installations can still invoke this entry after upgrading.
if (format === 'antigravity') {
  console.log('{}')
} else if (format === 'claude') {
  let text = context()
  if (text.length > CLAUDE_CONTEXT_LIMIT) {
    text = 'Codex memory unavailable. The memory root and instructions exceed the hook budget.'
  }
  console.log(JSON.stringify({ hookSpecificOutput: { hookEventName: 'SessionStart', additionalContext: text } }))
  // Never make the host wait for migration or mix its diagnostics with hook JSON.
  try {
    if (lstatSync(syncConfig, { throwIfNoEntry: false })?.isFile()) {
      const worker = fileURLToPath(new URL('./sync.mjs', import.meta.url))
      const child = spawn(process.execPath, [worker, '--background'], {
        detached: true, stdio: 'ignore', windowsHide: true
      })
      child.on('error', () => console.error('Could not start Codex memory sync.'))
      child.unref()
    }
  } catch {
    console.error('Cannot inspect Codex memory sync configuration.')
  }
} else {
  console.error('Expected claude or antigravity')
  process.exitCode = 1
}

function context() {
  let root
  try {
    root = localMemoryRoot()
  } catch (error) {
    const reason = error.cause === 'triple-quotes'
      ? 'The startup hook cannot select a store with triple-quoted strings in config.toml.'
      : 'Cannot select a store. Check config.toml and use a simple [memories] table.'
    return 'Codex memory unavailable. ' + reason + ' Do not read or write either store.'
  }
  const skill = readFileSync(new URL('../skills/codex-memory/SKILL.md', import.meta.url), 'utf8')
  const rules = skill.replace(/^---\r?\n[\s\S]*?\r?\n---\r?\n/, '').trim()
  const file = join(root, 'memory_summary.md')
  const prompt = rules + '\n\nMemory root: ' + JSON.stringify(root)
  let summary
  try {
    if (lstatSync(root).isSymbolicLink()) {
      return 'Codex memory unavailable. Do not access the linked memory directory.'
    }
    if (!lstatSync(file).isFile()) {
      return prompt + '\nSkip memory_summary.md. It is not a regular file. Use relevant rollout_summaries/ files if available.'
    }
    summary = readFileSync(file, 'utf8').trim()
  } catch (error) {
    if (error.code === 'ENOENT') return prompt + '\nMissing memory_summary.md. Search rollout_summaries/ selectively if needed.'
    return prompt + '\nCannot read memory_summary.md (' + error.code + '). Respect access restrictions.'
  }
  if (!summary) return prompt + '\nEmpty memory_summary.md. Search rollout_summaries/ selectively if needed.'

  const start = prompt + '\n\n========= MEMORY_SUMMARY BEGINS =========\n'
  const end = '\n========= MEMORY_SUMMARY ENDS ========='
  const budget = CLAUDE_CONTEXT_LIMIT - start.length - end.length
  if (summary.length <= budget) return start + summary + end

  const notice = '\n[Partial summary. Read memory_summary.md for omitted content.]'
  const limit = budget - notice.length
  if (limit <= 0) return prompt + '\nRead memory_summary.md on demand.'
  // Prefer complete sections, then lines. A single long line may contain surrogate pairs.
  const prefix = summary.slice(0, limit)
  const boundary = prefix.lastIndexOf('\n#')
  const line = prefix.lastIndexOf('\n')
  // Don't discard most of the budget for a heading followed by a long block.
  const cut = [boundary, line].find(index => index >= limit / 2)
  const excerpt = prefix.slice(0, cut)
  return start + excerpt.trimEnd().replace(/[\uD800-\uDBFF]$/, '') + notice + end
}
