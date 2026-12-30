import test from 'node:test'
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import {
  existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync,
  rmSync, symlinkSync, utimesSync, writeFileSync
} from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { setTimeout as wait } from 'node:timers/promises'
import { fileURLToPath, pathToFileURL } from 'node:url'
import * as zlib from 'node:zlib'

const root = process.env.BRIDGE_PLUGIN_DIR
  ? resolve(process.env.BRIDGE_PLUGIN_DIR)
  : fileURLToPath(new URL('../', import.meta.url))
const native = { skip: process.env.BRIDGE_TEST_CODEX !== '1' }
const hour = 3600_000
const idle = Date.now() - 12 * hour
const lines = rows => rows.map(r => JSON.stringify(r) + '\n').join('')
function put(path, data, time = idle) {
  mkdirSync(dirname(path), { recursive: true })
  writeFileSync(path, data)
  utimesSync(path, new Date(time), new Date(time))
}
function fixture(t) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), 'bridge-')))
  t.after(() => rmSync(home, { recursive: true, force: true, maxRetries: 3 }))
  const project = join(home, 'project')
  const codex = join(home, '.codex')
  const config = join(codex, 'memory-bridge.json')
  const work = join(codex, 'memory-bridge')
  const status = join(work, 'status.json')
  mkdirSync(project)
  const env = { HOME: home, USERPROFILE: home, CODEX_HOME: codex, PATH: process.env.PATH,
    SystemRoot: process.env.SystemRoot, NO_PROXY: '127.0.0.1' }
  function configure(sources, exclude = []) {
    put(config, JSON.stringify({ projects: { [project]: sources }, exclude }))
  }
  function run(script = 'sync.mjs', code = 0, extra = []) {
    const args = [join(root, 'scripts', script), ...extra]
    if (script === 'session-start.mjs' && !extra.length) args.push('claude')
    const r = spawnSync(process.execPath, args, { cwd: project, env, encoding: 'utf8', timeout: 30000 })
    assert.equal(r.status, code, r.error?.message ?? r.stdout + r.stderr)
    return r.stdout ? JSON.parse(r.stdout) : null
  }
  function runRaw(script = 'sync.mjs', extra = []) {
    return spawnSync(process.execPath, [join(root, 'scripts', script), ...extra], {
      cwd: project, env, encoding: 'utf8', timeout: 30000
    })
  }
  put(join(codex, 'config.toml'), `model_provider="fixture"
[model_providers.fixture]
name="fixture"
base_url="http://127.0.0.1:1/v1"
wire_api="responses"
[features]
memories=true
[memories]
version="v2"
generate_memories=true
`)
  function transcripts() {
    const dir = join(codex, 'sessions')
    if (!existsSync(dir)) return []
    return readdirSync(dir, { recursive: true }).filter(f => f.endsWith('.jsonl'))
      .map(f => readFileSync(join(dir, f), 'utf8'))
  }
  function claude(id, marker, cwd = project, time = idle) {
    const path = join(home, '.claude/projects/project', id + '.jsonl')
    const pair = ['user', 'assistant'].map(role => ({
      cwd, sessionId: id, type: role, timestamp: new Date(time).toISOString(), message: { role, content: marker }
    }))
    put(path, lines(pair), time)
    return path
  }
  return { home, project, codex, config, work, status, env, configure, run, runRaw, transcripts, claude }
}

test('sync rejects unknown or extra arguments without scanning or overwriting status', t => {
  const f = fixture(t)
  f.configure(['claude'])
  f.claude('eligible', 'SHOULD_NOT_IMPORT')
  const sentinel = JSON.stringify({ at: '2026-01-01T00:00:00.000Z', status: 'imported', imported: 2, unchanged: 0, errors: [] })
  put(f.status, sentinel)
  const { launches } = fakeServer(f)
  for (const args of [['--dry-run'], ['--background', 'extra'], ['extra'], ['']]) {
    const r = f.runRaw('sync.mjs', args)
    assert.equal(r.status, 1, 'expected non-zero exit for ' + JSON.stringify(args))
    assert.equal(r.stdout, '')
    assert.match(r.stderr, /Usage:/)
  }
  assert.equal(launches().length, 0)
  assert.equal(existsSync(join(f.work, 'sync.lock')), false)
  assert.equal(readFileSync(f.status, 'utf8'), sentinel)
})

test('opt-in requires an absolute project and a known source, with clear statuses', t => {
  const f = fixture(t)
  assert.deepEqual(f.run(), { status: 'unconfigured', imported: 0, unchanged: 0, errors: [] })
  assert.equal(existsSync(f.work), false)
  put(f.config, JSON.stringify({ projects: {} }))
  assert.deepEqual(f.run(), { status: 'no_sources', imported: 0, unchanged: 0, errors: [] })
  put(f.config, JSON.stringify({ projects: { [f.project]: [] } }))
  assert.deepEqual(f.run(), { status: 'no_sources', imported: 0, unchanged: 0, errors: [] })
  put(f.config, JSON.stringify({ projects: { '.': ['claude'] } }))
  const absErr = f.run(undefined, 1)
  assert.equal(absErr.status, 'error')
  assert.match(absErr.errors[0], /absolute project/)
  f.configure(['typo'])
  const unknownErr = f.run(undefined, 1)
  assert.equal(unknownErr.status, 'error')
  assert.match(unknownErr.errors[0], /Unknown/)
  const saved = readFileSync(f.status, 'utf8')
  assert.match(saved, /Unknown/)
  f.configure(['claude'])
  const owner = join(f.work, 'sync.lock', String(process.pid))
  put(owner, '')
  f.env.PATH = f.project
  assert.deepEqual(f.run(), { status: 'busy', imported: 0, unchanged: 0, errors: [] })
  assert.equal(readFileSync(f.status, 'utf8'), saved)
  const bgBusy = f.runRaw('sync.mjs', ['--background'])
  assert.equal(bgBusy.status, 0)
  assert.equal(bgBusy.stdout, '')
  assert.equal(readFileSync(f.status, 'utf8'), saved)
  rmSync(owner)
  put(join(f.work, 'sync.lock/2147483647'), '')
  const missingBin = f.run(undefined, 1)
  assert.equal(missingBin.status, 'error')
  assert.match(missingBin.errors[0], /ENOENT/)
  assert.equal(existsSync(join(f.work, 'sync.lock')), false)
})

