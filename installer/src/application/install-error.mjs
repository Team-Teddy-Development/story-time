// A failure the installer explains to the person. usage: true means the
// arguments were wrong, so the CLI also prints the usage and exits 2.
export class InstallError extends Error {
  constructor(message, { usage = false, cause } = {}) {
    super(message, cause ? { cause } : undefined);
    this.name = 'InstallError';
    this.usage = usage;
  }
}
