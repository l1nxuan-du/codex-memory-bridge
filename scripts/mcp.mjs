// Copyright (c) 2026 linxuan-du
// SPDX-License-Identifier: BSD-3-Clause-Attribution

import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmod, mkdir, mkdtemp, readdir, readFile, rename, rm, stat, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { isAbsolute, join } from 'node:path';

const targets = {
  'darwin-arm64': 'aarch64-apple-darwin',
  'linux-x64': 'x86_64-unknown-linux-gnu',
  'win32-x64': 'x86_64-pc-windows-msvc.exe',
};
const repo = 'https://github.com/l1nxuan-du/codex-memory-bridge';

async function download(url, limit) {
  const signal = AbortSignal.timeout(30000);
  // GitHub redirects release assets to a signed HTTPS URL.
  for (let i = 0; i < 4; i++) {
    const response = await fetch(url, { redirect: 'manual', signal });
    if (response.status >= 300 && response.status < 400) {
      const location = response.headers.get('location');
      await response.body?.cancel();
      if (!location) throw new Error('Missing release redirect');
      const next = new URL(location, url);
      if (next.protocol !== 'https:') throw new Error('Insecure release redirect');
      url = next.href;
      continue;
    }
    if (response.status !== 200) {
      await response.body?.cancel();
      throw new Error(`GitHub release download failed (HTTP ${response.status})`);
    }
    const chunks = [];
    let size = 0;
    for await (const chunk of response.body) {
      size += chunk.length;
      if (size > limit) throw new Error('Release asset exceeds size limit');
      chunks.push(chunk);
    }
    return Buffer.concat(chunks);
  }
  throw new Error('Too many release redirects');
}

function digest(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

async function cached(exe, checksum) {
  try {
    const expected = await readFile(checksum, 'utf8');
    return digest(await readFile(exe)) === expected;
  } catch (err) {
    if (err.code !== 'ENOENT') throw err;
    return false;
  }
}

async function waitForCached(exe, checksum) {
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      if (await cached(exe, checksum)) return true;
    } catch (err) {
      if (!['EPERM', 'EBUSY', 'EACCES'].includes(err.code)) throw err;
    }
    if (attempt < 2) await new Promise(resolve => setTimeout(resolve, 75));
  }
  return false;
}

const STALE_DOWNLOAD_MS = 5 * 60 * 1000;

async function pruneOldVersions(binRoot, currentDir, platformDir) {
  try {
    const entries = await readdir(binRoot, { withFileTypes: true });
    await Promise.all(
      entries
        .filter(entry => entry.isDirectory() && entry.name !== currentDir && /^v\d+\.\d+\.\d+$/.test(entry.name))
        .map(entry => rm(join(binRoot, entry.name), { recursive: true, force: true }).catch(() => {})),
    );
  } catch {}
  try {
    const now = Date.now();
    const entries = await readdir(platformDir, { withFileTypes: true });
    await Promise.all(
      entries
        .filter(entry => entry.isDirectory() && entry.name.startsWith('.download-'))
        .map(async entry => {
          const path = join(platformDir, entry.name);
          const info = await stat(path).catch(() => null);
          if (info && now - info.mtimeMs >= STALE_DOWNLOAD_MS) {
            await rm(path, { recursive: true, force: true }).catch(() => {});
          }
        }),
    );
  } catch {}
}

async function resolveBridge() {
  const platform = `${process.platform}-${process.arch}`;
  const target = targets[platform];
  if (!target) {
    throw new Error(`Unsupported platform: ${platform} (supported: ${Object.keys(targets).join(', ')}).`);
  }
  const manifest = new URL('../.claude-plugin/plugin.json', import.meta.url);
  const { version } = JSON.parse(await readFile(manifest, 'utf8'));
  if (!/^\d+\.\d+\.\d+$/.test(version)) throw new Error('Invalid plugin version');
  const data = process.env.CLAUDE_PLUGIN_DATA || join(homedir(), '.cache', 'codex-memory-bridge');
  if (!isAbsolute(data)) throw new Error('CLAUDE_PLUGIN_DATA must be absolute');
  const binRoot = join(data, 'bin');
  const currentDir = `v${version}`;
  const dir = join(binRoot, currentDir, platform);
  const asset = `codex-memory-bridge-${target}`;
  const exe = join(dir, asset);
  const checksum = join(dir, 'sha256');
  if (await cached(exe, checksum)) {
    await pruneOldVersions(binRoot, currentDir, dir);
    return exe;
  }

  const base = `${repo}/releases/download/v${version}`;
  console.error(`[codex-memory] Fetching ${asset} from ${base}`);
  const [sums, binary] = await Promise.all([
    download(`${base}/SHA256SUMS.txt`, 64 * 1024),
    download(`${base}/${asset}`, 32 * 1024 * 1024),
  ]);
  const hashes = sums.toString().split(/\r?\n/).filter(line => line.slice(64) === `  ${asset}`);
  const hash = digest(binary);
  if (!binary.length || hashes.length !== 1 || hashes[0].slice(0, 64) !== hash) {
    throw new Error(`SHA-256 verification failed for ${asset}`);
  }

  // Stage beside the destination. Other agents may be installing the same version.
  await mkdir(dir, { recursive: true, mode: 0o700 });
  const tmp = await mkdtemp(join(dir, '.download-'));
  try {
    const staged = join(tmp, asset);
    await writeFile(staged, binary, { mode: 0o600 });
    await writeFile(join(tmp, 'sha256'), hash, { mode: 0o600 });
    await chmod(staged, 0o700);
    await rename(join(tmp, 'sha256'), checksum);
    await rename(staged, exe);
  } catch (err) {
    // Windows can refuse to replace an executable already running in another agent.
    if (!(await waitForCached(exe, checksum))) throw err;
  } finally {
    await rm(tmp, { recursive: true, force: true });
  }
  if (!(await cached(exe, checksum))) throw new Error('Invalid cached executable');
  await pruneOldVersions(binRoot, currentDir, dir);
  return exe;
}

try {
  const child = spawn(await resolveBridge(), ['mcp'], { stdio: 'inherit', windowsHide: true });
  for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, () => child.kill(signal));
  child.on('error', err => {
    console.error('[codex-memory]', err.message);
    process.exitCode = 1;
  });
  child.on('exit', code => { process.exitCode = code ?? 1; });
} catch (err) {
  console.error('[codex-memory]', err.message, err.cause?.message ?? '');
  process.exitCode = 1;
}
