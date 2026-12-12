// Copyright (c) 2026 linxuan-du
// SPDX-License-Identifier: BSD-3-Clause-Attribution

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { test } from 'node:test';

const version = JSON.parse(await readFile('.claude-plugin/plugin.json')).version;
const platform = `${process.platform}-${process.arch}`;
const asset = 'codex-memory-bridge-' + {
  'darwin-arm64': 'aarch64-apple-darwin',
  'linux-x64': 'x86_64-unknown-linux-gnu',
  'win32-x64': 'x86_64-pc-windows-msvc.exe',
}[platform];
const bridge = resolve(process.env.TEST_BRIDGE || `target/release/codex-memory-bridge${process.platform === 'win32' ? '.exe' : ''}`);
const manifest = JSON.parse(await readFile('.mcp.json')).mcpServers['codex-memory'];
const args = manifest.args.map(arg => arg.replace('${CLAUDE_PLUGIN_ROOT}', process.cwd()));
const fixture = resolve('tests/release-fixture.cjs');

async function setup(t) {
  const data = await mkdtemp(join(tmpdir(), 'codex memory 测试 '));
  t.after(() => rm(data, { recursive: true, force: true, maxRetries: 3 }));
  const dir = join(data, 'bin', `v${version}`, platform);
  const launch = mode => new Promise((resolve, reject) => {
    const child = spawn(process.execPath, ['--require', fixture, ...args], {
      cwd: data, timeout: 10000,
      env: { ...process.env, CODEX_HOME: data, CLAUDE_PLUGIN_DATA: data,
        FIXTURE: mode, ASSET: asset, BRIDGE: bridge },
    });
    let stdout = '', stderr = '';
    child.stdout.setEncoding('utf8').on('data', chunk => { stdout += chunk; });
    child.stderr.setEncoding('utf8').on('data', chunk => { stderr += chunk; });
    child.on('error', reject);
    child.on('close', code => resolve({ code, stdout, stderr }));
    child.stdin.end('{"jsonrpc":"2.0","id":1,"method":"initialize"}\n');
  });
  return { launch, dir, exe: join(dir, asset) };
}

function initialized({ code, stdout, stderr }) {
  assert.equal(code, 0, stderr);
  assert.equal(JSON.parse(stdout).result.serverInfo.version, version);
}

test('concurrent cold starts, offline reuse and recovery of a damaged cache', async t => {
  const { launch, dir, exe } = await setup(t);
  (await Promise.all([launch('ok'), launch('ok')])).forEach(initialized);
  assert.deepEqual((await readdir(dir)).sort(), [asset, 'sha256']);
  initialized(await launch('offline'));
  await writeFile(exe, 'damaged');
  const failure = await launch('corrupt');
  assert.equal(failure.code, 1);
  assert.match(failure.stderr, /SHA-256/);
  assert.equal(await readFile(exe, 'utf8'), 'damaged');
  initialized(await launch('ok'));
  assert.deepEqual(await readFile(exe), await readFile(bridge));
});

test('fail closed on bad downloads without writing MCP output or cache files', async t => {
  const { launch, exe } = await setup(t);
  for (const [mode, reason] of [['corrupt', /SHA-256/], ['missing', /404/],
    ['duplicate', /SHA-256/], ['insecure', /Insecure/]]) {
    const result = await launch(mode);
    assert.equal(result.code, 1);
    assert.match(result.stderr, reason);
    assert.equal(result.stdout, '');
    await assert.rejects(readFile(exe), { code: 'ENOENT' });
  }
});
