// The npm package: what `npx github:Team-Teddy-Development/story-time` and
// `npx story-time` download and run.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { EXPECTED } from '../../test/expected-skills.mjs';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const pkg = JSON.parse(readFileSync(join(ROOT, 'package.json'), 'utf8'));
const read = (p) => readFileSync(join(ROOT, p), 'utf8');

test('package.json is publishable and exposes one story-time bin', () => {
  assert.equal(pkg.name, 'story-time');
  assert.notEqual(pkg.private, true, 'npm publish refuses a private package');
  assert.deepEqual(pkg.bin, { 'story-time': 'bin/story-time.mjs' });
  assert.match(read('bin/story-time.mjs'), /^#!\/usr\/bin\/env node\n/);
  assert.equal(pkg.repository?.url, 'git+https://github.com/Team-Teddy-Development/story-time.git');
});

test('the package version matches both plugin manifests', () => {
  for (const manifest of ['.claude-plugin/plugin.json', '.codex-plugin/plugin.json']) {
    assert.equal(JSON.parse(read(manifest)).version, pkg.version, manifest);
  }
});

test('npm pack ships the bin, the installer and every skill, and no tests or native sources', () => {
  const r = spawnSync('npm', ['pack', '--dry-run', '--json', '--ignore-scripts'], { cwd: ROOT, encoding: 'utf8', shell: process.platform === 'win32' });
  assert.equal(r.status, 0, r.stderr);
  const paths = JSON.parse(r.stdout)[0].files.map((f) => f.path);
  const must = [
    'bin/story-time.mjs',
    'installer/src/application/install-skills.mjs',
    'skills/story-time/scripts/src/saga/saga.mjs',
    'README.md',
    'LICENSE',
    ...EXPECTED.map((name) => `skills/${name}/SKILL.md`),
  ];
  for (const p of must) assert.ok(paths.includes(p), `missing ${p}`);
  const banned = ['installer/test/', 'skills/story-time/scripts/test/', 'native/', 'backlog/', 'tools/', 'gitea-gateway/', 'docs/'];
  for (const p of paths) assert.ok(!banned.some((b) => p.startsWith(b)), `should not ship ${p}`);
});

test('the publish workflow runs the tests and publishes with NPM_TOKEN, skipping without it', () => {
  const wf = read('.github/workflows/npm-publish.yml');
  assert.match(wf, /release:\s*\n\s*types: \[published\]/);
  assert.match(wf, /secrets\.NPM_TOKEN/);
  assert.match(wf, /npm test/);
  assert.match(wf, /npm publish --provenance --access public/);
  assert.match(wf, /id-token: write/);
  assert.match(wf, /::notice::/);
});

test('the README documents both npx install paths', () => {
  const readme = read('README.md');
  assert.ok(readme.includes('npx github:Team-Teddy-Development/story-time'));
  assert.ok(readme.includes('npx story-time'));
  assert.ok(readme.includes('NPM_TOKEN'));
});
