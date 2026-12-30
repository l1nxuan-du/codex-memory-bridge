import { lstatSync, readFileSync, readdirSync } from 'node:fs'
import { homedir } from 'node:os'
import { basename, isAbsolute, join, relative, resolve, sep } from 'node:path'
import { fileURLToPath } from 'node:url'
import * as zlib from 'node:zlib'

export const sources = ['claude', 'cursor', 'dsh', 'agy', 'antigravity']

function regular(root, path) {
  const rel = relative(root, path)
  if (isAbsolute(rel) || rel.split(sep).includes('..')) return false
  // Reject links in the source tree, including intermediate project directories.
  let current = root
  for (const part of rel.split(sep)) {
    current = join(current, part)
    const stat = lstatSync(current, { throwIfNoEntry: false })
    if (!stat || stat.isSymbolicLink()) return false
  }
  return lstatSync(current).isFile()
}

function directories(path) {
  if (!lstatSync(path, { throwIfNoEntry: false })?.isDirectory()) return []
  return readdirSync(path, { withFileTypes: true }).filter(d => d.isDirectory()).map(d => join(path, d.name))
}

function text(content) {
  if (typeof content === 'string') return content.trim()
  if (!Array.isArray(content)) return ''
  return content.filter(b => b.type === 'text' && typeof b.text === 'string').map(b => b.text).join('\n').trim()
}

// Claude stores host messages under both user and assistant roles.
const claudeHostText = /^<(?:bash-(?:input|stdout|stderr)|local-command-(?:stdout|stderr|caveat)|command-(?:name|message)|task-notification|teammate-message|system-reminder)(?:\s|>)/

// Codex cannot import an assistant-only continuation. Hold the question
// and progress text together until the model answers after its tool calls.
function conversation() {
  const rows = []
  let start = 0
  let pending = false
  return {
    tool() { pending = true },
    add(role, body, time) {
      if (!body) return
      if (role === 'user') {
        if (!pending && rows.at(-1)?.role !== 'user') start = rows.length
      } else {
        pending = false
      }
      rows.push({ role, body, time })
    },
    cancel() {
      if (pending) rows.length = start
      pending = false
      while (rows.at(-1)?.role === 'user') rows.pop()
    },
    snapshot() { return { rows, complete: pending ? start : rows.length } }
  }
}

function nativeRows(rows, source, cwd, id) {
  const result = conversation()
  // A stamped fork can also replay unstamped copies under the child's ID.
  if (source === 'claude' && rows.some(row => row.forkedFrom)) return null
  const identified = source === 'claude' && rows.some(row => row.sessionId)
  if (identified && !rows.some(row => row.sessionId === id && row.cwd === cwd)) return null
  for (const row of rows) {
    if (row.type === 'continued-in') return null
    if (identified && row.sessionId !== id) continue
    if (row.isSidechain) return null
    const role = source === 'cursor' ? row.role : row.type
    if (role !== 'user' && role !== 'assistant') continue
    const content = row.message?.content
    let body = text(content)
    if (source === 'claude') {
      const interrupted = role === 'user' && /^\[Request interrupted by user(?: for tool use)?\]$/.test(body)
      if (interrupted || row.isApiErrorMessage) {
        result.cancel()
        continue
      }
      if (row.promptSource === 'system' || claudeHostText.test(body)) continue
      if (role === 'user' && (row.origin?.kind === 'task-notification' ||
          row.origin?.kind === 'coordinator' || body.startsWith('Another Claude session sent a message:'))) continue
    }
    if (row.isMeta || row.isCompactSummary || row.isApiErrorMessage) continue
    if (source === 'cursor' && role === 'user') {
      body = body.match(/<user_query>([\s\S]*?)<\/user_query>/)?.[1].trim() ?? body
    }
    result.add(role, body, row.timestamp_ms ?? Date.parse(row.timestamp))
    // Cursor can put the final answer after the tool block in one message.
    const last = Array.isArray(content) && content.findLast(b =>
      b.type === 'tool_use' || b.type === 'tool_result' ||
      (role === 'assistant' && b.type === 'text' && b.text?.trim()))
    if (row.message?.stop_reason === 'tool_use' || last?.type === 'tool_use' || last?.type === 'tool_result') {
      result.tool()
    }
  }
  return result.snapshot()
}

function dshRows([header, ...rows], cwd) {
  if (header?.type !== 'session' || header.version !== 4 || header.cwd !== cwd ||
      header.parentSession || header.delegationDepth || header.isSeeded) return null
  const result = conversation()
  for (const { type, data, time } of rows) {
    if (type === 'user/message' && data.source?.kind === 'user') {
      result.add('user', text(data.content), time)
    } else if (type === 'assistant/message') {
      const content = data.message?.content
      result.add('assistant', text(content), time)
      if (Array.isArray(content) && content.some(b => b.type === 'tool-call')) result.tool()
    } else if (type === 'tool/call' || type === 'tool/result') {
      result.tool()
    }
  }
  return result.snapshot()
}

function agyRows(rows) {
  // The host can rewrite a step. Only its last version represents the conversation.
  const steps = new Map(rows.map(row => [row.step_index, row]))
  const result = []
  for (const row of steps.values()) {
    const time = Date.parse(row.created_at)
    if (row.source === 'USER_EXPLICIT' && row.type === 'USER_INPUT') {
      const body = row.content?.match(/<USER_REQUEST>([\s\S]*?)<\/USER_REQUEST>/)?.[1].trim()
      if (body) result.push({ role: 'user', body, time })
    } else if (row.source === 'MODEL' && row.type === 'PLANNER_RESPONSE' && row.content?.trim()) {
      result.push({ role: 'assistant', body: row.content.trim(), time })
    }
  }
  return result
}

