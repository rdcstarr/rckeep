// Drives the built app's own window through its real screens, as four profiles (four Linux users, so each has its own
// Keychain item): one creates an account, adds a storage and uploads a folder; one signs in with a mailed code and sees the
// archive; one recovers the account with the 24 words and a code; one finds the old password refused and signs in with the
// new one. Runs inside the image of ./Dockerfile, started by run.sh.
//
// Writes $OUT/results.json (id, status passed / failed / not_seen, detail) and screenshots under $OUT/shots. No screenshot
// is taken while a secret is on screen, and nothing a field was given is ever part of what is written.

import { execFileSync, spawn } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { randomBytes } from "node:crypto";
import { Session, sleep } from "./webdriver.mjs";

/** The variable `name`, or `fallback` when it is unset; a missing one with no fallback stops the run. */
const env = (name, fallback) => {
  const value = process.env[name] ?? fallback;
  if (value === undefined || value === "") throw new Error(`${name} is not set`);
  return value;
};

const URL_UNDER_TEST = env("RCKEEP_E2E_URL");
/** Whether the service under test is the one the app uses by itself. */
const HOSTED = URL_UNDER_TEST.replace(/\/+$/, "") === "https://api.rckeep.com";
const CA = process.env.RCKEEP_E2E_CA || "";
const MAIL_CMD = env("RCKEEP_E2E_MAIL_CMD");
const APP = env("RCKEEP_APP");
const OUT = env("RCKEEP_E2E_OUT", "/out");
const S3 = { address: env("RCKEEP_E2E_S3_ADDRESS"), bucket: env("RCKEEP_E2E_S3_BUCKET"), key: env("RCKEEP_E2E_S3_KEY"), secret: env("RCKEEP_E2E_S3_SECRET"), dir: env("RCKEEP_E2E_S3_DIR") };

// The address was written to the ledger on the host before this started, and is deleted from there when it ends.
const email = env("RCKEEP_E2E_EMAIL");
const password = `e2e-${randomBytes(16).toString("hex")}`;
const newPassword = `e2e-${randomBytes(16).toString("hex")}`;
const ARCHIVE = "e2e-docs";

mkdirSync(join(OUT, "shots"), { recursive: true });

// ---------------------------------------------------------------------------------------------------------------- results

const results = [];
let shots = 0;
// True from before a secret is put on screen until the screen after it was seen, whatever the page says.
let secretExpected = false;

/** Records one check; a failed one is also printed as an error line. */
function record(id, status, detail = "") {
  const clean = String(detail).replace(/\s+/g, " ").slice(0, 400);
  results.push({ id, status, detail: clean });
  console.log(`[${status}] ${id}: ${clean}`);
}

/** Runs one check: a thrown error fails it, and a check whose prerequisite did not pass is not seen. */
async function step(id, needs, body) {
  const missing = needs.filter((need) => results.find((result) => result.id === need)?.status !== "passed");
  if (missing.length > 0) {
    record(id, "not_seen", `needs ${missing.join(", ")}, which did not pass`);
    return;
  }
  try {
    record(id, "passed", (await body()) ?? "");
  } catch (error) {
    const session = profiles.map((profile) => profile.session).filter(Boolean).at(-1);
    record(id, "failed", `${error.message}${session ? ` (the screen says: ${await problems(session)})` : ""}`);
    if (session) await shot(session, `failed-${id}`);
  }
}

/** What the app says in its status and error lines, which hold messages and never a typed value. */
async function problems(session) {
  try {
    const lines = await session.run(
      `return [...document.querySelectorAll("[role=status], [role=alert], .text-destructive, [data-slot=alert]")].map((el) => el.textContent.trim()).filter(Boolean);`,
    );
    return lines.length ? lines.join(" | ") : "no message";
  } catch {
    return "unknown";
  }
}

/**
 * Whether the page holds what no picture may show: the list of the account's words, blurred or not (it is in the page either
 * way), words being retyped or typed, the code step, whose text names the address, or an address typed into a field.
 */
async function secretVisible(session) {
  return session.run(`
    if (document.querySelector("ol[aria-label]") || document.querySelector("input[aria-label='Code']")) return true;
    const filled = (element) => element !== null && element.value !== "";
    return filled(document.querySelector("#recover-words"))
      || [...document.querySelectorAll("input[id^='recovery-word-']")].some(filled)
      || [...document.querySelectorAll("input[type='email']")].some(filled);`);
}

