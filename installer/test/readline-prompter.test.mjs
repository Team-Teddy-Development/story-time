import { test } from 'node:test';
import assert from 'node:assert/strict';
import { PassThrough } from 'node:stream';
import { readlinePrompter } from '../src/adapters/readline-prompter.mjs';
import { InstallError } from '../src/application/install-error.mjs';

function harness(lines) {
  const input = new PassThrough();
  const output = new PassThrough();
  let shown = '';
  output.on('data', (d) => (shown += d));
  input.end(lines.map((l) => `${l}\n`).join(''));
  return { prompter: readlinePrompter({ input, output }), shown: () => shown };
}

const choices = [
  { value: 'claude', label: 'Claude Code' },
  { value: 'codex', label: 'Codex' },
  { value: 'all', label: 'Both' },
];

test('is interactive', () => {
  assert.equal(harness([]).prompter.interactive, true);
});

test('select takes a number, a value, or Enter for the initial choice, and lists the choices', async () => {
  const { prompter, shown } = harness(['3', 'codex', '']);
  assert.equal(await prompter.select({ message: 'Which agents?', choices, initial: 'claude' }), 'all');
  assert.equal(await prompter.select({ message: 'Which agents?', choices, initial: 'claude' }), 'codex');
  assert.equal(await prompter.select({ message: 'Which agents?', choices, initial: 'claude' }), 'claude');
  prompter.close();
  assert.match(shown(), /Which agents\?/);
  assert.match(shown(), /1\) Claude Code/);
  assert.match(shown(), /3\) Both/);
});

test('select asks again after an answer it does not know', async () => {
  const { prompter, shown } = harness(['9', 'pi', '2']);
  assert.equal(await prompter.select({ message: 'Which agents?', choices, initial: 'claude' }), 'codex');
  prompter.close();
  assert.match(shown(), /Pick 1-3/);
});

test('input returns the typed text, trimmed, or the initial value on Enter', async () => {
  const { prompter } = harness(['  site  ', '']);
  assert.equal(await prompter.input({ message: 'Project folder', initial: '/w' }), 'site');
  assert.equal(await prompter.input({ message: 'Project folder', initial: '/w' }), '/w');
  prompter.close();
});

test('confirm reads y/yes/n/no and Enter as the initial value', async () => {
  const { prompter, shown } = harness(['y', 'NO', '', 'maybe', 'yes']);
  assert.equal(await prompter.confirm({ message: 'Install?', initial: true }), true);
  assert.equal(await prompter.confirm({ message: 'Install?', initial: true }), false);
  assert.equal(await prompter.confirm({ message: 'Replace?', initial: false }), false);
  assert.equal(await prompter.confirm({ message: 'Install?', initial: false }), true);
  prompter.close();
  assert.match(shown(), /Install\? \(Y\/n\)/);
  assert.match(shown(), /Replace\? \(y\/N\)/);
});

test('input that ends before an answer is an InstallError', async () => {
  const { prompter } = harness([]);
  await assert.rejects(prompter.confirm({ message: 'Install?', initial: true }), InstallError);
  prompter.close();
});