// DSH appends independent frames. Some Node versions decode only one per call.
function decompress(bytes) {
  if (!zlib.zstdDecompressSync) throw new Error('DSH requires Node.js with Zstandard support')
  const chunks = []
  let remaining = 128 * 1024 * 1024
  while (bytes.length) {
    const { buffer, engine } = zlib.zstdDecompressSync(bytes, { info: true, maxOutputLength: remaining })
    if (!engine.bytesWritten) throw new Error('Incomplete Zstandard frame')
    bytes = bytes.subarray(engine.bytesWritten)
    remaining -= buffer.length
    chunks.push(buffer)
  }
  return Buffer.concat(chunks)
}

export function messages({ source, path, cwd, stat, id }, projects) {
  let bytes = readFileSync(path)
  if (path.endsWith('.zstd')) bytes = decompress(bytes)
  const after = lstatSync(path)
  if (after.ino !== stat.ino || after.size !== stat.size || after.mtimeMs !== stat.mtimeMs) {
    throw new Error('Transcript changed during read')
  }
  const lines = bytes.toString('utf8').split('\n').filter(line => line.trim())
  if (source === 'dsh') {
    if (!lines.length) return null
    const header = JSON.parse(lines[0])
    if (header.id !== id) return null
    cwd = header.cwd
  }
  const local = source === 'claude' || source === 'cursor'
  if (!local && !projects.has(cwd)) return null
  const rows = []
  let parseError
  for (const line of lines) {
    let row
    try {
      row = JSON.parse(line)
    } catch (error) {
      // A later project marker may identify a foreign transcript. Never
      // import a partial parse, even if it contains an authorized path.
      parseError = error
      continue
    }
    // Directory encodings are lossy. Only trust an explicit path belonging
    // to this session, never metadata inherited from a different session.
    if (local && row.cwd && (source === 'cursor' || !row.sessionId || row.sessionId === id)) {
      if (!projects.has(row.cwd) || (cwd && row.cwd !== cwd)) return null
      cwd = row.cwd
    }
    rows.push(row)
  }
  if (parseError) throw parseError
  if (!cwd) return null
  if (source === 'agy' || source === 'antigravity') return { cwd, rows: agyRows(rows) }
  const parsed = source === 'dsh' ? dshRows(rows, cwd) : nativeRows(rows, source, cwd, id)
  return parsed && { cwd, ...parsed }
}

function* transcripts(dir, recursive) {
  if (!lstatSync(dir, { throwIfNoEntry: false })?.isDirectory()) return
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name)
    if (entry.isFile() && entry.name.endsWith('.jsonl')) {
      yield { path, id: basename(path, '.jsonl') }
    } else if (recursive && entry.isDirectory() && entry.name !== 'subagents') {
      yield* transcripts(path, true)
    }
  }
}

export async function* candidates(source, projects) {
  const home = homedir()
  if (source === 'claude' || source === 'cursor') {
    // App Server detect persists connector metadata even for excluded sessions.
    // Enumerate locally and only pass authorized text to the native importer.
    const claude = source === 'claude'
    const base = claude ? process.env.CLAUDE_CONFIG_DIR ?? join(home, '.claude') : join(home, '.cursor')
    if (!isAbsolute(base)) throw new Error('Expected an absolute CLAUDE_CONFIG_DIR')
    if (!lstatSync(base, { throwIfNoEntry: false })?.isDirectory()) return
    for (const project of directories(join(base, 'projects'))) {
      yield* transcripts(claude ? project : join(project, 'agent-transcripts'), !claude)
    }
    return
  }

  if (source === 'dsh') {
    const base = process.env.DSH_HOME || join(home, '.dsh')
    if (!isAbsolute(base) || !lstatSync(base, { throwIfNoEntry: false })?.isDirectory()) return
    const sessions = join(base, 'sessions')
    if (!lstatSync(sessions, { throwIfNoEntry: false })?.isDirectory()) return
    // Directory encodings can collide. Check the exact cwd again in the header.
    for (const key of new Set([...projects.keys()].map(cwd => '-' + cwd.replaceAll(sep, '-') + '--'))) {
      for (const folder of directories(join(sessions, key))) {
        const file = join(folder, 'session.v4.jsonl')
        const path = regular(base, file + '.zstd') ? file + '.zstd' : file
        if (regular(base, path)) yield { path, id: basename(folder) }
      }
    }
    return
  }

  const base = join(home, '.gemini', source === 'agy' ? 'antigravity-cli' : 'antigravity')
  const dbPath = join(base, 'conversation_summaries.db')
  if (!regular(home, dbPath)) return
  const { DatabaseSync } = await import('node:sqlite')
  const db = new DatabaseSync(dbPath, { readOnly: true })
  try {
    const rows = db.prepare(`SELECT conversation_id, workspace_uris FROM conversation_summaries
      WHERE coalesce(parent_conversation_id, '') = '' AND coalesce(not_fully_idle, 0) = 0`).all()
    for (const { conversation_id: id, workspace_uris: uris } of rows) {
      if (!uris || !/^[\w-]+$/.test(id)) continue
      const paths = JSON.parse(uris)
      if (paths.length !== 1 || !paths[0].startsWith('file:')) continue
      const cwd = resolve(fileURLToPath(paths[0]))
      const path = join(base, 'brain', id, '.system_generated/logs/transcript_full.jsonl')
      if (projects.has(cwd) && regular(home, path)) yield { path, cwd, id }
    }
  } finally {
    db.close()
  }
}
