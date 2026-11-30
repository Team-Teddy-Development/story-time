import { test } from 'node:test';
import assert from 'node:assert/strict';
import { join } from 'node:path';
import { installSkills } from '../src/application/install-skills.mjs';
import { memorySkillFileSystem } from '../src/adapters/memory-skill-filesystem.mjs';
import { scriptedPrompter, collectingOutput, InstallError } from './support.mjs';

const HOME = '/home/dev';
const CWD = '/work/app';
const PKG = '/pkg';
const environment = { home: HOME, cwd: CWD, sourceDir: PKG };

function seededFs(extra = {}, options) {
  return memorySkillFileSystem(
    {
      [`${PKG}/skills/story-time/SKILL.md`]: 'core v2',
      [`${PKG}/skills/story-time/scripts/story.mjs`]: 'cli',
      [`${PKG}/skills/story-time/scripts/test/cli.test.mjs`]: 'test',
      [`${PKG}/skills/story-create/SKILL.md`]: 'create v2',
      ...extra,
    },
    options,
  );
}

const claudeRoot = join(HOME, '.claude/skills');
const codexRoot = join(HOME, '.agents/skills');

function run({ request = {}, prompter = scriptedPrompter([], { interactive: false }), files = seededFs(), output = collectingOutput() } = {}) {
  return { files, output, prompter, result: installSkills({ request, prompter, files, environment, output }) };
}

// AC1: interactive prompts

test('in a terminal it asks for agent, scope and project folder, then confirms and installs', async () => {
  const prompter = scriptedPrompter(['all', 'project', 'site', true]);
  const { files, output, result } = run({ prompter });
  assert.equal((await result).status, 'installed');
  assert.deepEqual(prompter.asked.map((q) => q.kind), ['select', 'select', 'input', 'confirm']);
  assert.deepEqual(prompter.asked[0].choices.map((c) => c.value), ['claude', 'codex', 'all']);
  assert.deepEqual(prompter.asked[1].choices.map((c) => c.value), ['user', 'project']);
  assert.equal(prompter.asked[2].initial, CWD);
  const installed = Object.keys(files.files()).filter((p) => !p.startsWith(PKG)).sort();
  assert.deepEqual(installed, [
    '/work/app/site/.agents/skills/story-create/SKILL.md',
    '/work/app/site/.agents/skills/story-time/SKILL.md',
    '/work/app/site/.agents/skills/story-time/scripts/story.mjs',
    '/work/app/site/.claude/skills/story-create/SKILL.md',
    '/work/app/site/.claude/skills/story-time/SKILL.md',
    '/work/app/site/.claude/skills/story-time/scripts/story.mjs',
  ]);
  assert.match(output.text(), /Installed 2 story-time skills for Claude Code in \/work\/app\/site\/\.claude\/skills/);
  assert.match(output.text(), /Installed 2 story-time skills for Codex in \/work\/app\/site\/\.agents\/skills/);
  assert.match(output.text(), /cargo install --locked --git https:\/\/github\.com\/Team-Teddy-Development\/story-time story-time-native --bin story/);
});

test('user scope does not ask for a project folder', async () => {
  const prompter = scriptedPrompter(['claude', 'user', true]);
  const { files, result } = run({ prompter });
  await result;
  assert.deepEqual(prompter.asked.map((q) => q.kind), ['select', 'select', 'confirm']);
  assert.equal(files.files()[join(claudeRoot, 'story-time/SKILL.md')], 'core v2');
});

test('declining the confirmation writes nothing', async () => {
  const prompter = scriptedPrompter(['claude', 'user', false]);
  const { files, result } = run({ prompter });
  assert.equal((await result).status, 'cancelled');
  assert.equal(Object.keys(files.files()).some((p) => p.startsWith(HOME)), false);
});

test('flags given in a terminal are not asked again', async () => {
  const prompter = scriptedPrompter([true]);
  const { result } = run({ prompter, request: { agent: 'codex', scope: 'user' } });
  await result;
  assert.deepEqual(prompter.asked.map((q) => q.kind), ['confirm']);
});

test('--yes in a terminal asks nothing and defaults to user scope', async () => {
  const prompter = scriptedPrompter([]);
  const { files, result } = run({ prompter, request: { agent: 'claude', yes: true } });
  assert.equal((await result).status, 'installed');
  assert.equal(prompter.asked.length, 0);
  assert.ok(files.files()[join(claudeRoot, 'story-create/SKILL.md')]);
});

// AC2: without a terminal

test('without a terminal it asks nothing and installs from flags', async () => {
  const { files, result } = run({ request: { agent: 'codex', scope: 'user', codexHome: '/opt/codex' } });
  assert.equal((await result).status, 'installed');
  assert.equal(files.files()['/opt/codex/skills/story-time/SKILL.md'], 'core v2');
});

test('without a terminal a missing --agent is a usage error', async () => {
  const { files, result } = run({ request: {} });
  await assert.rejects(result, (e) => e instanceof InstallError && e.usage === true && /--agent/.test(e.message));
  assert.equal(Object.keys(files.files()).some((p) => p.startsWith(HOME)), false);
});

test('an unknown agent or scope is refused', async () => {
  await assert.rejects(run({ request: { agent: 'pi' } }).result, /Unknown agent "pi"/);
  await assert.rejects(run({ request: { agent: 'claude', scope: 'global' } }).result, /Unknown scope "global"/);
});

