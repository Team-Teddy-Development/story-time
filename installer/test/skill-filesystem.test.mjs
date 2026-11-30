import { mkdir, readdir, readFile, writeFile } from 'node:fs/promises';
import { dirname, join, relative } from 'node:path';
import { runSkillFileSystemContract } from './skill-filesystem.contract.mjs';
import { memorySkillFileSystem } from '../src/adapters/memory-skill-filesystem.mjs';
import { nodeSkillFileSystem } from '../src/adapters/node-skill-filesystem.mjs';
import { makeTempDir } from '../../skills/story-time/scripts/test/temp-dir.mjs';

runSkillFileSystemContract('memory', async (seed) => {
  const root = '/mem';
  const fs = memorySkillFileSystem(Object.fromEntries(Object.entries(seed).map(([p, c]) => [join(root, p), c])));
  const snapshot = async () =>
    Object.fromEntries(Object.entries(fs.files()).map(([p, c]) => [relative(root, p), c]));
  return { fs, root, snapshot };
});

async function walk(dir, root, out = {}) {
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) await walk(path, root, out);
    else out[relative(root, path)] = await readFile(path, 'utf8');
  }
  return out;
}

runSkillFileSystemContract('node', async (seed) => {
  const root = await makeTempDir('story-time-installer-');
  for (const [p, c] of Object.entries(seed)) {
    await mkdir(dirname(join(root, p)), { recursive: true });
    await writeFile(join(root, p), c);
  }
  return { fs: nodeSkillFileSystem(), root, snapshot: () => walk(root, root) };
});
