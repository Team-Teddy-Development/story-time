// Test doubles for the installer's ports.
import { InstallError } from '../src/application/install-error.mjs';

// A prompter that answers from a script, in order, and records every question.
export function scriptedPrompter(answers = [], { interactive = true } = {}) {
  const queue = [...answers];
  const asked = [];
  const answer = (kind) => (question) => {
    asked.push({ kind, ...question });
    if (!queue.length) throw new Error(`Unexpected ${kind} prompt: ${question.message}`);
    const next = queue.shift();
    return Promise.resolve(next === undefined ? question.initial : next);
  };
  return {
    interactive,
    asked,
    select: answer('select'),
    input: answer('input'),
    confirm: answer('confirm'),
    close() {},
  };
}

export function collectingOutput() {
  const lines = [];
  return {
    lines,
    info: (line) => lines.push(line),
    warn: (line) => lines.push(`warn: ${line}`),
    text: () => lines.join('\n'),
  };
}

export { InstallError };
