#!/usr/bin/env node
// npx story-time / npx github:Team-Teddy-Development/story-time
// Installs the story-time skills. The logic lives in installer/src.
import { homedir } from 'node:os';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { main } from '../installer/src/cli/main.mjs';

const sourceDir = resolve(dirname(fileURLToPath(import.meta.url)), '..');

main({
  argv: process.argv.slice(2),
  stdin: process.stdin,
  stdout: process.stdout,
  stderr: process.stderr,
  home: homedir(),
  cwd: process.cwd(),
  sourceDir,
}).then(
  (code) => {
    process.exitCode = code;
  },
  (error) => {
    console.error(error?.stack ?? error);
    process.exitCode = 1;
  },
);
