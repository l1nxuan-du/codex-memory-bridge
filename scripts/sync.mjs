// Run once at session startup, or explicitly from a scheduler. No model turns here.
import { createHash } from 'node:crypto'
import { homedir } from 'node:os'
import { basename, dirname, isAbsolute, join, resolve } from 'node:path'
import {
  lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync,
  renameSync, rmdirSync, unlinkSync, writeFileSync
} from 'node:fs'
import { codexHome, memoryRoot, v2Root, syncConfig } from './paths.mjs'
import { openServer, withServer } from './codex.mjs'
import { candidates, messages, sources } from './sources.mjs'

const args = process.argv.slice(2)
if (args.length > 1 || (args.length === 1 && args[0] !== '--background')) {
  console.error('Usage: node scripts/sync.mjs [--background]')
  process.exit(1)
}

const work = join(codexHome, 'memory-bridge')
const background = args[0] === '--background'
const hour = 3600_000
const stat = path => lstatSync(path, { throwIfNoEntry: false })
const hash = value => createHash('sha256').update(JSON.stringify(value)).digest('hex')
const report = { status: 'no_changes', imported: 0, unchanged: 0, errors: [] }

function authorization() {
  const info = stat(syncConfig)
  if (!info) return
  if (!info.isFile()) throw new Error('Expected a regular memory-bridge.json')
  return readFileSync(syncConfig, 'utf8')
}

class AuthorizationChanged extends Error {}

function settings() {
  const snapshot = authorization()
  if (snapshot === undefined) return
  const config = JSON.parse(snapshot)
  const { projects, exclude = [] } = config
  if (!projects || typeof projects !== 'object' || Array.isArray(projects) ||
      Object.keys(config).some(k => !['projects', 'exclude'].includes(k)) ||
      !Array.isArray(exclude) || exclude.some(id => typeof id !== 'string')) {
    throw new Error('Invalid memory-bridge.json')
  }
  const allowed = new Map()
  for (const [cwd, names] of Object.entries(projects)) {
    if (!isAbsolute(cwd) || !Array.isArray(names)) throw new Error('Expected absolute project paths and source lists')
    for (const source of names) {
      if (!sources.includes(source)) throw new Error('Unknown session source')
      if (!allowed.has(source)) allowed.set(source, new Set())
      allowed.get(source).add(resolve(cwd))
    }
  }
  function check() {
    try {
      if (authorization() === snapshot) return
    } catch { /* Fail closed if the file is no longer readable. */ }
    throw new AuthorizationChanged('memory-bridge.json changed or became unavailable. Stopped this scan')
  }
  return { allowed, exclude: new Set(exclude), check }
}

function directory(path) {
  mkdirSync(path, { recursive: true, mode: 0o700 })
  if (!stat(path).isDirectory()) throw new Error('Unsafe sync directory')
  return realpathSync(path)
}

// Store the source identity and prefix in the native import history via the
// staged filename. No private conversation database or local transcript cache.
async function checkpoints(call, stage) {
  const { data } = await call('externalAgentConfig/import/readHistories')
  const previous = new Map()
  const direct = new Set()
  for (const { successes } of data) {
    for (const { itemType, source, target } of successes) {
      if (itemType !== 'SESSIONS' || !target || !source) continue
      // Direct native imports have no bridge prefix. Leave their future
      // updates with the importer that owns the original transcript path.
      if (dirname(source) !== stage) {
        direct.add(resolve(source))
        continue
      }
      const parts = /^([a-f0-9]{64})-(\d+)-([a-f0-9]{64})\.jsonl$/.exec(basename(source))
      if (!parts) continue
      const [, key, size, digest] = parts
      const count = Number(size)
      if (count > (previous.get(key)?.count ?? 0)) previous.set(key, { count, digest })
    }
  }
  return { previous, direct }
}

// Hold paths, not conversation bodies, across the scan. Different project
// folders can contain copies of the same session, or unrelated IDs can match.
async function groups(source, projects, exclude) {
  const byId = new Map()
  for await (const file of candidates(source, projects)) {
    if (exclude.has(file.id)) continue
    if (!byId.has(file.id)) byId.set(file.id, [])
    byId.get(file.id).push(file)
  }
  return byId
}