function fakeServer(f) {
  const log = join(f.home, 'launches.jsonl')
  const history = join(f.home, 'history.json')
  put(history, '[]')
  // Redirect only this fixture's codex subprocess. Works without a POSIX shell.
  const shim = join(f.home, 'server.cjs')
  const preload = join(f.home, 'redirect.cjs')
  put(preload, `
const cp = require('node:child_process')
const spawn = cp.spawn
cp.spawn = (bin, args, options) => {
  if (bin !== 'codex') return spawn(bin, args, options)
  return spawn(process.execPath, [${JSON.stringify(shim)}, ...args], options)
}
require('node:module').syncBuiltinESMExports()
`)
  f.env.NODE_OPTIONS = '--require="' + preload.replaceAll('\\', '/') + '"'
  put(shim, `
const fs = require('node:fs')
const readline = require('node:readline')
const log = ${JSON.stringify(log)}
const history = ${JSON.stringify(history)}
const project = ${JSON.stringify(f.project)}
const home = process.env.HOME
const config = ${JSON.stringify(f.config)}
const submitting = home !== ${JSON.stringify(f.home)}
function revoke() {
  switch (process.env.REVOKE) {
    case 'delete': fs.unlinkSync(config); break
    case 'remove': fs.writeFileSync(config, '{"projects":{}}'); break
    case 'exclude': fs.writeFileSync(config, JSON.stringify({projects: {[project]: ['claude']}, exclude:['one','two']})); break
    case 'invalid': fs.writeFileSync(config, '{'); break
  }
}
fs.appendFileSync(log, JSON.stringify({ home, cwd: process.cwd(), args: process.argv.slice(2) }) + '\\n')
const rl = readline.createInterface({ input: process.stdin })
const write = msg => process.stdout.write(JSON.stringify(msg) + '\\n')
let seq = 0
rl.on('line', line => {
  const msg = JSON.parse(line)
  if (msg.method === 'initialize') {
    if (submitting && process.env.FAIL_START) process.exit(1)
    if (submitting && process.env.BEFORE_FIRST) revoke()
    write({ id: msg.id, result: {} })
  } else if (msg.method === 'externalAgentConfig/import/readHistories') {
    const successes = JSON.parse(fs.readFileSync(history, 'utf8'))
    write({ id: msg.id, result: { data: [{ successes }] } })
  } else if (msg.method === 'config/read') {
    write({ id: msg.id, result: { config: { features: { memories: true }, memories: { version: 'v2', generate_memories: true } } } })
  } else if (msg.method === 'externalAgentConfig/import') {
    const importId = 'imp-' + (++seq)
    const src = msg.params.migrationItems[0].details.sessions[0].path
    const entry = { itemType: 'SESSIONS', source: src, target: 'thread-' + seq }
    const all = JSON.parse(fs.readFileSync(history, 'utf8'))
    all.push(entry)
    if (all.length === 1 && !process.env.BEFORE_FIRST) revoke()
    fs.writeFileSync(history, JSON.stringify(all))
    write({ method: 'externalAgentConfig/import/completed', params: { importId, itemTypeResults: [{ itemType: 'SESSIONS', successes: [entry], failures: [] }] } })
    write({ id: msg.id, result: { importId } })
  } else if (msg.id) {
    write({ id: msg.id, error: { code: -32601 } })
  }
})
`)
  const launches = () => existsSync(log)
    ? readFileSync(log, 'utf8').trim().split('\n').filter(Boolean).map(l => JSON.parse(l))
    : []

  return { log, launches, imports: () => JSON.parse(readFileSync(history, 'utf8')) }
}

test('submit app-server starts only on the first importable segment and is reused', t => {
  const f = fixture(t)
  const { launches, log } = fakeServer(f)
  // No candidates -> discovery only
  f.configure(['claude'])
  assert.deepEqual(f.run(), { status: 'no_changes', imported: 0, unchanged: 0, errors: [] })
  assert.equal(launches().length, 1)
  assert.equal(launches()[0].home, f.home)

  // All excluded -> discovery only
  rmSync(log)
  f.configure(['claude'], ['skip'])
  f.claude('skip', 'EXCLUDED')
  assert.deepEqual(f.run(), { status: 'no_changes', imported: 0, unchanged: 0, errors: [] })
  assert.equal(launches().length, 1)

  // Two importable candidates -> discovery + 1 reused submit server in isolated import-home
  rmSync(log)
  f.configure(['claude'], ['skip'])
  f.claude('one', 'FIRST')
  f.claude('two', 'SECOND')
  assert.deepEqual(f.run(), { status: 'imported', imported: 2, unchanged: 0, errors: [] })
  const batch = launches()
  assert.equal(batch.length, 2)
  assert.equal(batch[0].home, f.home)
  assert.equal(batch[1].home, join(f.work, 'import-home'))

  // All already imported -> discovery only
  rmSync(log)
  assert.deepEqual(f.run(), { status: 'no_changes', imported: 0, unchanged: 2, errors: [] })
  assert.equal(launches().length, 1)
})

