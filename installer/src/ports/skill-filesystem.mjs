// SkillFileSystem port. The install use case depends on this shape only
// (dependency inversion). Adapters: memory (tests), node (real disk).
//
// interface SkillFileSystem {
//   listSkills(skillsDir): Promise<string[]>   // child folder names, sorted; [] if missing
//   exists(path): Promise<boolean>
//   copySkill(src, dest): Promise<void>        // whole tree, without <skill>/scripts/test
//   moveAside(path): Promise<string>           // hides path, returns the backup path
//   restore(backup, path): Promise<void>       // undoes moveAside
//   remove(path): Promise<void>                // recursive; a missing path is fine
// }
//
// A backup is a dot-folder beside the original, so an agent never loads it
// as a skill if the process dies before it is purged or restored.

export const PORT_METHODS = ['listSkills', 'exists', 'copySkill', 'moveAside', 'restore', 'remove'];

export function assertSkillFileSystem(fs) {
  const missing = PORT_METHODS.filter((m) => typeof fs?.[m] !== 'function');
  if (missing.length) throw new TypeError(`Not a SkillFileSystem; missing: ${missing.join(', ')}`);
  return fs;
}

// Relative paths inside a skill that are never installed.
export const EXCLUDED = ['scripts/test'];

export function isExcluded(relativePath) {
  const rel = relativePath.split('\\').join('/');
  return EXCLUDED.some((x) => rel === x || rel.startsWith(`${x}/`));
}

export function backupName(name, stamp) {
  return `.${name}.story-time-backup-${stamp}`;
}