function conversations(source, files, projects, direct) {
  const byProject = new Map()
  for (const file of files) {
    const info = stat(file.path)
    if (!info?.isFile()) continue
    // An active sibling may supersede an idle copy. Check its project
    // before suppressing the old copy, without importing the active file.
    const eligible = new Map([...projects].filter(([, { after, before }]) =>
      info.mtimeMs >= after && (files.length > 1 || info.mtimeMs <= before)))
    if (!eligible.size || (file.cwd && !eligible.has(file.cwd))) continue
    const parsed = messages({ ...file, source, stat: info }, eligible)
    if (!parsed?.rows.length) continue
    const { cwd, rows, complete = rows.length } = parsed
    const { before, after } = eligible.get(cwd)
    const last = rows.at(-1).time
    if (Number.isFinite(last) && last < after) continue
    if (info.mtimeMs > before || last > before || (direct.size && direct.has(realpathSync(file.path)))) {
      byProject.set(cwd, null)
      continue
    }
    const other = byProject.get(cwd)
    if (other === null || other?.conflict) continue
    if (other) {
      const common = Math.min(other.rows.length, rows.length)
      if (hash(other.rows.slice(0, common)) !== hash(rows.slice(0, common))) {
        byProject.set(cwd, { cwd, conflict: true })
        continue
      }
      // Text can match exactly even when one copy has a pending tool.
      // Keep the stricter boundary on a tie, until a longer reply arrives.
      if (other.rows.length > rows.length ||
          (other.rows.length === rows.length && other.complete <= complete)) continue
    }
    byProject.set(cwd, { cwd, rows, complete, mtimeMs: info.mtimeMs })
  }
  return [...byProject.values()].filter(Boolean)
}

function segment(source, id, { cwd, rows, complete, mtimeMs, conflict }, previous) {
  if (conflict) throw new Error('Divergent copies of the same conversation. Skipping import')
  rows.length = complete
  while (rows.at(-1)?.role === 'user') rows.pop()
  if (!rows.length) return
  const key = hash([source, cwd, id])
  const prior = previous.get(key)
  if (prior && hash(rows.slice(0, prior.count)) !== prior.digest) {
    throw new Error('Previously imported conversation changed. Skipping divergent history')
  }
  const delta = rows.slice(prior?.count ?? 0)
  if (!delta.length) {
    report.unchanged++
    return
  }
  // A new thread gives the suffix its own extraction watermark. Never replay
  // old turns or synthesize a user turn for a trailing assistant-only fragment.
  if (prior && delta[0].role !== 'user') {
    throw new Error('Reply continues an already imported turn. Cannot import without replaying it')
  }
  const first = delta.findIndex(row => row.role === 'user')
  if (first < 0) return
  const name = key + '-' + rows.length + '-' + hash(rows) + '.jsonl'
  const body = delta.slice(first).map(({ role, body, time }) => JSON.stringify({
    cwd, type: role, timestamp: new Date(Number.isFinite(time) ? time : mtimeMs).toISOString(),
    message: { role, content: body }
  })).join('\n') + '\n'
  return { name, body, cwd }
}

function* segments(source, filesById, projects, { previous, direct }) {
  for (const [id, files] of filesById) {
    let records
    try {
      records = conversations(source, files, projects, direct)
    } catch (error) {
      // The session ID is private until the project has been verified.
      report.errors.push(source + ': ' + diagnostic(error))
      continue
    }
    for (const record of records) {
      try {
        const part = segment(source, id, record, previous)
        if (part) yield { id, part }
      } catch (error) {
        report.errors.push(source + '/' + id + ': ' + diagnostic(error))
      }
    }
  }
}

async function migrate(call, stage, source, part, check) {
  check()
  const path = join(stage, part.name)
  writeFileSync(path, part.body, { flag: 'wx', mode: 0o600 })
  try {
    check()
    const results = await call('externalAgentConfig/import', {
      source: 'codex-memory-bridge', providerId: source,
      migrationItems: [{
        itemType: 'SESSIONS', description: 'Import ' + source + ' conversation', cwd: null,
        details: { sessions: [{ path, cwd: part.cwd, title: null }], plugins: [], skills: [],
          mcpServers: [], hooks: [], subagents: [], commands: [] }
      }]
    })
    const result = results.find(r => r.itemType === 'SESSIONS')
    if (!result || result.failures.length || !result.successes.some(s => s.source === path && s.target)) {
      throw new Error('Codex did not confirm the session import')
    }
    report.imported++
  } finally {
    unlinkSync(path)
  }
}

function importProblem(config) {
  const settings = config.memories ?? {}
  if (config.features?.memories !== true || settings.generate_memories === false) {
    return 'Background imports require memory generation enabled'
  }
  // Codex may also generate V2 memories while reading V1. The imported
  // thread and its checkpoint are shared, regardless of the number of stores.
  const roots = new Set([memoryRoot(settings)])
  if (settings.dual_write === true) roots.add(v2Root)
  for (const root of roots) {
    const info = stat(root)
    if (info?.isSymbolicLink()) return 'Linked memory root'
    if (info && !info.isDirectory()) return 'Invalid memory root'
  }
}

