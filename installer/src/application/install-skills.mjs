// Use case: install (or uninstall) the story-time skills for one or more agents.
// Depends only on ports: prompter, files (SkillFileSystem), output, plus a
// plain environment { home, cwd, sourceDir }.
//
// Writes run as a saga. Each skill is one step: move an installed copy aside,
// copy the new one in. A failure compensates the completed steps in reverse
// (remove the new copy, restore the old one), so a failed run leaves every
// agent folder as it found it. Backups are purged only after every step won.
import { join, resolve } from 'node:path';
import { runSaga } from '../../../skills/story-time/scripts/src/saga/saga.mjs';
import { AGENT_LABELS, parseAgents, parseScope, planInstall, skillsRoot } from '../domain/install-plan.mjs';
import { InstallError } from './install-error.mjs';

export const NATIVE_INSTALL =
  'cargo install --locked --git https://github.com/Team-Teddy-Development/story-time story-time-native --bin story';

const AGENT_CHOICES = [
  { value: 'claude', label: 'Claude Code' },
  { value: 'codex', label: 'Codex' },
  { value: 'all', label: 'Both' },
];

const SCOPE_CHOICES = [
  { value: 'user', label: 'For me, in every repository (user)' },
  { value: 'project', label: 'For one repository (project)' },
];

const plural = (n, word) => `${n} ${word}${n === 1 ? '' : 's'}`;

async function resolveRequest(request, prompter, environment) {
  const ask = prompter.interactive && !request.yes;

  let agent = request.agent;
  if (!agent) {
    if (!ask) throw new InstallError('--agent is required when there is no terminal to ask in.', { usage: true });
    agent = await prompter.select({ message: 'Install the story-time skills for which agent?', choices: AGENT_CHOICES, initial: 'claude' });
  }
  const agents = parseAgents(agent);
  if (!agents) throw new InstallError(`Unknown agent "${agent}". Use: claude, codex, all.`, { usage: true });

  let scope = request.scope;
  if (!scope) scope = ask ? await prompter.select({ message: 'Where?', choices: SCOPE_CHOICES, initial: 'user' }) : 'user';
  if (!parseScope(scope)) throw new InstallError(`Unknown scope "${scope}". Use: user, project.`, { usage: true });

  let target;
  if (scope === 'project') {
    let project = request.project;
    if (!project) project = ask ? await prompter.input({ message: 'Repository folder', initial: environment.cwd }) : environment.cwd;
    target = { kind: 'project', dir: resolve(environment.cwd, project) };
  } else {
    target = { kind: 'user', home: environment.home, codexHome: request.codexHome ? resolve(environment.cwd, request.codexHome) : undefined };
  }
  return { ask, agents, target };
}

function describeRoots(agents, target) {
  return agents.map((a) => `${AGENT_LABELS[a]} (${skillsRoot(a, target)})`).join(' and ');
}

async function existing(plan, files) {
  const found = [];
  for (const copy of plan) if (await files.exists(copy.dest)) found.push(copy);
  return found;
}

async function purge(backups, files, output) {
  for (const backup of backups) {
    try {
      await files.remove(backup);
    } catch (e) {
      output.warn(`Could not delete the backup ${backup}: ${e.message}. Delete it by hand.`);
    }
  }
}

function sagaFailure(verb, outcome) {
  const lines = [`Could not ${verb} ${outcome.failedStep}: ${outcome.error.message}.`];
  lines.push(`Rolled back ${plural(outcome.compensated.length, 'skill')} changed in this run.`);
  for (const f of outcome.compensationFailures) lines.push(`  Could not roll back ${f.step}: ${f.error.message}`);
  return new InstallError(lines.join('\n'), { cause: outcome.error });
}