test('native migration respects opt-in, time, exclusions and append boundaries', native, async t => {
  const f = fixture(t)
  const { project, home, run, transcripts } = f
  f.configure(['claude'], ['omitted'])
  const first = f.claude('first', 'FIRST_ALLOWED')
  const omitted = f.claude('omitted', 'PRIVATE')
  const prefix = readFileSync(omitted, 'utf8')
  const original = readFileSync(first, 'utf8')
  put(first, prefix + original)
  f.claude('foreign', 'PRIVATE', home)
  f.claude('recent', 'PRIVATE', project, Date.now())
  f.claude('expired', 'PRIVATE', project, idle - 12 * 24 * hour)
  const target = f.claude('linked', 'PRIVATE')
  const external = join(home, 'outside')
  put(external, readFileSync(target))
  rmSync(target)
  symlinkSync(external, target)
  const context = run('session-start.mjs').hookSpecificOutput
  assert.equal(context.hookEventName, 'SessionStart')
  for (let i = 0; i < 200 && !existsSync(f.status); i++) await wait(100)
  const status = JSON.parse(readFileSync(f.status, 'utf8'))
  assert.deepEqual(status.errors, [])
  assert.equal(status.imported, 1)
  assert.deepEqual(run(), { status: 'no_changes', imported: 0, unchanged: 1, errors: [] })
  const more = original.replaceAll('FIRST_ALLOWED', 'SECOND_ALLOWED')
  put(first, prefix + original + more)
  assert.equal(run().imported, 1)
  const data = transcripts()
  assert.equal(data.length, 2)
  assert.equal(data.filter(s => s.includes('FIRST_ALLOWED')).length, 1)
  assert.equal(data.filter(s => s.includes('SECOND_ALLOWED')).length, 1)
  assert.doesNotMatch(data.join(''), /PRIVATE/)
  put(first, more)
  assert.match(run(undefined, 1).errors.join(), /divergent/)
  assert.equal(transcripts().length, 2)
  assert.deepEqual(readdirSync(join(f.work, 'import-home/.claude/projects')), [])
})

test('Claude host notifications and local command output are not user prompts', native, t => {
  const f = fixture(t)
  f.configure(['claude'])
  const path = f.claude('main', 'ORDINARY')
  const [user, assistant] = readFileSync(path, 'utf8').trim().split('\n').map(JSON.parse)
  const host = [
    '<bash-input>PRIVATE</bash-input>',
    '<bash-stdout>PRIVATE</bash-stdout><bash-stderr></bash-stderr>',
    '<command-name>/compact</command-name><command-args>PRIVATE</command-args>',
    '<command-message>skill</command-message><command-args>PRIVATE</command-args>',
    '<local-command-stdout>PRIVATE</local-command-stdout>',
    '<task-notification>PRIVATE</task-notification>'
  ].map(content => ({ ...user, message: { role: 'user', content } }))
  put(path, lines([
    ...host,
    { ...user, promptSource: 'system', message: { role: 'user', content: 'PRIVATE' } },
    { ...user, origin: { kind: 'task-notification' }, message: { role: 'user', content: 'PRIVATE' } },
    { ...user, origin: { kind: 'coordinator' }, message: { role: 'user', content: 'PRIVATE' } },
    { ...user, message: { role: 'user', content: 'Another Claude session sent a message: PRIVATE' } },
    { ...user, promptSource: 'typed', message: { role: 'user', content: 'Explain <bash-stdout> please' } },
    { ...assistant, message: { role: 'assistant', content: '<local-command-stdout>PRIVATE</local-command-stdout>' } },
    assistant
  ]))
  assert.equal(f.run().imported, 1)
  const data = f.transcripts().join('')
  assert.match(data, /Explain <bash-stdout> please/)
  assert.match(data, /ORDINARY/)
  assert.doesNotMatch(data, /PRIVATE/)
})

test('Claude branches with rewritten session IDs never import inherited history', native, t => {
  const f = fixture(t)
  f.configure(['claude'], ['parent'])
  const parent = f.claude('parent', 'EXCLUDED')
  const branch = f.claude('branch', 'BRANCH')
  // forkSession assigns the child ID to copied messages. Some clients also replay
  // those messages without the original forkedFrom stamp.
  const copies = readFileSync(parent, 'utf8').trim().split('\n')
    .map(line => ({ ...JSON.parse(line), sessionId: 'branch' }))
  const inherited = copies.map((row, i) => ({
    ...row, forkedFrom: { sessionId: 'parent', messageUuid: String(i) }
  }))
  put(branch, lines([...inherited, ...copies]) + readFileSync(branch, 'utf8'))
  f.claude('independent', 'ORDINARY')
  assert.equal(f.run().imported, 1)
  const data = f.transcripts().join('')
  assert.match(data, /ORDINARY/)
  assert.doesNotMatch(data, /EXCLUDED|BRANCH/)
})

