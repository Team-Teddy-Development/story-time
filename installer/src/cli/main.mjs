// Composition root: wires the real adapters to the use case and maps the
// outcome to an exit code (0 ok, 1 failure, 2 usage).
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { installSkills } from '../application/install-skills.mjs';
import { InstallError } from '../application/install-error.mjs';
import { nodeSkillFileSystem } from '../adapters/node-skill-filesystem.mjs';
import { readlinePrompter } from '../adapters/readline-prompter.mjs';
import { streamOutput } from '../adapters/stream-output.mjs';
import { nonInteractivePrompter } from '../ports/prompter.mjs';
import { parseArgs, USAGE } from './parse-args.mjs';

export async function main({ argv, stdin, stdout, stderr, home, cwd, sourceDir }) {
  const output = streamOutput(stdout, stderr);
  const interactive = Boolean(stdin.isTTY && stdout.isTTY);
  const prompter = interactive ? readlinePrompter({ input: stdin, output: stdout }) : nonInteractivePrompter();
  try {
    const request = parseArgs(argv);
    if (request.help) {
      output.info(USAGE);
      return 0;
    }
    if (request.version) {
      output.info(JSON.parse(readFileSync(join(sourceDir, 'package.json'), 'utf8')).version);
      return 0;
    }
    await installSkills({ request, prompter, files: nodeSkillFileSystem(), environment: { home, cwd, sourceDir }, output });
    return 0;
  } catch (error) {
    if (!(error instanceof InstallError)) throw error;
    output.warn(error.message);
    if (error.usage) {
      output.warn('');
      output.warn(USAGE);
      return 2;
    }
    return 1;
  } finally {
    prompter.close();
  }
}