test('project scope without a terminal defaults to the current folder, and --project resolves against it', async () => {
  const a = run({ request: { agent: 'claude', scope: 'project' } });
  await a.result;
  assert.ok(a.files.files()['/work/app/.claude/skills/story-time/SKILL.md']);
  const b = run({ request: { agent: 'claude', scope: 'project', project: '../other' } });
  await b.result;
  assert.ok(b.files.files()['/work/other/.claude/skills/story-time/SKILL.md']);
});

test('--dry-run prints the plan and writes nothing', async () => {
  const { files, output, result } = run({ request: { agent: 'claude', dryRun: true } });
  assert.equal((await result).status, 'dry-run');
  assert.match(output.text(), /would install story-time -> \/home\/dev\/\.claude\/skills\/story-time/);
  assert.equal(Object.keys(files.files()).some((p) => p.startsWith(HOME)), false);
});

test('no skills in the package is a fatal error', async () => {
  const files = memorySkillFileSystem({});
  await assert.rejects(run({ files, request: { agent: 'claude' } }).result, /No story-time skills/);
});

// AC3: clashes

const installedOld = {
  [`${claudeRoot}/story-time/SKILL.md`]: 'core v1',
  [`${claudeRoot}/story-time/stale.md`]: 'stale',
  [`${claudeRoot}/other-skill/SKILL.md`]: 'not ours',
};

test('without a terminal, installed skills and no --force refuse, list them and write nothing', async () => {
  const files = seededFs(installedOld);
  const before = files.files();
  await assert.rejects(
    run({ files, request: { agent: 'claude' } }).result,
    (e) => e instanceof InstallError && /--force/.test(e.message) && e.message.includes(`${claudeRoot}/story-time`),
  );
  assert.deepEqual(files.files(), before);
});

test('in a terminal, installed skills are named in a confirmation that defaults to no', async () => {
  const files = seededFs(installedOld);
  const prompter = scriptedPrompter([false]);
  const before = files.files();
  const { result } = run({ files, prompter, request: { agent: 'claude', scope: 'user' } });
  assert.equal((await result).status, 'cancelled');
  assert.equal(prompter.asked[0].initial, false);
  assert.match(prompter.asked[0].message, /replaces 1 installed/);
  assert.deepEqual(files.files(), before);
});

test('--yes alone does not replace installed skills; --force does, leaving other skills alone', async () => {
  const files = seededFs(installedOld);
  await assert.rejects(run({ files, prompter: scriptedPrompter([]), request: { agent: 'claude', yes: true } }).result, /--force/);
  await run({ files, request: { agent: 'claude', force: true } }).result;
  const after = files.files();
  assert.equal(after[`${claudeRoot}/story-time/SKILL.md`], 'core v2');
  assert.equal(after[`${claudeRoot}/story-time/stale.md`], undefined, 'a replaced skill is a fresh copy');
  assert.equal(after[`${claudeRoot}/other-skill/SKILL.md`], 'not ours');
  assert.equal(Object.keys(after).some((p) => p.includes('story-time-backup')), false, 'backups are purged');
});

// AC4: saga rollback

test('a failed copy removes the skills copied in this run and restores the ones it replaced', async () => {
  const failOn = ({ op, dest }) => op === 'copySkill' && dest === `${claudeRoot}/story-time`;
  const files = seededFs({ [`${claudeRoot}/story-create/SKILL.md`]: 'create v1' }, { failOn });
  const before = files.files();
  await assert.rejects(
    run({ files, request: { agent: 'claude', force: true } }).result,
    (e) => e instanceof InstallError && /story-time/.test(e.message) && /rolled back/i.test(e.message),
  );
  assert.deepEqual(files.files(), before);
});

test('a copy that fails partway through a skill leaves no partial skill behind', async () => {
  const failOn = ({ op, path }) => op === 'writeFile' && path?.endsWith('scripts/story.mjs');
  const files = seededFs({ [`${claudeRoot}/story-time/SKILL.md`]: 'core v1' }, { failOn });
  const before = files.files();
  await assert.rejects(run({ files, request: { agent: 'claude', force: true } }).result, InstallError);
  assert.deepEqual(files.files(), before);
});

// Uninstall

test('--uninstall removes only story-time skills', async () => {
  const files = seededFs(installedOld);
  const { output, result } = run({ files, request: { agent: 'claude', uninstall: true } });
  assert.equal((await result).status, 'removed');
  const left = Object.keys(files.files()).filter((p) => p.startsWith(HOME));
  assert.deepEqual(left, [`${claudeRoot}/other-skill/SKILL.md`]);
  assert.match(output.text(), /Removed 1 story-time skill for Claude Code/);
});

test('--uninstall with nothing installed says so', async () => {
  const { output, result } = run({ request: { agent: 'all', uninstall: true } });
  assert.equal((await result).status, 'nothing');
  assert.match(output.text(), /No story-time skills/);
});

test('--uninstall --dry-run lists what it would remove', async () => {
  const files = seededFs(installedOld);
  const before = files.files();
  const { output, result } = run({ files, request: { agent: 'claude', uninstall: true, dryRun: true } });
  assert.equal((await result).status, 'dry-run');
  assert.match(output.text(), /would remove \/home\/dev\/\.claude\/skills\/story-time/);
  assert.deepEqual(files.files(), before);
});

test('a failed removal restores every skill already removed', async () => {
  const both = { ...installedOld, [`${claudeRoot}/story-create/SKILL.md`]: 'create v1' };
  const failOn = ({ op, path }) => op === 'moveAside' && path === `${claudeRoot}/story-time`;
  const files = seededFs(both, { failOn });
  const before = files.files();
  await assert.rejects(run({ files, request: { agent: 'claude', uninstall: true } }).result, InstallError);
  assert.deepEqual(files.files(), before);
});
