import { lstatSync, readFileSync } from 'node:fs'
import { homedir } from 'node:os'
import { isAbsolute, join } from 'node:path'

const custom = process.env.CODEX_HOME
export const codexHome = custom && isAbsolute(custom) ? custom : join(homedir(), '.codex')
const v1Root = join(codexHome, 'memories')
export const v2Root = join(codexHome, 'memories_v2')
export const syncConfig = join(codexHome, 'memory-bridge.json')

// Codex defaults to V1 for existing workspaces and explicit dual-write opt-outs.
// https://developers.openai.com/codex/config-reference/
export function memoryRoot(settings) {
  if (settings.version === 'v1') return v1Root
  if (settings.version === 'v2') return v2Root
  if (settings.version != null) throw new Error('Unsupported Codex memory version')
  if (settings.dual_write === false) return v1Root
  return lstatSync(v1Root, { throwIfNoEntry: false }) ? v1Root : v2Root
}

// SessionStart must also work without a CLI. Support the documented global
// [memories] table and dotted keys. Do not infer a store from ambiguous settings.
function localSettings() {
  const file = join(codexHome, 'config.toml')
  const info = lstatSync(file, { throwIfNoEntry: false })
  if (!info) return {}
  if (!info.isFile()) throw new Error('Invalid config file')
  // Neither supported key nor its value can contain a hash.
  const config = readFileSync(file, 'utf8').replace(/#.*/g, '')
  if (!/\b(version|dual_write)\b/.test(config)) return {}
  if (/"""|'''/.test(config)) throw new Error('Multiline config', { cause: 'triple-quotes' })
  const settings = {}
  let section = ''
  for (const line of config.split('\n')) {
    const entry = line.trim()
    if (!entry) continue
    if (entry.startsWith('[')) {
      section = /^\[\s*["']?memories["']?\s*\]$/.test(entry) ? 'memories' : 'other'
      continue
    }
    if (section === 'other') continue
    const [key, value] = entry.split('=').map(part => part.trim())
    // A dot inside a quoted key is literal. Only strip quotes around
    // individually recognized TOML segments, preserving their boundaries.
    const prefix = /^(?:memories|"memories"|'memories')\s*(?:\.\s*|$)/
    if (!section && !prefix.test(key)) continue
    const field = section ? key : key.replace(prefix, '')
    if (!field) throw new Error('Inline memory config')
    if (/^(?:version|"version"|'version')$/.test(field)) {
      if (!/^(['"])v[12]\1$/.test(value) || settings.version) throw new Error('Invalid memory version')
      settings.version = value.slice(1, -1)
    } else if (/^(?:dual_write|"dual_write"|'dual_write')$/.test(field)) {
      if (!['true', 'false'].includes(value) || settings.dual_write != null) throw new Error('Invalid dual_write')
      settings.dual_write = value === 'true'
    }
  }
  return settings
}

export function localMemoryRoot() {
  return memoryRoot(localSettings())
}
