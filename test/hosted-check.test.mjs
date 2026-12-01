// ST-227: scripts/hosted-check.mjs checks a deployed hosted story server, read-only.
// Each test runs the script against a stub server that answers like `story mcp --http`.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { spawn } from 'node:child_process';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const SCRIPT = join(ROOT, 'scripts', 'hosted-check.mjs');
const TOKEN = 'read-token-do-not-print-0123456789';

const repo = (key, extra = {}) => ({
  key,
  org: 'example',
  state: 'ready',
  sha: 'a'.repeat(40),
  fetched_at: '2026-11-30T19:00:00.000Z',
  last_error: null,
  prefixes: ['VC'],
  ...extra,
});

const openSchema = { type: 'object', properties: { repositories: { type: 'array', items: { type: 'object' } } } };

// A stub of the hosted server. `world` says how it answers.
function stub(world) {
  const server = createServer((req, res) => {
    const send = (status, body) => {
      res.writeHead(status, { 'Content-Type': 'application/json' });
      res.end(body === undefined ? '' : JSON.stringify(body));
    };
    if (req.method === 'GET' && req.url === '/healthz') return send(world.healthz ?? 200, { status: 'ok' });
    if (req.method === 'GET' && req.url === '/readyz') return send(world.readyz ?? 200, { status: 'ok' });
    if (req.method !== 'POST' || req.url !== '/mcp') return send(404);
    if (req.headers.authorization !== `Bearer ${TOKEN}`) return send(world.unauthenticated ?? 401, { error: 'unauthorized' });
    let raw = '';
    req.on('data', (chunk) => (raw += chunk));
    req.on('end', () => {
      const { id, method, params } = JSON.parse(raw);
      // Like the real server, a stateless request names its protocol era in `_meta`.
      if (params?._meta?.['io.modelcontextprotocol/protocolVersion'] !== '2026-07-28') {
        return send(200, { jsonrpc: '2.0', id, error: { code: -32022, message: 'Unsupported protocol version' } });
      }
      const reply = (result) => send(200, { jsonrpc: '2.0', id, result });
      if (method === 'tools/list') {
        return reply({ tools: [{ name: 'story_repos', outputSchema: world.schema ?? openSchema }, { name: 'story_list', outputSchema: openSchema }] });
      }
      if (method === 'tools/call' && params.name === 'story_repos') {
        return reply({ structuredContent: { repositories: world.repos } });
      }
      if (method === 'tools/call' && params.name === 'story_list') {
        const stories = (world.stories ?? {})[params.arguments.repository] ?? [];
        return reply({ structuredContent: { stories } });
      }
      return send(200, { jsonrpc: '2.0', id, error: { code: -32601, message: 'unknown' } });
    });
  });
  return new Promise((done) => server.listen(0, '127.0.0.1', () => done(server)));
}

async function check(world, extra = []) {
  const server = await stub(world);
  const url = `http://127.0.0.1:${server.address().port}`;
  try {
    return await new Promise((done) => {
      const child = spawn(process.execPath, [SCRIPT, '--url', url, ...extra], {
        env: { PATH: process.env.PATH, STORY_TOKEN: TOKEN },
      });
      let out = '';
      child.stdout.on('data', (chunk) => (out += chunk));
      child.stderr.on('data', (chunk) => (out += chunk));
      child.on('close', (code) => done({ code, out }));
    });
  } finally {
    server.close();
  }
}

test('hosted-check passes a healthy server and prints each repository as evidence', async () => {
  const { code, out } = await check({ repos: [repo('example-core'), repo('example-web', { prefixes: ['VE'] })] });
  assert.equal(code, 0, out);
  assert.match(out, /^PASS healthz: 200$/m);
  assert.match(out, /^PASS readyz: 200$/m);
  assert.match(out, /^PASS auth: \/mcp without a token is 401$/m);
  assert.match(out, /^PASS schema: story_repos output schema accepts added fields$/m);
  assert.match(out, /^PASS repo example-core: org example, ready, sha a{40}, fetched_at 2026-11-30T19:00:00\.000Z$/m);
  assert.match(out, /^PASS repo example-web: /m);
  assert.ok(!out.includes(TOKEN), 'the token is never printed');
});

test('hosted-check fails a server that answers without a token or is not ready', async () => {
  const { code, out } = await check({ repos: [repo('example-core')], unauthenticated: 200, readyz: 503 });
  assert.equal(code, 1, out);
  assert.match(out, /^FAIL readyz: 503$/m);
  assert.match(out, /^FAIL auth: \/mcp without a token is 200, want 401$/m);
});

test('hosted-check names a closed output schema and a repository that cannot resolve its host', async () => {
  const closed = { ...openSchema, additionalProperties: false, properties: { repositories: { type: 'array', items: { type: 'object', additionalProperties: false } } } };
  const dns = repo('example-mcp', { last_error: 'git fetch failed: Could not resolve host: github.com' });
  const { code, out } = await check({ schema: closed, repos: [repo('example-core'), dns] });
  assert.equal(code, 1, out);
  assert.match(out, /^FAIL schema: story_repos output schema refuses added fields at \/, \/properties\/repositories\/items$/m);
  assert.match(out, /^FAIL repo example-mcp: .*last_error git fetch failed: Could not resolve host: github\.com$/m);
  assert.match(out, /^PASS repo example-core: /m);
});

test('hosted-check --expect-repo needs the repository ready with at least one card', async () => {
  const repos = [repo('example-core'), repo('example-workflow', { prefixes: ['VW'] })];
  const listed = await check({ repos, stories: { 'example-workflow': [{ id: 'VW-001' }] } }, ['--expect-repo', 'example-workflow']);
  assert.equal(listed.code, 0, listed.out);
  assert.match(listed.out, /^PASS expect example-workflow: ready in org example, story_list returned 1 card \(VW-001\)$/m);

  const empty = await check({ repos }, ['--expect-repo', 'example-workflow']);
  assert.equal(empty.code, 1, empty.out);
  assert.match(empty.out, /^FAIL expect example-workflow: story_list returned no card$/m);

  const missing = await check({ repos: [repo('example-core')] }, ['--expect-repo', 'example-workflow']);
  assert.equal(missing.code, 1, missing.out);
  assert.match(missing.out, /^FAIL expect example-workflow: not in story_repos$/m);

  const down = await check({ repos: [repo('example-workflow', { state: 'unavailable', sha: null, fetched_at: null, last_error: 'installation 404' })] }, ['--expect-repo', 'example-workflow']);
  assert.equal(down.code, 1, down.out);
  assert.match(down.out, /^FAIL expect example-workflow: state unavailable, last_error installation 404$/m);
});

test('hosted-check refuses to run without a token', async () => {
  const server = await stub({ repos: [] });
  try {
    const result = await new Promise((done) => {
      const child = spawn(process.execPath, [SCRIPT, '--url', `http://127.0.0.1:${server.address().port}`], { env: { PATH: process.env.PATH } });
      let out = '';
      child.stderr.on('data', (chunk) => (out += chunk));
      child.on('close', (code) => done({ code, out }));
    });
    assert.equal(result.code, 2);
    assert.match(result.out, /STORY_TOKEN or --token-file/);
  } finally {
    server.close();
  }
});
