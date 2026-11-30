// Prompter on a terminal (or any pair of streams). Lines are read through the
// readline async iterator, which buffers lines that arrive before a question.
import { createInterface } from 'node:readline';
import { InstallError } from '../application/install-error.mjs';

const YES = ['y', 'yes'];
const NO = ['n', 'no'];

export function readlinePrompter({ input, output }) {
  const rl = createInterface({ input, terminal: false });
  const lines = rl[Symbol.asyncIterator]();
  const write = (text) => output.write(text);

  async function ask(text) {
    write(text);
    const { value, done } = await lines.next();
    if (done) throw new InstallError('Input ended before an answer.');
    return value.trim();
  }

  return {
    interactive: true,

    async select({ message, choices, initial }) {
      write(`${message}\n`);
      choices.forEach((c, i) => write(`  ${i + 1}) ${c.label}${c.value === initial ? ' (default)' : ''}\n`));
      for (;;) {
        const answer = await ask('> ');
        if (answer === '' && initial !== undefined) return initial;
        const n = Number(answer);
        if (Number.isInteger(n) && n >= 1 && n <= choices.length) return choices[n - 1].value;
        const byValue = choices.find((c) => c.value === answer.toLowerCase());
        if (byValue) return byValue.value;
        write(`Pick 1-${choices.length}.\n`);
      }
    },

    async input({ message, initial }) {
      const answer = await ask(initial ? `${message} (${initial}): ` : `${message}: `);
      return answer === '' ? initial : answer;
    },

    async confirm({ message, initial }) {
      for (;;) {
        const answer = (await ask(`${message} ${initial ? '(Y/n)' : '(y/N)'} `)).toLowerCase();
        if (answer === '') return initial;
        if (YES.includes(answer)) return true;
        if (NO.includes(answer)) return false;
        write('Answer y or n.\n');
      }
    },

    close() {
      rl.close();
    },
  };
}
