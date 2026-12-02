/** An account server as a person reads it and as its mails name it: the host, and the port when it is not the usual one. */
export function serverName(server: string): string {
  return server.replace(/^https:\/\//, "");
}