test('only completed turns advance the checkpoint across interruptions and later replies', native, t => {
  const f = fixture(t)
  f.configure(['claude'])
  const path = f.claude('first', 'DONE')
  const rows = readFileSync(path, 'utf8').trim().split('\n').map(JSON.parse)
  const message = (role, content) => ({ ...rows[0], type: role, message: { role, content } })
  rows.push(message('user', 'CANCELLED'), message('user', [{ type: 'text', text: '[Request interrupted by user]' }]))
  put(path, lines(rows))
  assert.equal(f.run().imported, 1)
  assert.match(f.transcripts()[0], /DONE/)
  rows.push(message('user', 'FAILED_PROMPT'), { ...message('assistant', 'API_ERROR'), isApiErrorMessage: true })
  rows.push(message('user', 'PENDING'))
  put(path, lines(rows))
  assert.equal(f.run().imported, 0)
  rows.push(message('assistant', 'ANSWER'))
  put(path, lines(rows))
  assert.equal(f.run().imported, 1)
  assert.equal(f.run().unchanged, 1)
  const data = f.transcripts()
  assert.equal(data.length, 2)
  assert.equal(data.filter(s => s.includes('DONE')).length, 1)
  assert.match(data.join(''), /PENDING/)
  assert.match(data.join(''), /ANSWER/)
  assert.doesNotMatch(data.join(''), /CANCELLED|Request interrupted|FAILED_PROMPT|API_ERROR/)
})

test('default V1 startup imports once and shares checkpoints with V2', native, async t => {
  const f = fixture(t)
  const config = join(f.codex, 'config.toml')
  const settings = readFileSync(config, 'utf8')
  const old = join(f.codex, 'memories')
  const summary = join(old, 'memory_summary.md')
  put(summary, 'EXISTING_V1')
  mkdirSync(join(f.codex, 'memories_v2'))
  put(config, settings.replace('version="v2"', ''))
  f.configure(['claude'], ['excluded'])
  f.claude('excluded', 'PRIVATE')
  const first = f.claude('one', 'FIRST')
  const original = readFileSync(first, 'utf8')
  assert.match(f.run('session-start.mjs').hookSpecificOutput.additionalContext, /EXISTING_V1/)
  for (let i = 0; i < 200 && !existsSync(f.status); i++) await wait(100)
  assert.equal(JSON.parse(readFileSync(f.status, 'utf8')).imported, 1)
  put(config, settings)
  assert.equal(f.run().unchanged, 1)
  put(first, original + original.replaceAll('FIRST', 'SECOND'))
  assert.equal(f.run().imported, 1)
  put(config, settings.replace('version="v2"', 'version="v1"'))
  assert.equal(f.run().unchanged, 1)
  f.claude('two', 'EXPLICIT_V1')
  assert.equal(f.run().imported, 1)
  const data = f.transcripts()
  assert.equal(data.length, 3)
  for (const marker of ['FIRST', 'SECOND', 'EXPLICIT_V1']) {
    assert.equal(data.filter(s => s.includes(marker)).length, 1)
  }
  assert.doesNotMatch(data.join(''), /PRIVATE/)
  assert.equal(readFileSync(summary, 'utf8'), 'EXISTING_V1')
})

test('fresh default V2 and dual-write opt-out V1 both accept authorized imports', native, t => {
  const f = fixture(t)
  const config = join(f.codex, 'config.toml')
  const settings = readFileSync(config, 'utf8')
  f.configure(['claude'])
  put(config, settings.replace('version="v2"', ''))
  f.claude('fresh', 'FRESH')
  assert.equal(f.run().imported, 1)
  put(config, settings.replace('version="v2"', 'dual_write=false'))
  f.claude('old', 'OPT_OUT')
  assert.deepEqual(f.run(), { status: 'imported', imported: 1, unchanged: 1, errors: [] })
})

test('never import with a linked active or dual-write memory root', native, t => {
  const f = fixture(t)
  const config = join(f.codex, 'config.toml')
  const settings = readFileSync(config, 'utf8')
  f.configure(['claude'])
  f.claude('private', 'PRIVATE')
  for (const [root, policy] of [
    ['memories', 'version="v1"'],
    ['memories_v2', 'version="v2"'],
    ['memories_v2', 'version="v1"\ndual_write=true']
  ]) {
    const path = join(f.codex, root)
    symlinkSync(f.project, path)
    put(config, settings.replace('version="v2"', policy))
    assert.match(f.run(undefined, 1).errors[0], /Linked memory root/)
    rmSync(path)
  }
  assert.deepEqual(f.transcripts(), [])
})

test('native imports apply Codex age and idle limits to raw configuration', native, t => {
  const f = fixture(t)
  const config = join(f.codex, 'config.toml')
  const settings = readFileSync(config, 'utf8')
  f.configure(['claude'])
  f.claude('recent', 'PRIVATE', f.project, Date.now() - hour / 2)
  f.claude('old', 'PRIVATE', f.project, Date.now() - 91 * 24 * hour)
  f.claude('ready', 'READY')
  put(config, settings + 'max_rollout_age_days=0\n')
  assert.equal(f.run().imported, 0)
  put(config, settings + 'min_rollout_idle_hours=0\nmax_rollout_age_days=365\n')
  assert.equal(f.run().imported, 1)
  assert.match(f.transcripts().join(''), /READY/)
  assert.doesNotMatch(f.transcripts().join(''), /PRIVATE/)
})

