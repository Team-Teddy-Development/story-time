// Pure install planning. Mirrors native/story-push/src/skill_install.rs so the
// npx installer and story-install-skills put skills in the same folders.
import { join } from 'node:path';

export const AGENTS = ['claude', 'codex'];

export const AGENT_LABELS = { claude: 'Claude Code', codex: 'Codex' };

export const SCOPES = ['user', 'project'];

export function parseAgents(name) {
  if (name === 'all') return [...AGENTS];
  return AGENTS.includes(name) ? [name] : null;
}

export function parseScope(name) {
  return SCOPES.includes(name) ? name : null;
}

// target: { kind: 'user', home, codexHome? } | { kind: 'project', dir }
export function skillsRoot(agent, target) {
  if (target.kind === 'project') {
    return join(target.dir, agent === 'claude' ? '.claude/skills' : '.agents/skills');
  }
  if (agent === 'claude') return join(target.home, '.claude/skills');
  return target.codexHome ? join(target.codexHome, 'skills') : join(target.home, '.agents/skills');
}

export function planInstall(agents, target, skills, skillsDir) {
  return agents.flatMap((agent) => {
    const root = skillsRoot(agent, target);
    return skills.map((skill) => ({ agent, skill, src: join(skillsDir, skill), dest: join(root, skill) }));
  });
}
