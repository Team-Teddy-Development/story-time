// Pure argument parsing: argv -> request. No defaults here; the use case
// decides what to ask and what to default.
import { InstallError } from '../application/install-error.mjs';

export const USAGE = `Usage: npx story-time [options]
       npx github:Team-Teddy-Development/story-time [options]

Installs the story-time skills for Claude Code, Codex, or both. In a terminal
it asks for anything you leave out. Without a terminal, pass --agent.

  --agent claude|codex|all   which agents to install for
  --scope user|project       user: ~/.claude/skills, ~/.agents/skills (default)
                             project: <repo>/.claude/skills, <repo>/.agents/skills
  --project DIR              the repository for --scope project (default: .)
  --codex-home DIR           install Codex user skills into DIR/skills
  -y, --yes                  ask nothing; use the defaults
  --dry-run                  print the plan and write nothing
  --force                    replace story-time skills that are already installed
  --uninstall                remove the story-time skills, and nothing else
  -h, --help                 print this help
  --version                  print the installer version`;

const VALUES = { '--agent': 'agent', '--scope': 'scope', '--project': 'project', '--codex-home': 'codexHome' };
const SWITCHES = {
  '--yes': 'yes',
  '-y': 'yes',
  '--dry-run': 'dryRun',
  '--force': 'force',
  '--uninstall': 'uninstall',
  '--help': 'help',
  '-h': 'help',
  '--version': 'version',
};

export function parseArgs(argv) {
  const request = {};
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    const eq = arg.indexOf('=');
    const flag = arg.startsWith('--') && eq > 0 ? arg.slice(0, eq) : arg;
    if (SWITCHES[flag] && flag === arg) {
      request[SWITCHES[flag]] = true;
    } else if (VALUES[flag]) {
      const value = flag === arg ? argv[++i] : arg.slice(eq + 1);
      if (value === undefined || value === '' || value.startsWith('-')) {
        throw new InstallError(`${flag} needs a value.`, { usage: true });
      }
      request[VALUES[flag]] = value;
    } else if (arg.startsWith('-')) {
      throw new InstallError(`Unknown flag ${arg}.`, { usage: true });
    } else {
      throw new InstallError(`Unexpected argument "${arg}".`, { usage: true });
    }
  }
  return request;
}
