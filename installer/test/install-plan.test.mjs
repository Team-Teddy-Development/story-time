import { test } from 'node:test';
import assert from 'node:assert/strict';
import { join } from 'node:path';
import { AGENT_LABELS, parseAgents, parseScope, skillsRoot, planInstall } from '../src/domain/install-plan.mjs';

const home = '/home/dev';

test('parseAgents accepts claude, codex and all, and nothing else', () => {
  assert.deepEqual(parseAgents('claude'), ['claude']);
  assert.deepEqual(parseAgents('codex'), ['codex']);
  assert.deepEqual(parseAgents('all'), ['claude', 'codex']);
  assert.equal(parseAgents('pi'), null);
  assert.equal(parseAgents(''), null);
});

test('parseScope accepts user and project', () => {
  assert.equal(parseScope('user'), 'user');
  assert.equal(parseScope('project'), 'project');
  assert.equal(parseScope('global'), null);
});

test('every agent has a display label', () => {
  assert.deepEqual(AGENT_LABELS, { claude: 'Claude Code', codex: 'Codex' });
});

test('skillsRoot uses the same folders as story-install-skills', () => {
  const user = { kind: 'user', home };
  assert.equal(skillsRoot('claude', user), join(home, '.claude/skills'));
  assert.equal(skillsRoot('codex', user), join(home, '.agents/skills'));
  assert.equal(skillsRoot('codex', { kind: 'user', home, codexHome: '/opt/codex' }), '/opt/codex/skills');
  assert.equal(skillsRoot('claude', { kind: 'user', home, codexHome: '/opt/codex' }), join(home, '.claude/skills'));
  const project = { kind: 'project', dir: '/work/app' };
  assert.equal(skillsRoot('claude', project), '/work/app/.claude/skills');
  assert.equal(skillsRoot('codex', project), '/work/app/.agents/skills');
});

test('planInstall pairs every agent with every skill', () => {
  const plan = planInstall(['claude', 'codex'], { kind: 'user', home }, ['a', 'b'], '/pkg/skills');
  assert.deepEqual(plan, [
    { agent: 'claude', skill: 'a', src: '/pkg/skills/a', dest: join(home, '.claude/skills/a') },
    { agent: 'claude', skill: 'b', src: '/pkg/skills/b', dest: join(home, '.claude/skills/b') },
    { agent: 'codex', skill: 'a', src: '/pkg/skills/a', dest: join(home, '.agents/skills/a') },
    { agent: 'codex', skill: 'b', src: '/pkg/skills/b', dest: join(home, '.agents/skills/b') },
  ]);
});