async function uninstall({ agents, target, ask }, plan, request, { prompter, files, output }) {
  const present = await existing(plan, files);
  if (!present.length) {
    output.info(`No story-time skills to remove for ${describeRoots(agents, target)}.`);
    return { status: 'nothing', copies: [] };
  }
  if (request.dryRun) {
    for (const c of present) output.info(`would remove ${c.dest}`);
    return { status: 'dry-run', copies: present };
  }
  if (ask && !(await prompter.confirm({ message: `Remove ${plural(present.length, 'story-time skill')}?`, initial: false }))) {
    output.info('Nothing changed.');
    return { status: 'cancelled', copies: [] };
  }
  const steps = present.map((c) => ({
    name: c.dest,
    execute: () => files.moveAside(c.dest),
    compensate: (_ctx, backup) => files.restore(backup, c.dest),
  }));
  const outcome = await runSaga(steps);
  if (!outcome.ok) throw sagaFailure('remove', outcome);
  await purge(Object.values(outcome.results), files, output);
  for (const agent of agents) {
    const n = present.filter((c) => c.agent === agent).length;
    if (n) output.info(`Removed ${plural(n, 'story-time skill')} for ${AGENT_LABELS[agent]} from ${skillsRoot(agent, target)}.`);
  }
  return { status: 'removed', copies: present };
}

function installStep(copy, files) {
  return {
    name: `${copy.skill} into ${copy.dest}`,
    async execute() {
      const backup = (await files.exists(copy.dest)) ? await files.moveAside(copy.dest) : null;
      try {
        await files.copySkill(copy.src, copy.dest);
      } catch (error) {
        // This step did not complete, so the saga will not compensate it: undo it here.
        await files.remove(copy.dest);
        if (backup) await files.restore(backup, copy.dest);
        throw error;
      }
      return backup;
    },
    async compensate(_ctx, backup) {
      await files.remove(copy.dest);
      if (backup) await files.restore(backup, copy.dest);
    },
  };
}

export async function installSkills({ request = {}, prompter, files, environment, output }) {
  const resolved = await resolveRequest(request, prompter, environment);
  const { agents, target, ask } = resolved;

  const skillsDir = join(environment.sourceDir, 'skills');
  const skills = await files.listSkills(skillsDir);
  if (!skills.length) throw new InstallError(`No story-time skills found in ${skillsDir}.`);
  const plan = planInstall(agents, target, skills, skillsDir);

  if (request.uninstall) return uninstall(resolved, plan, request, { prompter, files, output });

  const clashes = await existing(plan, files);
  if (request.dryRun) {
    const replacing = new Set(clashes);
    for (const c of plan) output.info(`would ${replacing.has(c) ? 'replace' : 'install'} ${c.skill} -> ${c.dest}`);
    return { status: 'dry-run', copies: plan };
  }
  if (clashes.length && !request.force && !ask) {
    throw new InstallError(
      [
        'These story-time skills are already installed:',
        ...clashes.map((c) => `  ${c.dest}`),
        'Pass --force to replace them. Nothing was written.',
      ].join('\n'),
    );
  }
  if (ask) {
    const replaces = clashes.length ? `, which replaces ${clashes.length} installed` : '';
    const ok = await prompter.confirm({
      message: `Install ${plural(skills.length, 'skill')} for ${describeRoots(agents, target)}${replaces}?`,
      initial: clashes.length === 0,
    });
    if (!ok) {
      output.info('Nothing changed.');
      return { status: 'cancelled', copies: [] };
    }
  }

  const outcome = await runSaga(plan.map((c) => installStep(c, files)));
  if (!outcome.ok) throw sagaFailure('install', outcome);
  await purge(Object.values(outcome.results).filter(Boolean), files, output);

  for (const agent of agents) {
    output.info(`Installed ${plural(skills.length, 'story-time skill')} for ${AGENT_LABELS[agent]} in ${skillsRoot(agent, target)}.`);
  }
  output.info('');
  output.info('Next:');
  output.info('  1. Restart your agent so it loads the skills.');
  output.info('  2. The skills run the native story CLI. Install it with Rust (https://rustup.rs):');
  output.info(`     ${NATIVE_INSTALL}`);
  output.info('  3. In a repository, ask your agent to "set up story-time", or run: story init');
  return { status: 'installed', copies: plan };
}
