// Prints the newest eight-digit code mailed to an address after a time, read from a mailbox over IMAP: the mail command of a run
// against production, where the addresses are those of a throwaway mailbox. No dependency: Node's own tls, LOGIN, SEARCH, FETCH.
// Usage: node mail-imap.mjs <address> <since, RFC 3339>
// Prints nothing and exits 1 when no such mail has arrived yet, so that the caller asks again.
//
// What is newer is decided by the mailbox's UIDs, which only grow, and not by its clock: a mail counts when it arrived after
// `since` less a margin of five minutes, which a clock a little behind cannot hide it behind. A code is handed out once in a run:
// the UIDs already handed out are kept in the file RCKEEP_E2E_IMAP_STATE names, which is private to the run, so a code from
// earlier in the run is never handed out again, and the newest mail that was not handed out is.
//
// The credentials are read from the file RCKEEP_E2E_IMAP_FILE names, never from an argument: lines of `key=value`.
//   host=imap.example.org
//   port=993                  (993 when absent)
//   user=...
//   password=...
//   mailbox=INBOX             (INBOX when absent)
//   ca=/path/to/ca.pem        (optional: an authority to trust besides the system's)
//   tls=none                  (only for a server on this machine's loopback, which a test runs; the default is TLS from the first byte)
// Nothing the file holds is printed.

import { closeSync, existsSync, openSync, readFileSync, renameSync, unlinkSync, writeFileSync } from "node:fs";
import net from "node:net";
import tls from "node:tls";

/** How far behind its clock the mailbox may be and still show a mail, in milliseconds. */
const MARGIN_MS = 5 * 60 * 1000;

const [address, sinceText] = process.argv.slice(2);
if (!address || !sinceText || Number.isNaN(Date.parse(sinceText))) {
  console.error("usage: node mail-imap.mjs <address> <since, RFC 3339>");
  process.exit(2);
}
const since = new Date(sinceText);
// The earliest arrival that counts: INTERNALDATE has no fraction of a second, and the mailbox's clock may be a little behind.
const earliest = new Date(Math.floor(since.getTime() / 1000) * 1000 - MARGIN_MS);
const file = process.env.RCKEEP_E2E_IMAP_FILE;
const stateFile = process.env.RCKEEP_E2E_IMAP_STATE;
if (!file || !stateFile) {
  console.error("RCKEEP_E2E_IMAP_FILE names the file of the mailbox's credentials, and RCKEEP_E2E_IMAP_STATE a file private to this run");
  process.exit(2);
}

/** The `key=value` lines of the credentials file. */
function readSettings(path) {
  const settings = {};
  for (const line of readFileSync(path, "utf8").split("\n")) {
    const at = line.indexOf("=");
    if (at > 0 && !line.startsWith("#")) settings[line.slice(0, at).trim()] = line.slice(at + 1).trim();
  }
  return settings;
}

/** A value as an IMAP quoted string; one that holds a line break cannot be, and stops the run. */
function quoted(value) {
  if (/[\r\n]/.test(value)) throw new Error("a value holds a line break");
  return `"${value.replaceAll("\\", "\\\\").replaceAll('"', '\\"')}"`;
}

/** The date IMAP's SINCE takes, which has no time: the day before `date`, so that no time zone makes it miss. */
function searchDay(date) {
  const day = new Date(date.getTime() - 24 * 3600 * 1000);
  const months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
  return `${day.getUTCDate()}-${months[day.getUTCMonth()]}-${day.getUTCFullYear()}`;
}