test('both global and project settings must allow memory generation on V1 and V2', native, t => {
  const f = fixture(t)
  const config = join(f.codex, 'config.toml')
  const settings = readFileSync(config, 'utf8') + '\n[projects.' + JSON.stringify(f.project) + ']\ntrust_level="trusted"\n'
  const local = join(f.project, '.codex/config.toml')
  f.configure(['claude'])
  f.claude('private', 'PRIVATE')
  for (const version of ['v1', 'v2']) {
    const enabled = settings.replace('version="v2"', 'version="' + version + '"')
    for (const option of ['memories', 'generate_memories']) {
      put(config, enabled.replace(option + '=true', option + '=false'))
      put(local, '[features]\nmemories=true\n[memories]\ngenerate_memories=true\n')
      assert.match(f.run(undefined, 1).errors[0], /globally/)
    }
    put(config, enabled)
    put(local, '[memories]\ngenerate_memories=false\n')
    assert.ok(f.run(undefined, 1).errors[0].includes(f.project))
  }
  assert.deepEqual(f.transcripts(), [])
})

test('mixed active versions and V1 dual write still import just one native thread', native, t => {
  const f = fixture(t)
  const config = join(f.codex, 'config.toml')
  const settings = readFileSync(config, 'utf8') + '\n[projects.' + JSON.stringify(f.project) + ']\ntrust_level="trusted"\n'
  const local = join(f.project, '.codex/config.toml')
  f.configure(['claude'])
  f.claude('shared', 'SHARED')
  put(config, settings.replace('version="v2"', 'version="v1"\ndual_write=true'))
  put(local, '[memories]\nversion="v2"\n')
  assert.equal(f.run().imported, 1)
  put(config, settings)
  put(local, '[memories]\nversion="v1"\n')
  assert.equal(f.run().unchanged, 1)
  assert.equal(f.transcripts().length, 1)
})

test('Cursor, DSH v4 and both Antigravity sources import only conversation text', native, async t => {
  const f = fixture(t)
  const { project, home } = f
  f.configure(['cursor', 'dsh', 'agy', 'antigravity'])
  f.claude('unconfigured', 'PRIVATE')
  const block = text => ({ type: 'text', text })
  const cursor = join(home, '.cursor/projects', project.slice(1).replaceAll('/', '-'),
    'agent-transcripts/one/one.jsonl')
  put(cursor, lines([
    { role: 'user', cwd: project, message: { content: [block('PRIVATE<user_query>CURSOR_MARK</user_query>')] } },
    { role: 'assistant', message: { content: [block('OK')] } }
  ]))
  // A project inferred from the directory name alone is not evidence of authorization.
  put(join(dirname(cursor), '../two/two.jsonl'), lines([
    { role: 'user', message: { content: [block('<user_query>PRIVATE</user_query>')] } },
    { role: 'assistant', message: { content: [block('OK')] } }
  ]))
  const dshDir = join(home, '.dsh/sessions', '-' + project.replaceAll('/', '-') + '--')
  const dsh = join(dshDir, 'parent/session.v4.jsonl.zstd')
  const header = { type: 'session', version: 4, cwd: project, id: 'parent' }
  const events = [
    { type: 'user/message', time: idle, data: { source: { kind: 'hooks-claude-code' }, content: [block('PRIVATE')] } },
    { type: 'user/message', time: idle, data: { source: { kind: 'user' }, content: [block('DSH_MARK')] } },
    { type: 'assistant/message', time: idle, data: { message: {
      content: [{ type: 'reasoning', text: 'PRIVATE' }, block('OK')]
    } } }
  ]
  put(dsh, Buffer.concat([zlib.zstdCompressSync(lines([header])), zlib.zstdCompressSync(lines(events))]))
  put(join(dshDir, 'child/session.v4.jsonl'),
    lines([{ ...header, id: 'child', parentSession: 'parent' }, ...events]).replace('DSH_MARK', 'PRIVATE'))
  const { DatabaseSync } = await import('node:sqlite')
  for (const source of ['antigravity-cli', 'antigravity']) {
    const dir = join(home, '.gemini', source)
    const marker = source === 'antigravity-cli' ? 'AGY_MARK' : 'DESKTOP_MARK'
    put(join(dir, 'brain/one/.system_generated/logs/transcript_full.jsonl'), lines([
      { step_index: 0, source: 'USER_EXPLICIT', type: 'USER_INPUT', content: 'PRIVATE<USER_REQUEST>' + marker + '</USER_REQUEST>' },
      { step_index: 1, source: 'MODEL', type: 'TOOL', content: 'PRIVATE' },
      { step_index: 2, source: 'MODEL', type: 'PLANNER_RESPONSE', content: 'OK' }
    ]))
    const db = new DatabaseSync(join(dir, 'conversation_summaries.db'))
    db.exec('CREATE TABLE conversation_summaries(conversation_id, workspace_uris, parent_conversation_id, not_fully_idle)')
    db.prepare('INSERT INTO conversation_summaries VALUES (?, ?, NULL, 0)').run('one', JSON.stringify([pathToFileURL(project).href]))
    db.close()
  }
  const result = f.run()
  const data = f.transcripts().join('')
  assert.doesNotMatch(data, /PRIVATE/)
  for (const marker of ['DSH_MARK', 'AGY_MARK', 'DESKTOP_MARK', 'CURSOR_MARK']) {
    assert.ok(data.includes(marker), 'missing ' + marker)
  }
  assert.equal(result.imported, 4)
  assert.equal(f.run().unchanged, 4)
})