async function sync({ allowed, exclude, check }) {
  const home = directory(join(work, 'import-home'))
  const stage = directory(join(directory(join(home, '.claude')), 'projects'))
  // Only our deterministic staging files can remain after an interrupted run.
  for (const name of readdirSync(stage)) {
    if (/^[a-f0-9]{64}-\d+-[a-f0-9]{64}\.jsonl$/.test(name)) unlinkSync(join(stage, name))
  }
  await withServer(homedir(), async discover => {
    // A trusted project cannot override a global opt-out.
    const { config: global } = await discover('config/read', { excludeOrigins: true })
    const globalProblem = importProblem(global)
    if (globalProblem) throw new Error(globalProblem + ' globally')
    const history = await checkpoints(discover, stage)
    const now = Date.now()
    const policies = new Map()
    for (const cwd of new Set([...allowed.values()].flatMap(paths => [...paths]))) {
      if (!stat(cwd)?.isDirectory()) {
        report.errors.push('Missing project directory: ' + cwd)
        continue
      }
      const { config } = await discover('config/read', { cwd, excludeOrigins: true })
      const m = config.memories ?? {}
      const problem = importProblem(config)
      if (problem) {
        report.errors.push(problem + ' for ' + cwd)
        continue
      }
      // config/read returns raw values, before Codex applies its memory limits.
      // https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/config/src/types.rs#L416-L430
      const maxDays = Math.min(90, Math.max(0, m.max_rollout_age_days ?? 10))
      const idleHours = Math.min(48, Math.max(1, m.min_rollout_idle_hours ?? 6))
      if (!maxDays) continue
      policies.set(cwd, {
        before: now - idleHours * hour,
        after: now - maxDays * 24 * hour
      })
    }
    if (!policies.size) return
    let submit
    try {
      for (const [source, configured] of allowed) {
        const projects = new Map([...policies].filter(([cwd]) => configured.has(cwd)))
        if (!projects.size) continue
        let filesById
        try {
          filesById = await groups(source, projects, exclude)
        } catch (error) {
          report.errors.push(source + ': ' + diagnostic(error))
          continue
        }
        for (const { id, part } of segments(source, filesById, projects, history)) {
          // Startup failure stops the batch. A single failed import need not.
          submit ??= await openServer(home)
          try {
            await migrate(submit.call, stage, source, part, check)
          } catch (error) {
            if (error instanceof AuthorizationChanged) throw error
            report.errors.push(source + '/' + id + ': ' + diagnostic(error))
          }
        }
      }
    } finally {
      if (submit) await submit.close()
    }
  })
}

function diagnostic(error) {
  // SyntaxError messages can include private fragments from malformed transcripts.
  return error instanceof SyntaxError ? 'Invalid JSON' : error.code ?? error.message
}

// Publish a nonempty directory atomically. A competing cleanup can only
// remove the stale PID it observed, never a replacement worker's lock.
function acquire(lock) {
  if (stat(lock)) {
    if (!stat(lock)?.isDirectory()) throw new Error('Unsafe sync lock')
    const [owner] = readdirSync(lock)
    if (owner) {
      if (!/^[1-9]\d*$/.test(owner)) throw new Error('Invalid sync lock')
      try { process.kill(Number(owner), 0); return false } catch (error) {
        if (error.code !== 'ESRCH') throw error
      }
      try { unlinkSync(join(lock, owner)) } catch (error) {
        if (error.code !== 'ENOENT') throw error
      }
    }
    // Windows requires the destination directory to be absent.
    try { rmdirSync(lock) } catch (error) {
      if (!['ENOENT', 'ENOTEMPTY'].includes(error.code)) throw error
    }
  }
  const tmp = mkdtempSync(lock + '-')
  const pid = String(process.pid)
  writeFileSync(join(tmp, pid), '')
  try {
    renameSync(tmp, lock)
    return true
  } catch (error) {
    unlinkSync(join(tmp, pid))
    rmdirSync(tmp)
    if (['EEXIST', 'ENOTEMPTY', 'EPERM'].includes(error.code) && stat(lock)?.isDirectory()) return false
    throw error
  }
}

async function main() {
  if (!stat(syncConfig)) {
    report.status = 'unconfigured'
    return
  }
  directory(work)
  const lock = join(work, 'sync.lock')
  if (!acquire(lock)) {
    report.status = 'busy'
    return
  }
  try {
    try {
      const config = settings()
      if (!config) {
        report.status = 'unconfigured'
      } else if (!config.allowed.size) {
        report.status = 'no_sources'
      } else {
        await sync(config)
        report.status = report.errors.length ? 'error' : report.imported ? 'imported' : 'no_changes'
      }
    } catch (error) {
      report.errors.push(diagnostic(error))
      report.status = 'error'
    }
    const path = join(work, 'status.json')
    const tmp = path + '.' + process.pid
    writeFileSync(tmp, JSON.stringify({ at: new Date(), ...report }), { flag: 'wx', mode: 0o600 })
    renameSync(tmp, path)
  } finally {
    unlinkSync(join(lock, String(process.pid)))
    try { rmdirSync(lock) } catch (error) {
      if (!['ENOENT', 'ENOTEMPTY'].includes(error.code)) throw error
    }
  }
}

try { await main() } catch (error) {
  report.errors.push(diagnostic(error))
  report.status = 'error'
}
if (!background) console.log(JSON.stringify(report))
if (report.errors.length) process.exitCode = 1
