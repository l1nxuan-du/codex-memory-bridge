import { readFileSync, lstatSync } from 'node:fs'
import { homedir } from 'node:os'
import { isAbsolute, join } from 'node:path'

// Claude Code caps each hook string separately, before JSON escaping.
// https://code.claude.com/docs/en/hooks
const CLAUDE_CONTEXT_LIMIT = 10_000

const format = process.argv[2] ?? 'plain'
if (!['claude', 'antigravity', 'plain', 'instructions'].includes(format)) {
  throw new Error('Expected claude, antigravity, plain or instructions')
}

const skill = readFileSync(new URL('../skills/codex-memory/SKILL.md', import.meta.url), 'utf8')
const rules = skill.replace(/^---\r?\n[\s\S]*?\r?\n---\r?\n/, '').trim()

function context() {
  if (format === 'instructions') return rules
  const custom = process.env.CODEX_HOME
  const home = custom && isAbsolute(custom) ? custom : join(homedir(), '.codex')
  const root = join(home, 'memories')
  const file = join(root, 'memory_summary.md')
  const prompt = rules + '\n\nMemory root: ' + JSON.stringify(root)
  let summary
  try {
    if (lstatSync(root).isSymbolicLink()) {
      return 'Codex memory unavailable. Do not access the linked memory directory.'
    }
    if (!lstatSync(file).isFile()) {
      return prompt + '\nSkip memory_summary.md. It is not a regular file. Search MEMORY.md directly.'
    }
    summary = readFileSync(file, 'utf8').trim()
  } catch {
    return prompt
  }
  if (!summary) return prompt
  const full = prompt + '\n\n========= MEMORY_SUMMARY BEGINS =========\n' +
    summary + '\n========= MEMORY_SUMMARY ENDS ========='
  // Claude replaces long hook output with a file pointer. Keep the rules
  // intact and let the normal first-read instruction load the full summary.
  return format === 'claude' && full.length > CLAUDE_CONTEXT_LIMIT ? prompt : full
}

const text = context()
if (format === 'claude') {
  console.log(JSON.stringify({ hookSpecificOutput: { hookEventName: 'SessionStart', additionalContext: text } }))
} else if (format === 'antigravity') {
  console.log(JSON.stringify({ injectSteps: [{ systemMessage: { systemMessage: text } }] }))
} else {
  console.log(text)
}