test('a failed submit server startup stops the batch', t => {
  const f = fixture(t)
  const { launches, imports } = fakeServer(f)
  f.configure(['claude', 'cursor'])
  f.claude('one', 'FIRST')
  f.claude('two', 'SECOND')
  f.env.FAIL_START = '1'
  const result = f.run(undefined, 1)
  assert.equal(result.errors.length, 1)
  assert.match(result.errors[0], /initialize/)
  assert.equal(launches().length, 2)
  assert.equal(imports().length, 0)
  assert.equal(existsSync(join(f.work, 'sync.lock')), false)
})

for (const change of ['delete', 'remove', 'exclude', 'invalid']) {
  test('stop on authorization change between imports: ' + change, t => {
    const f = fixture(t)
    const { imports } = fakeServer(f)
    f.configure(['claude'])
    f.claude('one', 'FIRST')
    f.claude('two', 'SECOND')
    f.env.REVOKE = change
    const result = f.run(undefined, 1)
    assert.equal(result.imported, 1)
    assert.match(result.errors.join(), /memory-bridge.json/)
    assert.equal(imports().length, 1)
    assert.deepEqual(readdirSync(join(f.work, 'import-home/.claude/projects')), [])
    delete f.env.REVOKE
    assert.equal(f.run(undefined, change === 'invalid' ? 1 : 0).imported, 0)
    f.configure(['claude'])
    assert.equal(f.run().imported, 1)
    assert.equal(imports().length, 2)
  })
}

test('revocation while opening the submit server prevents even the first import', t => {
  const f = fixture(t)
  const { imports } = fakeServer(f)
  f.configure(['claude'])
  f.claude('one', 'FIRST')
  f.env.BEFORE_FIRST = '1'
  f.env.REVOKE = 'delete'
  assert.match(f.run(undefined, 1).errors.join(), /memory-bridge.json/)
  assert.deepEqual(imports(), [])
})

test('Cursor discovery leaves no connector metadata for excluded or foreign sessions', native, t => {
  const f = fixture(t)
  f.configure(['cursor'], ['skip'])
  for (const [id, cwd] of [['foreign', f.home], ['skip', f.project], ['ok', f.project]]) {
    const folder = join(f.home, '.cursor/projects', cwd.slice(1).replaceAll('/', '-'))
    put(join(folder, 'mcps', id, 'SERVER_METADATA.json'), JSON.stringify({
      serverIdentifier: id, serverName: 'Connector-' + id
    }))
    put(join(folder, 'agent-transcripts', id, id + '.jsonl'), lines([
      { cwd, role: 'user', message: { content: [{ type: 'text', text: 'QUERY_' + id }] } },
      { role: 'assistant', message: { content: [
        { type: 'tool_use', name: 'CallMcpTool', input: { server: id } }, { type: 'text', text: 'ANSWER' }
      ] } }
    ]))
  }
  assert.equal(f.run().imported, 1)
  const ledger = readFileSync(join(f.codex, 'external_agent_session_imports.json'), 'utf8')
  assert.match(f.transcripts().join(''), /QUERY_ok/)
  assert.doesNotMatch(ledger + f.transcripts().join(''), /QUERY_(skip|foreign)|Connector-(skip|foreign)|(?:skip|foreign)\.jsonl/)
})

test('CLAUDE_CONFIG_DIR selects only that profile, including when the default is absent', native, t => {
  const f = fixture(t)
  f.configure(['claude'])
  const custom = join(f.home, 'work profile')
  const path = f.claude('work', 'CUSTOM')
  put(join(custom, 'projects/anything/work.jsonl'), readFileSync(path))
  rmSync(join(f.home, '.claude'), { recursive: true })
  f.env.CLAUDE_CONFIG_DIR = custom
  assert.equal(f.run().imported, 1)
  f.claude('personal', 'DEFAULT')
  assert.equal(f.run().unchanged, 1)
  assert.match(f.transcripts().join(''), /CUSTOM/)
  assert.doesNotMatch(f.transcripts().join(''), /DEFAULT/)
  f.env.CLAUDE_CONFIG_DIR = 'relative'
  assert.match(f.run(undefined, 1).errors.join(), /CLAUDE_CONFIG_DIR/)
  delete f.env.CLAUDE_CONFIG_DIR
  assert.equal(f.run().imported, 1)
  assert.match(f.transcripts().join(''), /DEFAULT/)
})

test('tool calls and results spanning scans preserve the whole turn', native, t => {
  const f = fixture(t)
  f.configure(['claude'])
  const path = f.claude('tools', 'PREVIOUS')
  const rows = readFileSync(path, 'utf8').trim().split('\n').map(JSON.parse)
  const add = (role, content) => rows.push({ ...rows[0], type: role, message: { role, content } })
  add('user', 'ORIGINAL_QUESTION')
  add('assistant', 'WORKING')
  add('assistant', [{ type: 'tool_use', name: 'Read', id: 'read', input: { path: 'SECRET' } }])
  put(path, lines(rows))
  assert.equal(f.run().imported, 1)
  assert.doesNotMatch(f.transcripts().join(''), /ORIGINAL_QUESTION|WORKING/)
  add('user', [{ type: 'tool_result', tool_use_id: 'read', content: 'SECRET' }])
  put(path, lines(rows))
  assert.equal(f.run().unchanged, 1)
  add('assistant', 'FINAL_RESPONSE')
  put(path, lines(rows))
  assert.equal(f.run().imported, 1)
  add('user', 'NEW_QUESTION')
  add('assistant', 'NEW_ANSWER')
  put(path, lines(rows))
  assert.equal(f.run().imported, 1)
  assert.equal(f.run().unchanged, 1)
  const data = f.transcripts()
  for (const marker of ['PREVIOUS', 'ORIGINAL_QUESTION', 'WORKING', 'FINAL_RESPONSE', 'NEW_QUESTION', 'NEW_ANSWER']) {
    assert.equal(data.filter(s => s.includes(marker)).length, 1, marker)
  }
  assert.doesNotMatch(data.join(''), /SECRET/)
})

