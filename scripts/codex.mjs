// A short-lived, sequential App Server client. Completion can precede the RPC reply.
import { spawn } from 'node:child_process'
import { createInterface } from 'node:readline'
import { readFileSync } from 'node:fs'
import { once } from 'node:events'
import { codexHome } from './paths.mjs'

const { version } = JSON.parse(readFileSync(new URL('../.claude-plugin/plugin.json', import.meta.url), 'utf8'))

export async function openServer(home) {
  const child = spawn('codex', ['app-server', '--disable', 'plugins'], {
    cwd: home, env: { ...process.env, HOME: home, USERPROFILE: home, CODEX_HOME: codexHome },
    windowsHide: true, stdio: ['pipe', 'pipe', 'ignore']
  })
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]()
  let failure
  child.on('error', error => { failure = error })
  child.stdin.on('error', error => { failure = error })
  let id = 0
  const send = message => child.stdin.write(JSON.stringify(message) + '\n')
  async function call(method, params) {
    const timer = setTimeout(() => {
      failure = new Error('Codex request timed out: ' + method)
      child.kill()
    }, 60_000)
    try {
      send({ method, params, id: ++id })
      let reply, completed
      while (true) {
        const { value, done } = await lines.next()
        if (done || failure) throw failure ?? new Error('Codex closed during ' + method)
        const msg = JSON.parse(value)
        if (msg.method === 'externalAgentConfig/import/completed') completed = msg.params
        if (!msg.method && msg.id === id) {
          if (msg.error) throw new Error(method + ' failed (' + msg.error.code + ')')
          reply = msg.result
          if (method !== 'externalAgentConfig/import') return reply
        }
        if (reply && completed && reply.importId === completed.importId) return completed.itemTypeResults
      }
    } finally {
      clearTimeout(timer)
    }
  }
  async function close() {
    if (child.pid) child.stdin.end()
    const stop = setTimeout(() => child.kill(), 3000)
    try {
      if (child.pid && child.exitCode === null && !child.signalCode) await once(child, 'exit')
    } finally {
      clearTimeout(stop)
    }
  }
  try {
    await once(child, 'spawn')
    await call('initialize', { clientInfo: { name: 'codex-memory-bridge', version } })
    send({ method: 'initialized', params: {} })
    return { call, close }
  } catch (error) {
    await close()
    throw error
  }
}

export async function withServer(home, action) {
  const server = await openServer(home)
  try {
    return await action(server.call)
  } finally {
    await server.close()
  }
}
