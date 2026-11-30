// Output port on two writable streams.
export function streamOutput(stdout, stderr) {
  return {
    info: (line) => stdout.write(`${line}\n`),
    warn: (line) => stderr.write(`${line}\n`),
  };
}
