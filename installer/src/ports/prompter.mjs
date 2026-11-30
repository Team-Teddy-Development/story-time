// Prompter port. The use case asks through this and never touches a terminal.
//
// interface Prompter {
//   interactive: boolean                     // false: the use case must not ask
//   select({ message, choices: [{ value, label }], initial }): Promise<value>
//   input({ message, initial }): Promise<string>
//   confirm({ message, initial }): Promise<boolean>
//   close(): void
// }
//
// Output port: { info(line), warn(line) }.

import { InstallError } from '../application/install-error.mjs';

// The prompter used without a terminal: it refuses to ask.
export function nonInteractivePrompter() {
  const refuse = ({ message }) => Promise.reject(new InstallError(`Cannot ask "${message}" without a terminal.`, { usage: true }));
  return { interactive: false, select: refuse, input: refuse, confirm: refuse, close() {} };
}
