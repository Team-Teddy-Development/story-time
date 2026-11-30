// SkillFileSystem on the real disk. Follows no symlinks out of a skill:
// a symlink is copied as a symlink.
import { chmod, copyFile, lstat, mkdir, readdir, readlink, rename, rm, stat, symlink } from 'node:fs/promises';
import { basename, dirname, join, relative } from 'node:path';
import { randomBytes } from 'node:crypto';
import { backupName, isExcluded } from '../ports/skill-filesystem.mjs';

async function copyTree(src, dest, skillRoot) {
  if (isExcluded(relative(skillRoot, src))) return;
  const info = await lstat(src);
  if (info.isSymbolicLink()) {
    await symlink(await readlink(src), dest);
  } else if (info.isDirectory()) {
    await mkdir(dest, { recursive: true });
    for (const name of await readdir(src)) await copyTree(join(src, name), join(dest, name), skillRoot);
    await chmod(dest, info.mode & 0o7777);
  } else {
    await copyFile(src, dest);
    await chmod(dest, info.mode & 0o7777);
  }
}

export function nodeSkillFileSystem() {
  return {
    async listSkills(skillsDir) {
      let entries;
      try {
        entries = await readdir(skillsDir, { withFileTypes: true });
      } catch (e) {
        if (e.code === 'ENOENT') return [];
        throw e;
      }
      return entries
        .filter((e) => e.isDirectory() && !e.name.startsWith('.'))
        .map((e) => e.name)
        .sort();
    },

    async exists(path) {
      try {
        await lstat(path);
        return true;
      } catch (e) {
        if (e.code === 'ENOENT') return false;
        throw e;
      }
    },

    async copySkill(src, dest) {
      if (!(await stat(src)).isDirectory()) throw new Error(`${src} is not a skill folder`);
      await mkdir(dirname(dest), { recursive: true });
      await copyTree(src, dest, src);
    },

    async moveAside(path) {
      const backup = join(dirname(path), backupName(basename(path), `${Date.now()}-${randomBytes(3).toString('hex')}`));
      await rename(path, backup);
      return backup;
    },

    async restore(backup, path) {
      await rename(backup, path);
    },

    async remove(path) {
      await rm(path, { recursive: true, force: true });
    },
  };
}
