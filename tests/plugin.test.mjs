import test from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync, execSync, spawnSync } from 'node:child_process'
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync, symlinkSync } from 'node:fs'
import { randomUUID } from 'node:crypto'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = process.env.BRIDGE_PLUGIN_DIR
  ? resolve(process.env.BRIDGE_PLUGIN_DIR)
  : fileURLToPath(new URL('../', import.meta.url))
const json = path => JSON.parse(readFileSync(join(root, path), 'utf8'))
const claude = json('.claude-plugin/plugin.json')
const skillRules = () =>
  readFileSync(join(root, 'skills/codex-memory/SKILL.md'), 'utf8')
    .replace(/^---\r?\n[\s\S]*?\r?\n---\r?\n/, '')
    .trim()
function fixture(t, summary) {
  const home = mkdtempSync(join(tmpdir(), 'codex memory-'))
  t.after(() => rmSync(home, { recursive: true, force: true }))
  const store = join(home, '.codex', 'memories_v2')
  mkdirSync(store, { recursive: true })
  if (summary) writeFileSync(join(store, 'memory_summary.md'), summary)
  function run(format, custom = '') {
    return execFileSync(process.execPath, [join(root, 'scripts/session-start.mjs'), format], {
      cwd: home, encoding: 'utf8',
      env: { ...process.env, HOME: home, USERPROFILE: home, CODEX_HOME: custom }
    }).trim()
  }
  function runRaw(args, custom = '') {
    return spawnSync(process.execPath, [join(root, 'scripts/session-start.mjs'), ...args], {
      cwd: home, encoding: 'utf8',
      env: { ...process.env, HOME: home, USERPROFILE: home, CODEX_HOME: custom }
    })
  }
  function context(custom = '') {
    const output = JSON.parse(run('claude', custom)).hookSpecificOutput
    assert.equal(output.hookEventName, 'SessionStart')
    return output.additionalContext
  }
  return { home, store, run, runRaw, context }
}
test('the registered Claude command injects the current summary once', t => {
  const marker = randomUUID()
  const { home, context } = fixture(t, marker)
  const contexts = []
  for (const { matcher, hooks } of claude.hooks.SessionStart) {
    if (matcher && matcher !== '*' && !new RegExp(matcher).test('startup')) continue
    for (const hook of hooks) {
      if (hook.type !== 'command') continue
      // cmd.exe uses %NAME% instead of the shell syntax in a Claude manifest.
      const command = process.platform === 'win32'
        ? hook.command.replaceAll('${CLAUDE_PLUGIN_ROOT}', '%CLAUDE_PLUGIN_ROOT%')
        : hook.command
      const result = execSync(command, {
        cwd: home, encoding: 'utf8', input: JSON.stringify({ source: 'startup', hook_event_name: 'SessionStart' }),
        env: { ...process.env, HOME: home, USERPROFILE: home, CODEX_HOME: '', CLAUDE_PLUGIN_ROOT: root }
      }).trim()
      if (!result) continue
      const output = JSON.parse(result).hookSpecificOutput
      if (output?.hookEventName === 'SessionStart' && output.additionalContext) {
        contexts.push(output.additionalContext)
      }
    }
  }
  const text = context()
  assert.deepEqual(contexts, [text])
  assert.equal(text.split(marker).length, 2)
  assert.match(text, /Update persistent memory only when the user explicitly asks/)
  assert.doesNotMatch(text, /Save durable preferences/)
  assert.match(text, /If unavailable or denied, report that nothing was saved/)
})
test('Claude hook carries the same rules and live summary without preloading history', t => {
  const { context, store } = fixture(t, '用户画像 "test"\nsecond line')
  mkdirSync(join(store, 'rollout_summaries'))
  writeFileSync(join(store, 'rollout_summaries', 'earlier.md'), 'PRIVATE_HISTORY')
  const text = context()
  assert.ok(text.includes(skillRules()))
  assert.ok(text.includes('用户画像 "test"\nsecond line'))
  assert.ok(!text.includes('PRIVATE_HISTORY'))
})
test('missing and empty summaries are distinct and preserve the rules and location', t => {
  const { context, store } = fixture(t)
  const rules = skillRules()
  assert.ok(rules.length > 0)
  const text = context()
  assert.ok(text.includes(rules))
  assert.ok(text.includes(JSON.stringify(store)))
  assert.match(text, /Missing memory_summary/)
  writeFileSync(join(store, 'memory_summary.md'), ' \n ')
  assert.match(context(), /Empty memory_summary/)
})
test('read failures do not masquerade as missing files', {
  skip: process.platform === 'win32' || process.getuid?.() === 0
}, t => {
  const { store, context } = fixture(t, 'PRIVATE_FILE')
  chmodSync(join(store, 'memory_summary.md'), 0)
  const text = context()
  assert.match(text, /Cannot read memory_summary.md \(EACCES\)/)
  assert.doesNotMatch(text, /PRIVATE_FILE/)
})
test('absolute custom home wins, relative project override is ignored', t => {
  const { home, context } = fixture(t, 'DEFAULT_PROFILE')
  const other = join(home, 'other home')
  mkdirSync(join(other, 'memories_v2'), { recursive: true })
  writeFileSync(join(other, 'memories_v2/memory_summary.md'), 'CUSTOM_PROFILE')
  assert.match(context(other), /CUSTOM_PROFILE/)
  assert.match(context('other home'), /DEFAULT_PROFILE/)
})
test('Claude keeps the complete field at its limit and marks partial summaries above it', t => {
  const { store, context } = fixture(t)
  const summary = join(store, 'memory_summary.md')
  const marker = 'PROFILE "test"\n第二行'
  writeFileSync(summary, marker)
  const atLimit = marker + 'x'.repeat(10_000 - context().length)
  writeFileSync(summary, atLimit)
  const full = context()
  assert.equal(full.length, 10_000)
  assert.ok(full.includes(atLimit))
  assert.doesNotMatch(full, /Partial summary/)
  writeFileSync(summary, atLimit + 'x')
  const partial = context()
  assert.ok(partial.length <= 10_000)
  assert.ok(partial.includes(skillRules()))
  assert.ok(partial.includes(marker))
  assert.ok(!partial.includes(atLimit + 'x'))
  assert.match(partial, /Partial summary.*memory_summary\.md/)
  assert.match(partial, /MEMORY_SUMMARY ENDS/)
})
test('long summaries prefer complete sections and preserve Unicode in a single line', t => {
  const { store, context } = fixture(t)
  const file = join(store, 'memory_summary.md')
  const first = '## First\n' + '中'.repeat(5500)
  writeFileSync(file, first + '\n\n## Second\n' + 'b'.repeat(6000))
  const partial = context()
  assert.ok(partial.includes(first))
  assert.doesNotMatch(partial, /## Second/)
  for (const lead of ['', 'a']) {
    writeFileSync(file, lead + '🚀'.repeat(6000))
    const text = context()
    assert.ok(text.length <= 10_000)
    assert.ok(text.includes('🚀'))
    assert.doesNotMatch(text, /[\uD800-\uDFFF]/u)
  }
})
test('removed plain, empty, and extra-arg calls fail without triggering import', t => {
  const { home, runRaw } = fixture(t, 'PRIVATE_FILE')
  const codex = join(home, '.codex')
  writeFileSync(join(codex, 'memory-bridge.json'), JSON.stringify({ projects: { [home]: ['claude'] } }))
  for (const args of [[], ['plain'], ['claude', 'extra'], ['antigravity', 'extra'], ['unknown']]) {
    const r = runRaw(args)
    assert.equal(r.status, 1, 'expected non-zero exit for ' + JSON.stringify(args))
    assert.equal(r.stdout, '')
    assert.match(r.stderr, /Expected claude or antigravity/)
  }
  assert.equal(existsSync(join(codex, 'memory-bridge')), false)
})
test('legacy Antigravity calls are inert even with a summary', t => {
  const { run } = fixture(t, 'PRIVATE_FILE')
  assert.deepEqual(JSON.parse(run('antigravity')), {})
})
test('never inject a symlinked summary', { skip: process.platform === 'win32' }, t => {
  const { store, context } = fixture(t)
  writeFileSync(join(store, 'other'), 'PRIVATE_FILE')
  symlinkSync('other', join(store, 'memory_summary.md'))
  const output = context()
  assert.doesNotMatch(output, /PRIVATE_FILE/)
  assert.ok(output.includes(skillRules()))
})
test('a linked memory root disables the whole read path', { skip: process.platform === 'win32' }, t => {
  const { home, store, context } = fixture(t, 'PRIVATE_PROFILE')
  symlinkSync(store, join(home, 'memories_v2'))
  const text = context(home)
  assert.ok(!text.includes(skillRules()))
  assert.doesNotMatch(text, /PRIVATE_PROFILE/)
})

test('default and explicit stores share the same read and explicit-note boundary', t => {
  const { home, store, context } = fixture(t, 'CURRENT_MARKER')
  const old = join(home, '.codex', 'memories')
  const config = join(home, '.codex', 'config.toml')
  const check = (root, marker, other) => {
    const output = context()
    assert.ok(output.includes('Memory root: ' + JSON.stringify(root)))
    assert.ok(output.includes(marker))
    assert.ok(!output.includes(other))
    assert.match(output, /Update persistent memory only when the user explicitly asks/)
    assert.match(output, /extensions\/ad_hoc\/notes\//)
    assert.equal(existsSync(join(root, 'extensions')), false)
  }
  check(store, 'CURRENT_MARKER', 'LEGACY_MARKER')
  mkdirSync(old)
  writeFileSync(join(old, 'memory_summary.md'), 'LEGACY_MARKER')
  writeFileSync(join(old, 'MEMORY.md'), 'PRIVATE_INDEX')
  check(old, 'LEGACY_MARKER', 'CURRENT_MARKER')
  assert.doesNotMatch(context(), /PRIVATE_INDEX/)
  writeFileSync(config, 'developer_instructions = """\nBe clear.\n"""\n[memories]\nversion = "v2"')
  assert.match(context(), /triple-quoted strings/)
  assert.doesNotMatch(context(), /CURRENT_MARKER|LEGACY_MARKER/)
  writeFileSync(config, '# docs """example"""\n[memories]\nversion = "v2" # """select V2"""\n[other]\nversion="v1"')
  check(store, 'CURRENT_MARKER', 'LEGACY_MARKER')
  rmSync(store, { recursive: true })
  check(store, 'Missing memory_summary', 'LEGACY_MARKER')
  writeFileSync(config, "memories.version = 'v1'")
  check(old, 'LEGACY_MARKER', 'CURRENT_MARKER')
  rmSync(old, { recursive: true })
  mkdirSync(store)
  writeFileSync(join(store, 'memory_summary.md'), 'CURRENT_MARKER')
  writeFileSync(config, '[memories]\ndual_write = false')
  check(old, 'Missing memory_summary', 'CURRENT_MARKER')
  writeFileSync(config, '[memories]\nversion = "unknown"')
  assert.match(context(), /Cannot select a store/)
  assert.doesNotMatch(context(), /CURRENT_MARKER/)
})

test('a linked V1 directory never exposes the target or falls back to V2', {
  skip: process.platform === 'win32'
}, t => {
  const { home, store, context } = fixture(t, 'PRIVATE')
  symlinkSync(store, join(home, '.codex', 'memories'))
  assert.match(context(), /linked memory directory/)
  assert.doesNotMatch(context(), /PRIVATE/)
})

test('literal TOML keys do not select a memory store, individually quoted segments do', t => {
  const { home, context } = fixture(t, 'V2_MARKER')
  const old = join(home, '.codex/memories')
  mkdirSync(old)
  writeFileSync(join(old, 'memory_summary.md'), 'V1_MARKER')
  const config = join(home, '.codex/config.toml')
  for (const key of ['"memories.version"', "'memories.version'", '"mem ories".version', 'memories."ver sion"']) {
    writeFileSync(config, key + ' = "v2"')
    assert.match(context(), /V1_MARKER/, key)
  }
  for (const key of ['memories.version', '"memories".version', "memories.'version'", "'memories' . \"version\""]) {
    writeFileSync(config, key + ' = "v2"')
    assert.match(context(), /V2_MARKER/, key)
  }
  rmSync(old, { recursive: true })
  writeFileSync(config, '"memories.dual_write" = false')
  assert.match(context(), /V2_MARKER/)
  writeFileSync(config, '[memories]\n"dual_write" = false')
  assert.match(context(), /Missing memory_summary/)
})
