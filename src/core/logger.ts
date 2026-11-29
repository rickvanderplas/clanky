export interface Logger {
  debug(...args: unknown[]): void;
  info(...args: unknown[]): void;
  warn(...args: unknown[]): void;
  error(...args: unknown[]): void;
  child(scope: string): Logger;
}

export function createLogger(scope = "clanky", sink: Pick<Console, "debug" | "info" | "warn" | "error"> = console): Logger {
  const prefix = `[${scope}]`;
  return {
    debug: (...a) => sink.debug(prefix, ...a),
    info: (...a) => sink.info(prefix, ...a),
    warn: (...a) => sink.warn(prefix, ...a),
    error: (...a) => sink.error(prefix, ...a),
    child: (sub) => createLogger(`${scope}:${sub}`, sink),
  };
}