/** Saves a screenshot of `session` as the next numbered file, unless a secret is on screen or may be, or that cannot be told. */
async function shot(session, name) {
  try {
    if (secretExpected || (await secretVisible(session))) {
      console.log(`no screenshot "${name}": a secret is on the screen`);
      return;
    }
    shots += 1;
    writeFileSync(join(OUT, "shots", `${String(shots).padStart(2, "0")}-${name}.png`), Buffer.from(await session.screenshot(), "base64"));
  } catch {
    // A picture that could not be taken costs only the picture.
  }
}

// ---------------------------------------------------------------------------------------------------------------- profiles

/** Whether anything answers WebDriver's status on the port. */
async function answers(port) {
  try {
    await fetch(`http://127.0.0.1:${port}/status`, { signal: AbortSignal.timeout(2000) });
    return true;
  } catch {
    return false;
  }
}

const children = [];
const profiles = [];

/**
 * One profile: a Linux user with its own home and Keychain item, and the driver and session of its app. The Keychain of the
 * Linux backend is the kernel's keyring, which a process finds through its session and its user's persistent keyring: so the
 * profile is a user of its own, and starts with a session keyring of its own.
 */
class Profile {
  constructor(number) {
    this.user = `e2e${number}`;
    this.port = 4440 + number;
    this.native = 4540 + number;
    this.session = null;
    this.driver = null;
    this.wipeKeychain();
    profiles.push(this);
  }

  /**
   * Empties this user's keyrings. The kernel keeps them beyond the container, in the host's own table of users, for as long as the
   * persistent keyring lives (days), so a profile never starts on what an earlier run left and leaves nothing behind.
   */
  wipeKeychain() {
    execFileSync(
      "runuser",
      ["-u", this.user, "--", "keyctl", "session", "-", "sh", "-c", 'keyctl clear "$(keyctl get_persistent @s)"; keyctl clear @s'],
      { stdio: "ignore" },
    );
  }

  /** Starts the app as this user and waits for its first screen. */
  async launch() {
    secretExpected = false;
    // Whatever answers on the port after the start must be the driver started here, not one already there.
    if (await answers(this.port)) throw new Error(`something already answers on port ${this.port}`);
    this.driver = spawn(
      "runuser",
      ["-u", this.user, "--", "keyctl", "session", "-", "dbus-run-session", "--", "env", `HOME=/home/${this.user}`, `DISPLAY=${process.env.DISPLAY}`,
        "WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1", "tauri-driver", "--port", String(this.port), "--native-port", String(this.native),
        "--native-driver", "/usr/bin/WebKitWebDriver"],
      { stdio: "ignore", detached: true },
    );
    children.push(this.driver);
    for (let tries = 0; tries < 100 && !(await answers(this.port)); tries++) await sleep(200);
    if (this.driver.exitCode !== null || !(await answers(this.port))) throw new Error("the driver did not start, or it is not the one that answers");
    this.session = new Session(this.port);
    await this.session.open(APP);
    await this.session.waitFor("//*[@id='root']//h1 | //*[@id='root']//h2 | //*[@id='root']//button", "the app's first screen", 60);
  }

  /** Quits the app and its driver. */
  async quit() {
    await this.session?.close();
    this.session = null;
    if (this.driver?.pid) {
      try {
        process.kill(-this.driver.pid, "SIGKILL");
      } catch {
        // Already gone.
      }
    }
    this.driver = null;
  }
}

// ---------------------------------------------------------------------------------------------------------------- screens

