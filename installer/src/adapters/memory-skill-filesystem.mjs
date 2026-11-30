// In-memory SkillFileSystem for tests. Holds files only; a folder exists when
// a file lies under it. failOn({ op, path?, src?, dest? }) returning true makes
// that operation throw, to drive the saga's compensations.
import { basename, dirname, join, relative } from 'node:path';
import { backupName, isExcluded } from '../ports/skill-filesystem.mjs';

export function memorySkillFileSystem(seed = {}, { failOn = () => false } = {}) {
  const files = new Map(Object.entries(seed));
  let stamp = 0;

  const under = (dir) => [...files.keys()].filter((p) => p.startsWith(`${dir}/`));
  const exists = (path) => files.has(path) || under(path).length > 0;
  const check = (event) => {
    if (failOn(event)) throw new Error(`simulated ${event.op} failure`);
  };
  const move = (from, to) => {
    if (files.has(from)) {
      files.set(to, files.get(from));
      files.delete(from);
    }
    for (const p of under(from)) {
      files.set(join(to, relative(from, p)), files.get(p));
      files.delete(p);
    }
  };

  return {
    files: () => Object.fromEntries([...files.entries()].sort(([a], [b]) => a.localeCompare(b))),

    async listSkills(skillsDir) {
      const names = new Set();
      for (const p of under(skillsDir)) {
        const parts = relative(skillsDir, p).split('/');
        if (parts.length > 1 && !parts[0].startsWith('.')) names.add(parts[0]);
      }
      return [...names].sort();
    },

    async exists(path) {
      return exists(path);
    },

    async copySkill(src, dest) {
      check({ op: 'copySkill', src, dest });
      for (const p of under(src).sort()) {
        const rel = relative(src, p);
        if (isExcluded(rel)) continue;
        const path = join(dest, rel);
        check({ op: 'writeFile', path });
        files.set(path, files.get(p));
      }
    },

    async moveAside(path) {
      check({ op: 'moveAside', path });
      const backup = join(dirname(path), backupName(basename(path), ++stamp));
      move(path, backup);
      return backup;
    },

    async restore(backup, path) {
      check({ op: 'restore', path });
      move(backup, path);
    },

    async remove(path) {
      check({ op: 'remove', path });
      files.delete(path);
      for (const p of under(path)) files.delete(p);
    },
  };
}