/** Runs `body` while holding the lock on the state file, which the commands of one run, started side by side, share. */
async function withState(body) {
  const lock = `${stateFile}.lock`;
  let held = null;
  for (let tries = 0; tries < 300 && held === null; tries++) {
    try {
      held = openSync(lock, "wx", 0o600);
    } catch {
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
  }
  if (held === null) throw new Error("the state file is locked");
  try {
    const handed = new Set(existsSync(stateFile) ? JSON.parse(readFileSync(stateFile, "utf8")) : []);
    const answer = await body(handed);
    writeFileSync(`${stateFile}.next`, JSON.stringify([...handed]), { mode: 0o600 });
    renameSync(`${stateFile}.next`, stateFile);
    return answer;
  } finally {
    closeSync(held);
    unlinkSync(lock);
  }
}

/** A connection that sends one command at a time and returns what the server said up to that command's tagged answer. */
class Imap {
  constructor(socket) {
    this.socket = socket;
    this.buffer = "";
    this.tag = 0;
    this.waiting = null;
    socket.setEncoding("utf8");
    socket.on("data", (chunk) => {
      this.buffer += chunk;
      this.check();
    });
    socket.on("error", (error) => this.waiting?.reject(error));
    socket.on("close", () => this.waiting?.reject(new Error("the server closed the connection")));
  }

  /** Settles the command that waits when its tagged answer, or the greeting, has arrived. */
  check() {
    if (!this.waiting) return;
    const { tag, resolve, reject } = this.waiting;
    const end = tag === null ? /^\* (OK|PREAUTH|BYE)[^\n]*\r?\n/ : new RegExp(`^${tag} (OK|NO|BAD)[^\\n]*\\r?\\n`, "m");
    const found = end.exec(this.buffer);
    if (!found) return;
    const text = this.buffer.slice(0, found.index + found[0].length);
    this.buffer = this.buffer.slice(found.index + found[0].length);
    this.waiting = null;
    if (found[1] === "OK" || found[1] === "PREAUTH") resolve(text);
    else reject(new Error(`the server answered ${found[1]} to a command`));
  }

  /** Waits for the server's greeting. */
  greeting() {
    return new Promise((resolve, reject) => {
      this.waiting = { tag: null, resolve, reject };
      this.check();
    });
  }

  /** Sends a command and returns the server's answer to it. */
  send(command) {
    const tag = `a${++this.tag}`;
    return new Promise((resolve, reject) => {
      this.waiting = { tag, resolve, reject };
      this.socket.write(`${tag} ${command}\r\n`);
    });
  }
}

/** Opens the connection the settings describe. */
function connect(settings) {
  const host = settings.host;
  const port = Number(settings.port ?? 993);
  return new Promise((resolve, reject) => {
    let socket;
    if (settings.tls === "none") {
      // Sent in the clear: only to this machine's own loopback, which is where a test's server is.
      if (!["127.0.0.1", "::1", "localhost"].includes(host)) throw new Error("tls=none is for a loopback server only");
      socket = net.connect({ host, port }, () => resolve(socket));
    } else {
      const options = { host, port, servername: host, rejectUnauthorized: true };
      if (settings.ca) options.ca = [...tls.rootCertificates, readFileSync(settings.ca, "utf8")];
      socket = tls.connect(options, () => resolve(socket));
    }
    socket.on("error", reject);
    socket.setTimeout(30_000, () => socket.destroy(new Error("the server did not answer in time")));
  });
}

/** The code in a mail's text, which is the only eight digits there. */
function codeIn(text) {
  return /(?:^|[^0-9])([0-9]{8})(?:[^0-9]|$)/.exec(text)?.[1] ?? null;
}

/** Reads the mailbox and returns the code of the newest mail to `address` that arrived after `since` and was not handed out, or null. */
async function newestCode(settings, handed) {
  const imap = new Imap(await connect(settings));
  try {
    await imap.greeting();
    await imap.send(`LOGIN ${quoted(settings.user)} ${quoted(settings.password)}`);
    await imap.send(`EXAMINE ${quoted(settings.mailbox ?? "INBOX")}`);
    const found = await imap.send(`UID SEARCH SINCE ${searchDay(earliest)} TO ${quoted(address)}`);
    const uids = (/^\* SEARCH([0-9 ]*)/m.exec(found)?.[1] ?? "").split(" ").filter(Boolean).map(Number);
    // The highest UID first: the mailbox's own order of arrival decides which is newest.
    for (const uid of uids.sort((a, b) => b - a)) {
      if (handed.has(uid)) continue;
      // The first part is the plain text; a boundary or the HTML could hold eight digits that are not the code.
      const fetched = await imap.send(`UID FETCH ${uid} (INTERNALDATE BODY.PEEK[1])`);
      const received = /INTERNALDATE "([^"]+)"/.exec(fetched)?.[1];
      const when = received ? new Date(received.replace(/^(\d+)-(\w+)-(\d+) /, "$1 $2 $3 ")) : null;
      const code = codeIn(fetched.slice(Math.max(0, fetched.indexOf("BODY[1]"))));
      if (when && when >= earliest && code) {
        handed.add(uid);
        return code;
      }
    }
    return null;
  } finally {
    // Said and not waited for: what the server answers to it changes nothing.
    imap.socket.write("zz LOGOUT\r\n");
    imap.socket.destroy();
  }
}

try {
  const code = await withState((handed) => newestCode(readSettings(file), handed));
  if (code === null) process.exit(1);
  console.log(code);
} catch (error) {
  // What went wrong, never what was sent: the message holds no credential.
  console.error(`mail-imap: ${error.message}`);
  process.exit(1);
}
