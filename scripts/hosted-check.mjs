#!/usr/bin/env node
// ST-227: read-only checks of a deployed hosted story server (`story mcp --http`).
//
//   STORY_TOKEN=... node scripts/hosted-check.mjs --url https://storytime.teamteddy.net \
//     [--token-file FILE] [--expect-repo KEY]...
//
// Prints one `PASS|FAIL <check>: <detail>` line per check and exits 0 when every check
// passes, 1 when any fails, 2 on a usage error. It only reads: healthz, readyz, tools/list,
// story_repos and story_list. The token is sent as a bearer token and never printed.
// See docs/runbooks/hosted-verification.md for which issue criterion each line evidences.
import { readFileSync } from 'node:fs';

const TIMEOUT_MS = 20_000;
// A stateless request names its protocol era in `_meta`; the server refuses one that does not.
const META = {
  'io.modelcontextprotocol/protocolVersion': '2026-07-28',
  'io.modelcontextprotocol/clientCapabilities': {},
};
const DNS_FAILURE = /could not resolve host|name or service not known|temporary failure in name resolution/i;

function usage(message) {
  console.error(`hosted-check: ${message}`);
  console.error('usage: STORY_TOKEN=... hosted-check.mjs --url URL [--token-file FILE] [--expect-repo KEY]...');
  process.exit(2);
}

function parseArgs(argv) {
  const options = { url: null, tokenFile: null, expect: [] };
  for (let i = 0; i < argv.length; i += 1) {
    const value = argv[i + 1];
    switch (argv[i]) {
      case '--url': options.url = value; i += 1; break;
      case '--token-file': options.tokenFile = value; i += 1; break;
      case '--expect-repo': options.expect.push(value); i += 1; break;
      default: usage(`unknown argument ${argv[i]}`);
    }
  }
  if (!options.url) usage('--url is required');
  options.url = options.url.replace(/\/+$/, '');
  return options;
}

function readToken(options) {
  const token = options.tokenFile ? readFileSync(options.tokenFile, 'utf8').trim() : (process.env.STORY_TOKEN ?? '').trim();
  if (!token) usage('give a read token with STORY_TOKEN or --token-file');
  return token;
}

/** The HTTP side of the hosted server: the only place that talks to the network. */
class HostedServer {
  constructor(url, token) {
    this.url = url;
    this.token = token;
    this.next = 1;
  }

  async status(path, init = {}) {
    const response = await fetch(`${this.url}${path}`, { ...init, signal: AbortSignal.timeout(TIMEOUT_MS) });
    await response.arrayBuffer();
    return response.status;
  }

  async rpc(method, params) {
    const body = JSON.stringify({ jsonrpc: '2.0', id: this.next++, method, params: { ...params, _meta: META } });
    const response = await fetch(`${this.url}/mcp`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${this.token}` },
      body,
      signal: AbortSignal.timeout(TIMEOUT_MS),
    });
    if (response.status !== 200) throw new Error(`${method} answered HTTP ${response.status}`);
    const reply = await response.json();
    if (reply.error) throw new Error(`${method}: ${reply.error.message ?? JSON.stringify(reply.error)}`);
    return reply.result;
  }

  async call(name, args) {
    const result = await this.rpc('tools/call', { name, arguments: args });
    const content = result?.structuredContent ?? {};
    if (content.error) throw new Error(`${name}: ${content.error.code} ${content.error.message ?? ''}`.trim());
    return content;
  }

  unauthenticated() {
    const body = JSON.stringify({ jsonrpc: '2.0', id: 0, method: 'tools/list', params: {} });
    return this.status('/mcp', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body });
  }
}

const pass = (check, detail) => ({ ok: true, check, detail });
const fail = (check, detail) => ({ ok: false, check, detail });

/** The pointers of every object in `schema` that sets `additionalProperties: false`. */
export function closedObjects(schema, pointer = '') {
  if (schema === null || typeof schema !== 'object') return [];
  const here = schema.additionalProperties === false ? [pointer || '/'] : [];
  return here.concat(
    Object.entries(schema).flatMap(([key, value]) => closedObjects(value, `${pointer}/${key.replace(/~/g, '~0').replace(/\//g, '~1')}`)),
  );
}

async function probe(check, run, want) {
  try {
    const status = await run();
    return status === want ? pass(check, `${status}`) : fail(check, `${status}`);
  } catch (error) {
    return fail(check, error.message);
  }
}

async function authCheck(server) {
  try {
    const status = await server.unauthenticated();
    return status === 401
      ? pass('auth', '/mcp without a token is 401')
      : fail('auth', `/mcp without a token is ${status}, want 401`);
  } catch (error) {
    return fail('auth', error.message);
  }
}

async function schemaCheck(server) {
  const check = 'schema';
  try {
    const { tools = [] } = await server.rpc('tools/list', {});
    const repos = tools.find((tool) => tool.name === 'story_repos');
    if (!repos) return fail(check, 'tools/list has no story_repos');
    const closed = closedObjects(repos.outputSchema);
    return closed.length
      ? fail(check, `story_repos output schema refuses added fields at ${closed.join(', ')}`)
      : pass(check, 'story_repos output schema accepts added fields');
  } catch (error) {
    return fail(check, error.message);
  }
}

function repoLine(repo) {
  const detail = `org ${repo.org}, ${repo.state}, sha ${repo.sha}, fetched_at ${repo.fetched_at}`;
  const check = `repo ${repo.key}`;
  if (repo.state !== 'ready') return fail(check, `${detail}, last_error ${repo.last_error}`);
  if (repo.last_error && DNS_FAILURE.test(repo.last_error)) return fail(check, `${detail}, last_error ${repo.last_error}`);
  return repo.last_error ? pass(check, `${detail}, last_error ${repo.last_error}`) : pass(check, detail);
}

async function expectRepo(server, repos, key) {
  const check = `expect ${key}`;
  const repo = repos.find((entry) => entry.key === key);
  if (!repo) return fail(check, 'not in story_repos');
  if (repo.state !== 'ready' || repo.last_error) return fail(check, `state ${repo.state}, last_error ${repo.last_error}`);
  try {
    const { stories = [] } = await server.call('story_list', { repository: key });
    if (!stories.length) return fail(check, 'story_list returned no card');
    const ids = stories.slice(0, 5).map((story) => story.id).join(', ');
    const cards = stories.length === 1 ? 'card' : 'cards';
    return pass(check, `ready in org ${repo.org}, story_list returned ${stories.length} ${cards} (${ids})`);
  } catch (error) {
    return fail(check, error.message);
  }
}

export async function run(server, expected) {
  const results = [
    await probe('healthz', () => server.status('/healthz'), 200),
    await probe('readyz', () => server.status('/readyz'), 200),
    await authCheck(server),
    await schemaCheck(server),
  ];
  let repos = [];
  try {
    repos = (await server.call('story_repos', {})).repositories ?? [];
    results.push(...repos.map(repoLine));
  } catch (error) {
    results.push(fail('story_repos', error.message));
  }
  for (const key of expected) results.push(await expectRepo(server, repos, key));
  return results;
}

const options = parseArgs(process.argv.slice(2));
const token = readToken(options);
const results = await run(new HostedServer(options.url, token), options.expect);
for (const { ok, check, detail } of results) {
  console.log(`${ok ? 'PASS' : 'FAIL'} ${check}: ${detail}`.replaceAll(token, '[token]'));
}
process.exit(results.every((result) => result.ok) ? 0 : 1);