/** The text as an XPath string literal, which has no escapes: it is quoted with whichever quote it does not hold. */
const q = (text) => (!text.includes("'") ? `'${text}'` : !text.includes('"') ? `"${text}"` : `concat('${text.replaceAll("'", `', "'", '`)}')`);
/** The XPath of the button named `text`. */
const buttonXpath = (text) => `//button[normalize-space(.)=${q(text)}]`;
/** The XPath of the field inside the label named `label`, or the field that is named by `aria-label` alone. */
const fieldXpath = (label) =>
  `//label[span[normalize-space(.)=${q(label)}]]//*[self::input or self::textarea] | //*[(self::input or self::textarea) and @aria-label=${q(label)}]`;
/** The XPath of the innermost element that holds `text`. */
const textXpath = (text) => `//*[contains(normalize-space(.), ${q(text)}) and not(.//*[contains(normalize-space(.), ${q(text)})])]`;

/** Waits for a screen to say `text`. */
async function sees(session, text, seconds = 30) {
  await session.waitFor(textXpath(text), `"${text}"`, seconds);
}

/** Types `value` into the field labelled `label`. */
async function type(session, label, value) {
  await session.fill(await session.waitFor(fieldXpath(label), `the field "${label}"`), value);
}

/** Presses the enabled button named `text`. */
async function press(session, text, seconds = 30) {
  const until = Date.now() + seconds * 1000;
  while (Date.now() < until) {
    const element = await session.find("xpath", `${buttonXpath(text)}[not(@disabled)]`);
    if (element) return session.click(element);
    await sleep(200);
  }
  throw new Error(`never saw an enabled button "${text}"`);
}

/** The newest eight-digit code mailed to `address` after `since`, asked of the mail command until it answers. */
async function mailedCode(address, since) {
  for (let tries = 0; tries < 90; tries++) {
    try {
      const out = execFileSync("sh", ["-c", `${MAIL_CMD} "$@"`, "sh", address, since], { stdio: ["ignore", "pipe", "ignore"] }).toString().trim();
      if (/^[0-9]{8}$/.test(out)) return out;
    } catch {
      // Not mailed yet.
    }
    await sleep(1000);
  }
  throw new Error("no code was mailed within 90 seconds");
}

/** Points the Sign in screen of `session` at the service under test and says what the screen then says. */
async function useServer(session) {
  // The hosted service is what the app uses unless told otherwise: there is nothing to choose.
  if (HOSTED) return;
  const toggle = await session.waitFor(buttonXpath("Own server"), "the Own server toggle");
  if (!(await session.has(fieldXpath("Server address")))) await session.click(toggle);
  await type(session, "Server address", URL_UNDER_TEST);
  await press(session, "Use this server");
}

/** Waits until the screen says which service is used: its own line for another than the hosted one, the plain Sign in screen for that. */
async function seesServer(session) {
  if (HOSTED) {
    await session.waitFor(buttonXpath("Own server"), "the Own server toggle");
    if (await session.has("//*[contains(text(), 'Using your own server')]")) throw new Error("the screen names another service than the hosted one");
    return;
  }
  await sees(session, `Using your own server: ${URL_UNDER_TEST.replace(/^https:\/\//, "").replace(/\/+$/, "")}`);
}

/** Signs `address` in on the Sign in screen with the password and the mailed code. */
async function signIn(session, address, secret) {
  await type(session, "Email", address);
  await type(session, "Password", secret);
  const since = new Date().toISOString();
  await press(session, "Sign in");
  await sees(session, "Check your email");
  secretExpected = true;
  await type(session, "Code", await mailedCode(address, since));
  await press(session, "Continue");
  await seesLibrary(session);
  secretExpected = false;
}

/** Waits for the library of the account's storage to be open. */
async function seesLibrary(session) {
  await session.waitFor("//ul[@role='listbox'] | //*[normalize-space(.)='Drag a file or folder here.']", "the library", 60);
}

/** Waits for the library to list the archive. */
async function seesArchive(session) {
  await session.waitFor(`//ul[@role='listbox']//*[@role='option'][contains(normalize-space(.), ${q(ARCHIVE)})]`, `the archive ${ARCHIVE} in the list`, 60);
}

// ---------------------------------------------------------------------------------------------------------------- the flows

/** Installs the CA that vouches for the service into the system's store, as an owner's machine would trust one. */
function trustTheAuthority() {
  execFileSync("cp", [CA, "/usr/local/share/ca-certificates/rckeep-e2e.crt"]);
  execFileSync("update-ca-certificates", [], { stdio: "ignore" });
}

const facts = {
  service: new URL(URL_UNDER_TEST).host,
  certificate: CA ? "a throwaway authority, installed in the system store during the run" : "a public authority",
  webkitGtkDriver: tryRun("dpkg-query", ["-W", "-f=${Version}", "webkit2gtk-driver"]),
  tauriDriver: process.env.TAURI_DRIVER_VERSION ?? "unknown",
  commit: process.env.RCKEEP_COMMIT ?? "unknown",
};

/** What a command prints, or why it could not run. */
function tryRun(command, args) {
  try {
    return execFileSync(command, args, { stdio: ["ignore", "pipe", "ignore"] }).toString().trim().split("\n")[0];
  } catch {
    return "unknown";
  }
}

/** The 24 words the Words screen shows, read after the owner presses Show words. */
async function shownWords(session) {
  const words = await session.run(
    `return [...document.querySelectorAll("ol[aria-label] li")].map((li) => li.lastElementChild.textContent.trim());`,
  );
  return words;
}

/** Puts a folder with one small file in front of the app the way the window receives a dropped folder, and returns its path. */
async function dropFolder(session) {
  const parent = mkdtempSync(join(tmpdir(), "e2e-"));
  const folder = join(parent, ARCHIVE);
  mkdirSync(folder);
  writeFileSync(join(folder, "a.txt"), "alpha");
  // The app runs as another user than this script.
  chmodSync(parent, 0o755);
  await session.run(
    `window.__TAURI_INTERNALS__.invoke("plugin:event|emit_to", { target: { kind: "Webview", label: "main" }, event: "tauri://drag-drop", payload: { paths: [arguments[0]], position: { x: 100, y: 100 } } }); return true;`,
    folder,
  );
}

/** How many entries the served storage holds in its bucket. */
function bucketEntries() {
  const folder = join(S3.dir, S3.bucket);
  return existsSync(folder) ? readdirSync(folder, { recursive: true }).length : 0;
}

/** The flows, in order. */
async function main() {
  const first = new Profile(1);
  let words = [];

  // The window of a Mac that does not trust the service: the certificate is refused and nothing is sent.
  if (CA) {
    await step("tls.untrusted-refused", [], async () => {
      await first.launch();
      await shot(first.session, "sign-in");
      await useServer(first.session);
      await sees(first.session, "The server's certificate is not valid.");
      await shot(first.session, "certificate-refused");
      await first.quit();
      return "before the authority is in the system store the app refuses the service's certificate";
    });
    trustTheAuthority();
  } else {
    record("tls.untrusted-refused", "not_seen", "the service's certificate is vouched for by a public authority, so there is none to refuse");
  }

  await step("tls.system-store", [], async () => {
    await first.quit();
    await first.launch();
    await useServer(first.session);
    await seesServer(first.session);
    return CA ? "with the authority installed system-wide the app accepts the service: it follows the system's store" : "a public authority is accepted";
  });

  await step("create.code-step", ["tls.system-store"], async () => {
    const session = first.session;
    await press(session, "Create account");
    await type(session, "Email", email);
    await type(session, "Password", password);
    await type(session, "Repeat password", password);
    const since = new Date().toISOString();
    first.since = since;
    await press(session, "Continue");
    await sees(session, "Check your email");
    return "a code is asked for after the address and a password that passes the floor";
  });

  await step("create.words", ["create.code-step"], async () => {
    const session = first.session;
    secretExpected = true;
    await type(session, "Code", await mailedCode(email, first.since));
    await press(session, "Continue");
    await sees(session, "Your account's recovery words");
    await press(session, "Show words");
    words = await shownWords(session);
    if (words.length !== 24 || words.some((word) => word === "")) throw new Error(`the screen shows ${words.length} words`);
    return "the mailed code opened the 24 words, shown only after Show words";
  });

  await step("create.account", ["create.words"], async () => {
    const session = first.session;
    await press(session, "Continue");
    await sees(session, "Check your words");
    secretExpected = false;
    await shot(session, "retype");
    // Which three words are asked is the screen's choice: read it from the labels.
    const numbers = await session.run(
      `return [...document.querySelectorAll("input[id^='recovery-word-']")].map((input) => Number(input.id.replace("recovery-word-", "")));`,
    );
    if (numbers.length !== 3) throw new Error(`the screen asks for ${numbers.length} words`);
    secretExpected = true;
    for (const index of numbers) {
      await session.fill(await session.waitFor(`//input[@id='recovery-word-${index}']`, `the field of word ${index + 1}`), words[index]);
    }
    await press(session, "Create my account");
    await sees(session, "Add your storage");
    secretExpected = false;
    await shot(session, "add-storage");
    return "three retyped words created the account and led to adding a storage";
  });

  await step("storage.add", ["create.account"], async () => {
    const session = first.session;
    await session.fill(await session.waitFor("//input[@id='connection-address']", "the address field"), S3.address);
    await session.fill(await session.waitFor("//input[@id='connection-bucket']", "the bucket field"), S3.bucket);
    await session.fill(await session.waitFor("//input[@id='connection-accessKeyId']", "the key field"), S3.key);
    await session.fill(await session.waitFor("//input[@id='connection-secretKey']", "the secret field"), S3.secret);
    await sees(session, "The connection works. Save to use it.", 60);
    await press(session, "Save");
    await sees(session, "Drag a file or folder here.", 60);
    await shot(session, "library-empty");
    return "an empty bucket from rclone serve s3 was tested, saved in the account and opened as an empty library";
  });

  record(
    "upload.native-drop",
    "not_seen",
    "a drag from the desktop cannot be made through WebDriver: the window is handed the drop event its own shell emits, with a folder's path",
  );

  await step("upload.archive", ["storage.add"], async () => {
    const session = first.session;
    const before = bucketEntries();
    await dropFolder(session);
    await sees(session, "Upload a folder");
    await shot(session, "upload-dialog");
    await press(session, "Upload");
    await seesArchive(session);
    const until = Date.now() + 60_000;
    while (bucketEntries() <= before && Date.now() < until) await sleep(500);
    if (bucketEntries() <= before) throw new Error(`the bucket held ${before} entries before the upload and ${bucketEntries()} after it`);
    await shot(session, "library-uploaded");
    return `the dropped folder became the archive ${ARCHIVE}, listed in the library and held in the bucket (${before} entries before, ${bucketEntries()} after)`;
  });

  // A second profile: nothing saved, its own Keychain item, the same account.
  const second = new Profile(2);
  await step("signin.second-profile", ["create.account"], async () => {
    await second.launch();
    await useServer(second.session);
    await seesServer(second.session);
    await signIn(second.session, email, password);
    return "the password and the mailed code were accepted";
  });
  await step("signin.archive-seen", ["signin.second-profile", "upload.archive"], async () => {
    await seesArchive(second.session);
    await shot(second.session, "second-profile-library");
    return `the second profile lists ${ARCHIVE} without any storage detail typed`;
  });

  // A third one that lost the password: the 24 words and a mailed code.
  const third = new Profile(3);
  await step("recover.new-password", ["create.words"], async () => {
    await third.launch();
    await useServer(third.session);
    await seesServer(third.session);
    const session = third.session;
    await press(session, "Forgot password?");
    await sees(session, "Forgot your password?");
    await shot(session, "recover");
    await type(session, "Email", email);
    secretExpected = true;
    await session.fill(await session.waitFor("//textarea[@id='recover-words']", "the field of the 24 words"), words.join(" "));
    const since = new Date().toISOString();
    await press(session, "Continue");
    await sees(session, "Check your email");
    await type(session, "Code", await mailedCode(email, since));
    await press(session, "Continue");
    await sees(session, "Choose a new password");
    secretExpected = false;
    await shot(session, "new-password");
    await type(session, "Password", newPassword);
    await type(session, "Repeat password", newPassword);
    await press(session, "Set the new password");
    await seesLibrary(session);
    return "the 24 words and the mailed code let a new password be chosen, and the account's library opened";
  });
  await step("recover.archive-seen", ["recover.new-password", "upload.archive"], async () => {
    await seesArchive(third.session);
    await shot(third.session, "third-profile-library");
    return `the recovered profile lists ${ARCHIVE}`;
  });

  // A fourth one: the old password no longer opens the account and the new one does, with a mailed code.
  const fourth = new Profile(4);
  await step("recover.old-password-refused", ["recover.new-password"], async () => {
    await fourth.launch();
    await useServer(fourth.session);
    await seesServer(fourth.session);
    await type(fourth.session, "Email", email);
    await type(fourth.session, "Password", password);
    await press(fourth.session, "Sign in");
    await sees(fourth.session, "The email or the password is wrong.");
    if (await fourth.session.has(fieldXpath("Code"))) throw new Error("a code was asked for after a wrong password");
    return "the password from before the recovery is refused, and no code is asked for";
  });
  await step("recover.new-password-signs-in", ["recover.old-password-refused", "upload.archive"], async () => {
    await signIn(fourth.session, email, newPassword);
    await seesArchive(fourth.session);
    await shot(fourth.session, "fourth-profile-library");
    return `the new password and a mailed code sign a fourth profile in, and it lists ${ARCHIVE}`;
  });
}

/** Stops everything this run started. */
async function cleanUp() {
  for (const profile of profiles) {
    await profile.quit();
    profile.wipeKeychain();
  }
  for (const child of children) {
    try {
      process.kill(-child.pid, "SIGKILL");
    } catch {
      // Already gone.
    }
  }
}

let finishing = false;

/** Stops everything, writes the results and ends the process; the first call is the only one that does. */
async function finish(crashed) {
  if (finishing) return;
  finishing = true;
  try {
    await cleanUp();
  } catch (error) {
    record("cleanup", "failed", error.message);
  }
  if (crashed) record("run", "failed", crashed.message);
  const counts = Object.fromEntries(["passed", "failed", "not_seen"].map((status) => [status, results.filter((result) => result.status === status).length]));
  writeFileSync(join(OUT, "results.json"), JSON.stringify({ facts, counts, results }, null, 2));
  console.log(`${counts.passed} passed, ${counts.failed} failed, ${counts.not_seen} not seen`);
  process.exit(counts.failed === 0 ? 0 : 1);
}

// run.sh passes an interruption on: the apps are quit and the keyrings emptied before anything ends.
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => void finish(new Error(`interrupted by ${signal}`)));

try {
  await main();
  await finish(null);
} catch (error) {
  await finish(error);
}
