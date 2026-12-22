import test from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync, execSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync, symlinkSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = process.env.BRIDGE_PLUGIN_DIR
  ? resolve(process.env.BRIDGE_PLUGIN_DIR)
  : fileURLToPath(new URL('../', import.meta.url))
const json = path => JSON.parse(readFileSync(join(root, path), 'utf8'))
const claude = json('.claude-plugin/plugin.json')
function fixture(t, summary) {
  const home = mkdtempSync(join(tmpdir(), 'codex memory-'))
  t.after(() => rmSync(home, { recursive: true, force: true }))
  const store = join(home, '.codex', 'memories')
  mkdirSync(store, { recursive: true })
  if (summary) writeFileSync(join(store, 'memory_summary.md'), summary)
  function run(format, custom = '') {
    return execFileSync(process.execPath, [join(root, 'scripts/session-start.mjs'), format], {
      cwd: home, encoding: 'utf8',
      env: { ...process.env, HOME: home, USERPROFILE: home, CODEX_HOME: custom }
    }).trim()
  }
  return { home, store, run }
}
test('the registered Claude command injects the current summary once', t => {
  const { home, run } = fixture(t, 'REGISTERED_SUMMARY')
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
  const plain = run('plain')
  assert.ok(plain.includes('REGISTERED_SUMMARY'))
  assert.deepEqual(contexts.filter(text => text.includes('REGISTERED_SUMMARY')), [plain])
})
test('both protocols carry the same rules and live summary without preloading history', t => {
  const { run, store } = fixture(t, '用户画像 "test"\nsecond line')
  writeFileSync(join(store, 'MEMORY.md'), 'PRIVATE_INDEX')
  const plain = run('plain')
  const hook = JSON.parse(run('claude')).hookSpecificOutput
  assert.equal(hook.hookEventName, 'SessionStart')
  assert.equal(hook.additionalContext, plain)
  assert.equal(JSON.parse(run('antigravity')).injectSteps[0].systemMessage.systemMessage, plain)
  assert.ok(plain.includes(run('instructions')))
  assert.ok(plain.includes('用户画像 "test"\nsecond line'))
  assert.ok(!plain.includes('PRIVATE_INDEX'))
})
test('without a summary the full skill body and memory location remain available', t => {
  const { run, store } = fixture(t)
  const skill = readFileSync(join(root, 'skills/codex-memory/SKILL.md'), 'utf8')
  const rules = run('instructions')
  const endOfHeader = skill.indexOf('\n---')
  assert.ok(endOfHeader > 0 && rules.length > 0)
  assert.equal(rules, skill.slice(endOfHeader + 4).trim())
  const text = run('plain')
  assert.ok(text.includes(rules))
  assert.ok(text.includes(JSON.stringify(store)))
  assert.equal(JSON.parse(run('claude')).hookSpecificOutput.additionalContext, text)
  writeFileSync(join(store, 'memory_summary.md'), '用户偏好')
  assert.equal(run('instructions'), rules)
})
test('absolute custom home wins, relative project override is ignored', t => {
  const { home, run } = fixture(t, 'DEFAULT_PROFILE')
  const other = join(home, 'other home')
  mkdirSync(join(other, 'memories'), { recursive: true })
  writeFileSync(join(other, 'memories/memory_summary.md'), 'CUSTOM_PROFILE')
  assert.match(run('plain', other), /CUSTOM_PROFILE/)
  assert.match(run('plain', 'other home'), /DEFAULT_PROFILE/)
})
test('Claude keeps the complete field at its limit and falls back above it', t => {
  const { store, run } = fixture(t)
  const summary = join(store, 'memory_summary.md')
  const fallback = run('plain')
  const context = () => JSON.parse(run('claude')).hookSpecificOutput.additionalContext
  const marker = 'PROFILE "test"\n第二行'
  writeFileSync(summary, marker)
  const atLimit = marker + 'x'.repeat(10_000 - run('plain').length)
  writeFileSync(summary, atLimit)
  const full = context()
  assert.equal(full, run('plain'))
  assert.equal(full.length, 10_000)
  writeFileSync(summary, atLimit + 'x')
  assert.equal(context(), fallback)
  assert.ok(JSON.parse(run('antigravity')).injectSteps[0].systemMessage.systemMessage.includes(atLimit + 'x'))
})
test('never inject a symlinked summary', { skip: process.platform === 'win32' }, t => {
  const { store, run } = fixture(t)
  writeFileSync(join(store, 'other'), 'PRIVATE_FILE')
  symlinkSync('other', join(store, 'memory_summary.md'))
  const output = run('plain')
  assert.doesNotMatch(output, /PRIVATE_FILE/)
  assert.ok(output.includes(run('instructions')))
})
test('a linked memory root disables the whole read path', { skip: process.platform === 'win32' }, t => {
  const { home, store, run } = fixture(t, 'PRIVATE_PROFILE')
  symlinkSync(store, join(home, 'memories'))
  const text = run('plain', home)
  assert.ok(!text.includes(run('instructions')))
  assert.doesNotMatch(text, /PRIVATE_PROFILE/)
})
test('Magpie hook follows assignment and the current plugin without a native copy',
  { skip: process.platform === 'win32' }, t => {
    const { home } = fixture(t, 'live-profile')
    const { command } = json('integrations/magpie-antigravity.json')['codex-memory'].SessionStart[0]
    const start = () => JSON.parse(execFileSync('/bin/sh', ['-c', command], {
      cwd: home, env: { ...process.env, HOME: home, CODEX_HOME: '' }, encoding: 'utf8'
    }))
    const marker = join(home, '.gemini/config/skills/codex-memory')
    const plugin = join(home, '.config/magpie/library/plugins/codex-memory')
    mkdirSync(marker, { recursive: true })
    mkdirSync(join(plugin, 'scripts'), { recursive: true })
    mkdirSync(join(plugin, 'skills/codex-memory'), { recursive: true })
    const entry = join(plugin, 'scripts/session-start.mjs')
    const skill = join(plugin, 'skills/codex-memory/SKILL.md')
    writeFileSync(entry, readFileSync(join(root, 'scripts/session-start.mjs')))
    writeFileSync(skill, 'first')
    assert.deepEqual(start(), {})
    writeFileSync(join(marker, '.magpie-library'), 'managed')
    const context = () => start().injectSteps[0].systemMessage.systemMessage
    const installed = () => execFileSync(process.execPath, [entry, 'plain'], {
      cwd: home, env: { ...process.env, HOME: home, USERPROFILE: home, CODEX_HOME: '' }, encoding: 'utf8'
    }).trim()
    assert.equal(context(), installed())
    writeFileSync(skill, 'second')
    assert.equal(context(), installed())
    rmSync(join(marker, '.magpie-library'))
    assert.deepEqual(start(), {})
    writeFileSync(join(marker, '.magpie-library'), 'managed')
    rmSync(entry)
    assert.deepEqual(start(), {})
  })
