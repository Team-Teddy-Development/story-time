// Contract every SkillFileSystem adapter must satisfy (Liskov: memory and
// node adapters are substitutable). makeFs(seed) gets { 'rel/path': 'content' }
// and returns { fs, root, snapshot() } where snapshot maps rel paths to content.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { join } from 'node:path';
import { assertSkillFileSystem } from '../src/ports/skill-filesystem.mjs';

const SEED = {
  'skills/beta/SKILL.md': 'beta',
  'skills/alpha/SKILL.md': 'alpha',
  'skills/alpha/references/x.md': 'x',
  'skills/alpha/scripts/run.mjs': 'run',
  'skills/alpha/scripts/test/run.test.mjs': 'test',
  'skills/README.md': 'not a skill',
};

export function runSkillFileSystemContract(name, makeFs) {
  test(`${name}: implements the port`, async () => {
    const { fs } = await makeFs(SEED);
    assert.equal(assertSkillFileSystem(fs), fs);
  });

  test(`${name}: listSkills returns child folders sorted, ignoring files`, async () => {
    const { fs, root } = await makeFs(SEED);
    assert.deepEqual(await fs.listSkills(join(root, 'skills')), ['alpha', 'beta']);
  });

  test(`${name}: listSkills of a missing folder is empty`, async () => {
    const { fs, root } = await makeFs(SEED);
    assert.deepEqual(await fs.listSkills(join(root, 'nope')), []);
  });

  test(`${name}: exists sees files and folders`, async () => {
    const { fs, root } = await makeFs(SEED);
    assert.equal(await fs.exists(join(root, 'skills/alpha')), true);
    assert.equal(await fs.exists(join(root, 'skills/alpha/SKILL.md')), true);
    assert.equal(await fs.exists(join(root, 'skills/gamma')), false);
  });

  test(`${name}: copySkill copies the tree into new parents, without scripts/test`, async () => {
    const { fs, root, snapshot } = await makeFs(SEED);
    await fs.copySkill(join(root, 'skills/alpha'), join(root, 'out/deep/alpha'));
    const out = Object.entries(await snapshot()).filter(([p]) => p.startsWith('out/'));
    assert.deepEqual(Object.fromEntries(out), {
      'out/deep/alpha/SKILL.md': 'alpha',
      'out/deep/alpha/references/x.md': 'x',
      'out/deep/alpha/scripts/run.mjs': 'run',
    });
  });

  test(`${name}: moveAside hides a skill and restore brings it back`, async () => {
    const { fs, root, snapshot } = await makeFs(SEED);
    const dest = join(root, 'skills/beta');
    const backup = await fs.moveAside(dest);
    assert.equal(await fs.exists(dest), false);
    assert.equal(await fs.exists(backup), true);
    assert.deepEqual(await fs.listSkills(join(root, 'skills')), ['alpha'], 'a backup is not listed as a skill');
    await fs.restore(backup, dest);
    assert.equal((await snapshot())['skills/beta/SKILL.md'], 'beta');
    assert.equal(await fs.exists(backup), false);
  });

  test(`${name}: remove deletes a tree and ignores a missing path`, async () => {
    const { fs, root, snapshot } = await makeFs(SEED);
    await fs.remove(join(root, 'skills/alpha'));
    await fs.remove(join(root, 'skills/missing'));
    assert.deepEqual(Object.keys(await snapshot()).sort(), ['skills/README.md', 'skills/beta/SKILL.md']);
  });
}
