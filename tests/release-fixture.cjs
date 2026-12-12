// Copyright (c) 2026 linxuan-du
// SPDX-License-Identifier: BSD-3-Clause-Attribution

// Only preloaded by the test process. The production launcher has no URL override.
const { readFileSync } = require('node:fs');
const { createHash } = require('node:crypto');
const { version } = require('../.claude-plugin/plugin.json');
const base = `https://github.com/l1nxuan-du/codex-memory-bridge/releases/download/v${version}`;
const mode = process.env.FIXTURE;
const asset = process.env.ASSET;
global.fetch = async url => {
  if (mode === 'offline') throw new Error('unexpected network request');
  if (mode === 'missing') return new Response(null, { status: 404 });
  const binary = readFileSync(process.env.BRIDGE);
  if (url === `${base}/SHA256SUMS.txt`) {
    const hash = createHash('sha256').update(binary).digest('hex');
    const entry = `${hash}  ${asset}\n`;
    return new Response(mode === 'duplicate' ? entry + entry : entry);
  }
  if (url === `${base}/${asset}`) {
    return Response.redirect(mode === 'insecure' ? 'http://example.org/file' : 'https://example.org/file');
  }
  if (url !== 'https://example.org/file') throw new Error(`unexpected URL: ${url}`);
  return new Response(mode === 'corrupt' ? 'not an executable' : binary);
};
