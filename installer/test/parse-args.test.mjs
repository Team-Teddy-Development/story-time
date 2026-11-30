import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parseArgs, USAGE } from '../src/cli/parse-args.mjs';
import { InstallError } from '../src/application/install-error.mjs';

test('no arguments is an empty request', () => {
  assert.deepEqual(parseArgs([]), {});
});

test('value flags take the next argument or an = value', () => {
  assert.deepEqual(parseArgs(['--agent', 'claude', '--scope=project', '--project', 'app', '--codex-home', '/c']), {
    agent: 'claude',
    scope: 'project',
    project: 'app',
    codexHome: '/c',
  });
});

test('boolean flags and short aliases', () => {
  assert.deepEqual(parseArgs(['--force', '--dry-run', '--uninstall', '-y', '-h', '--version']), {
    force: true,
    dryRun: true,
    uninstall: true,
    yes: true,
    help: true,
    version: true,
  });
  assert.deepEqual(parseArgs(['--yes']), { yes: true });
});

test('an unknown flag, a stray argument or a missing value is a usage error', () => {
  for (const argv of [['--bogus'], ['claude'], ['--agent'], ['--agent', '--force']]) {
    assert.throws(() => parseArgs(argv), (e) => e instanceof InstallError && e.usage === true, argv.join(' '));
  }
});

test('the usage names both npx forms and every flag', () => {
  for (const text of ['npx story-time', 'npx github:Team-Teddy-Development/story-time', '--agent', '--scope', '--project', '--codex-home', '--yes', '--dry-run', '--force', '--uninstall']) {
    assert.ok(USAGE.includes(text), text);
  }
});
