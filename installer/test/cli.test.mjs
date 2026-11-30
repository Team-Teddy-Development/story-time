// End to end: the real bin, a temp HOME, and no terminal (stdin is a pipe).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { makeTempDir } from '../../skills/story-time/scripts/test/temp-dir.mjs';
import { EXPECTED } from '../../test/expected-skills.mjs';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const BIN = join(ROOT, 'bin/story-time.mjs');

async function cli(args, { home, cwd } = {}) {
  home ??= await makeTempDir('story-time-home-');
  const r = spawnSync(process.execPath, [BIN, ...args], {
    cwd: cwd ?? home,
    env: { ...process.env, HOME: home, USERPROFILE: home },
    input: '',
    encoding: 'utf8',
  });
  return { ...r, home };
}

test('--help prints usage and exits 0', async () => {
  const r = await cli(['--help']);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /npx story-time/);
});

test('--version prints the package version', async () => {
  const r = await cli(['--version']);
  const { version } = JSON.parse(readFileSync(join(ROOT, 'package.json'), 'utf8'));
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.stdout.trim(), version);
});

test('without a terminal and without --agent it exits 2 with usage and writes nothing', async () => {
  const r = await cli([]);
  assert.equal(r.status, 2);
  assert.match(r.stderr, /--agent/);
  assert.match(r.stderr, /Usage:/);
  assert.equal(existsSync(join(r.home, '.claude')), false);
});

test('--agent all installs every skill for both agents, without the skill test suite', async () => {
  const r = await cli(['--agent', 'all']);
  assert.equal(r.status, 0, r.stderr);
  for (const root of ['.claude/skills', '.agents/skills']) {
    assert.deepEqual(readdirSync(join(r.home, root)).sort(), [...EXPECTED].sort());
    for (const name of EXPECTED) assert.ok(existsSync(join(r.home, root, name, 'SKILL.md')), `${root}/${name}`);
    assert.ok(existsSync(join(r.home, root, 'story-time/scripts/story.mjs')));
    assert.equal(existsSync(join(r.home, root, 'story-time/scripts/test')), false);
  }
  assert.match(r.stdout, /Installed 27 story-time skills for Claude Code/);
});

test('a second run refuses without --force and leaves the files, then --force replaces them', async () => {
  const first = await cli(['--agent', 'claude']);
  const marker = join(first.home, '.claude/skills/story-time/SKILL.md');
  writeFileSync(marker, 'edited');
  const second = await cli(['--agent', 'claude'], { home: first.home });
  assert.equal(second.status, 1);
  assert.match(second.stderr, /--force/);
  assert.equal(readFileSync(marker, 'utf8'), 'edited');
  const third = await cli(['--agent', 'claude', '--force'], { home: first.home });
  assert.equal(third.status, 0, third.stderr);
  assert.notEqual(readFileSync(marker, 'utf8'), 'edited');
  assert.equal(readdirSync(join(first.home, '.claude/skills')).some((n) => n.includes('backup')), false);
});

test('--scope project --project DIR installs into that repository', async () => {
  const home = await makeTempDir('story-time-home-');
  const repo = join(home, 'repo');
  mkdirSync(repo);
  const r = await cli(['--agent', 'codex', '--scope', 'project', '--project', 'repo'], { home, cwd: home });
  assert.equal(r.status, 0, r.stderr);
  assert.ok(existsSync(join(repo, '.agents/skills/story-time/SKILL.md')));
});

test('--uninstall removes them again', async () => {
  const first = await cli(['--agent', 'claude']);
  const r = await cli(['--agent', 'claude', '--uninstall'], { home: first.home });
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual(readdirSync(join(first.home, '.claude/skills')), []);
});