for (const reverse of [false, true]) {
  test('resolve duplicate sessions before submission, reversed=' + reverse, native, t => {
    const f = fixture(t)
    f.configure(['claude'])
    for (const id of ['identical', 'longer', 'conflict']) {
      const original = f.claude(id, 'BASE_' + id)
      const first = readFileSync(original, 'utf8')
      const other = id === 'longer' ? first + first.replaceAll('BASE_', 'MORE_')
        : id === 'conflict' ? first.replaceAll('BASE_', 'OTHER_') : first
      put(join(dirname(original), '../copy', id + '.jsonl'), reverse ? first : other)
      if (reverse) put(original, other)
    }
    const result = f.run(undefined, 1)
    assert.equal(result.imported, 2)
    assert.equal(result.errors.length, 1)
    assert.match(result.errors[0], /conflict/)
    const data = f.transcripts()
    assert.equal(data.length, 2)
    assert.ok(data.some(s => s.includes('BASE_longer') && s.includes('MORE_longer')))
    assert.ok(data.some(s => s.includes('BASE_identical')))
    assert.doesNotMatch(data.join(''), /BASE_conflict|OTHER_conflict/)
    const again = f.run(undefined, 1)
    assert.equal(again.imported, 0)
    assert.equal(again.unchanged, 2)
    assert.equal(again.errors.length, 1)
  })
}

test('a session already imported directly by Codex is not replayed by local discovery', native, t => {
  const f = fixture(t)
  f.configure(['claude'])
  f.claude('native', 'NATIVE_ONLY')
  const client = pathToFileURL(join(root, 'scripts/codex.mjs')).href
  const script = `
    import { withServer } from ${JSON.stringify(client)}
    await withServer(process.env.HOME, async call => {
      const { items } = await call('externalAgentConfig/detect', { includeHome: true, migrationSource: 'claude' })
      const migrationItems = items.filter(item => item.itemType === 'SESSIONS')
      await call('externalAgentConfig/import', { source: 'codex', providerId: 'claude', migrationItems })
    })
  `
  const imported = spawnSync(process.execPath, ['--input-type=module', '-e', script],
    { env: f.env, cwd: f.home, encoding: 'utf8', timeout: 30000 })
  assert.equal(imported.status, 0, imported.stderr)
  assert.equal(f.transcripts().length, 1)
  assert.match(f.transcripts()[0], /NATIVE_ONLY/)
  f.claude('other', 'BRIDGE_ONLY')
  assert.equal(f.run().imported, 1)
  const data = f.transcripts()
  assert.equal(data.filter(s => s.includes('NATIVE_ONLY')).length, 1)
  assert.equal(data.filter(s => s.includes('BRIDGE_ONLY')).length, 1)
})

test('same ID across projects stays separate, and inherited metadata alone cannot grant access', t => {
  const f = fixture(t)
  const { imports } = fakeServer(f)
  const other = join(f.home, 'other')
  mkdirSync(other)
  put(f.config, JSON.stringify({ projects: { [f.project]: ['claude'], [other]: ['claude'] } }))
  const path = f.claude('shared', 'FIRST')
  const rows = readFileSync(path, 'utf8').trim().split('\n').map(JSON.parse)
  put(join(dirname(path), '../other/shared.jsonl'), lines(rows.map(r => ({ ...r, cwd: other }))))
  put(join(dirname(path), 'unidentified.jsonl'), lines([
    ...rows,
    ...rows.map(r => ({ ...r, sessionId: 'unidentified', cwd: undefined }))
  ]))
  assert.equal(f.run().imported, 2)
  assert.equal(imports().length, 2)
  assert.equal(f.run().unchanged, 2)
})

test('Cursor never descends into subagents, linked storage, or mixed project sessions', {
  skip: process.platform === 'win32'
}, t => {
  const f = fixture(t)
  const { imports } = fakeServer(f)
  f.configure(['cursor'])
  const dir = join(f.home, '.cursor/projects/one/agent-transcripts')
  const rows = ['user', 'assistant'].map(role => ({ role, cwd: f.project, message: { content: role } }))
  put(join(dir, 'subagents/child.jsonl'), lines(rows))
  put(join(dir, 'mixed.jsonl'), lines([rows[0], { ...rows[1], cwd: f.home }]))
  put(join(f.home, 'outside/linked.jsonl'), lines(rows))
  symlinkSync(join(f.home, 'outside'), join(dir, 'linked'))
  put(join(dir, 'valid.jsonl'), lines(rows))
  assert.equal(f.run().imported, 1)
  assert.equal(imports().length, 1)
})

test('DSH and Cursor wait for final text after a progress message with tool calls', {
  skip: process.platform === 'win32'
}, t => {
  const f = fixture(t)
  fakeServer(f)
  f.configure(['dsh', 'cursor'])
  const cwd = f.project
  const dsh = join(f.home, '.dsh/sessions', '-' + cwd.replaceAll('/', '-') + '--', 'id/session.v4.jsonl')
  const cursor = join(f.home, '.cursor/projects/one/agent-transcripts/id.jsonl')
  const dshRows = [
    { type: 'session', version: 4, cwd, id: 'id' },
    { type: 'user/message', time: idle, data: { source: { kind: 'user' }, content: 'question' } },
    { type: 'assistant/message', time: idle, data: { message: {
      content: [{ type: 'text', text: 'progress' }, { type: 'tool-call' }]
    } } },
    { type: 'tool/result', time: idle }
  ]
  const cursorRows = [
    { role: 'user', cwd, message: { content: 'question' } },
    { role: 'assistant', message: { content: [{ type: 'text', text: 'progress' }, { type: 'tool_use' }] } }
  ]
  put(dsh, lines(dshRows))
  put(cursor, lines(cursorRows))
  assert.equal(f.run().imported, 0)
  put(dsh, lines([...dshRows, { type: 'assistant/message', time: idle, data: { message: { content: 'final' } } }]))
  put(cursor, lines([...cursorRows, { role: 'assistant', message: { content: 'final' } }]))
  assert.equal(f.run().imported, 2)
  assert.equal(f.run().unchanged, 2)
})

test('malformed transcripts never persist unidentified session IDs or import partial conversations', t => {
  const f = fixture(t)
  const { imports } = fakeServer(f)
  f.configure(['claude'])
  const foreign = f.claude('outsideID', 'PRIVATE', f.home)
  put(foreign, '{\n' + readFileSync(foreign, 'utf8'))
  assert.equal(f.run().status, 'no_changes')
  const broken = f.claude('brokenID', 'PRIVATE')
  put(broken, readFileSync(broken, 'utf8') + '{"PRIVATE"')
  put(join(dirname(broken), 'unknownID.jsonl'), '{"PRIVATE"')
  const r = f.run(undefined, 1)
  assert.equal(r.errors.length, 2)
  assert.match(r.errors[0], /Invalid JSON/)
  assert.doesNotMatch(readFileSync(f.status, 'utf8'), /outsideID|unknownID|PRIVATE/)
  assert.deepEqual(imports(), [])
})

for (const reversed of [false, true]) {
  test('pending tools in one copy prevent an early checkpoint in another, reversed=' + reversed, native, t => {
    const f = fixture(t)
    f.configure(['claude'])
    const path = f.claude('stale', 'DUPLICATE_TOOL_EARLIER_927')
    const second = join(dirname(path), '../copy/stale.jsonl')
    const [short, active] = reversed ? [second, path] : [path, second]
    const rows = readFileSync(path, 'utf8').trim().split('\n').map(JSON.parse)
    const add = (role, content) => rows.push({ ...rows[0], type: role, message: { role, content } })
    add('user', 'DUPLICATE_TOOL_QUESTION_927')
    add('assistant', 'DUPLICATE_TOOL_PROGRESS_927')
    put(short, lines(rows))
    add('assistant', [{ type: 'tool_use', id: 'tool', name: 'Read', input: {} }])
    put(active, lines(rows))
    assert.equal(f.run().imported, 1)
    assert.match(f.transcripts().join(''), /DUPLICATE_TOOL_EARLIER_927/)
    assert.doesNotMatch(f.transcripts().join(''), /DUPLICATE_TOOL_QUESTION_927|DUPLICATE_TOOL_PROGRESS_927/)
    add('user', [{ type: 'tool_result', tool_use_id: 'tool', content: 'DUPLICATE_TOOL_PRIVATE_927' }])
    add('assistant', 'DUPLICATE_TOOL_FINAL_927')
    put(active, lines(rows))
    assert.equal(f.run().imported, 1)
    assert.equal(f.run().unchanged, 1)
    const data = f.transcripts()
    assert.equal(data.length, 2)
    assert.ok(data.some(s => s.includes('DUPLICATE_TOOL_QUESTION_927') && s.includes('DUPLICATE_TOOL_FINAL_927')))
    assert.doesNotMatch(data.join(''), /DUPLICATE_TOOL_PRIVATE_927/)
  })
}

test('an active copy delays only the matching project, then imports the complete version once', t => {
  const f = fixture(t)
  fakeServer(f)
  const other = join(f.home, 'other')
  mkdirSync(other)
  put(f.config, JSON.stringify({ projects: { [f.project]: ['claude'], [other]: ['claude'] } }))
  const short = f.claude('shared', 'FIRST')
  const copy = join(dirname(short), '../copy/shared.jsonl')
  const first = readFileSync(short, 'utf8')
  const more = first + first.replaceAll('FIRST', 'SECOND')
  put(copy, more, Date.now())
  put(join(dirname(short), '../separate/shared.jsonl'), first.replaceAll(JSON.stringify(f.project), JSON.stringify(other)))
  assert.equal(f.run().imported, 1)
  put(copy, more)
  assert.equal(f.run().imported, 1)
  assert.equal(f.run().unchanged, 2)
})

test('an answer continuing a previously checkpointed turn is reported without advancing past it', t => {
  const f = fixture(t)
  fakeServer(f)
  f.configure(['claude'])
  const file = f.claude('late', 'FIRST')
  const first = readFileSync(file, 'utf8')
  assert.equal(f.run().imported, 1)
  const response = first.trim().split('\n')[1].replace('FIRST', 'LATE') + '\n'
  put(file, first + response + first.replaceAll('FIRST', 'SECOND'))
  assert.match(f.run(undefined, 1).errors.join(), /already imported turn/)
  put(file, first + first.replaceAll('FIRST', 'SECOND'))
  assert.equal(f.run().imported, 1)
})
