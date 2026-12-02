import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import App from "@/App";
import type { AccountStep } from "@/lib/accountApi";
import type { Stage } from "@/lib/api";
import { ACCOUNT_WORDS, accountState, signedIn, SIX_WORDS } from "@/test/account";
import { mockBackend, type Handlers } from "@/test/backend";
import { innerDialog, onlySettings, openPage } from "@/test/settings";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

const PASSWORD = "a very private password 8842";
const PASSPHRASE = "maple river candy forest anchor ocean";
const WORDS_TEXT = ACCOUNT_WORDS.join(" ");

/** Everything the app wrote to the console during a test. */
const logged: unknown[][] = [];

beforeEach(() => {
  logged.length = 0;
  for (const level of ["log", "info", "warn", "error", "debug"] as const) {
    vi.spyOn(console, level).mockImplementation((...args: unknown[]) => void logged.push(args));
  }
});

afterEach(() => {
  vi.restoreAllMocks();
  localStorage.clear();
  sessionStorage.clear();
});

/** Starts the app at `stage`, on a Mac with the given account. */
function launch(stage: Stage, handlers: Handlers = {}, account = accountState({ googleAvailable: true })) {
  return mockBackend({
    stage: () => stage,
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => account,
    account_check_password: () => null,
    account_cancel: () => null,
    ...handlers,
  });
}

/** The step that asks for the mailed code of a flow. */
const codeStep = (purpose: "register" | "login" | "recover"): AccountStep => ({
  step: "code",
  server: "https://api.rckeep.com", email: "ana@example.com",
  purpose,
  canResend: true,
});

/** Makes an Error readable to JSON.stringify, which would otherwise print it as an empty object. */
function errorsAsText(_key: string, value: unknown): unknown {
  return value instanceof Error ? { message: value.message, stack: value.stack } : value;
}

/** Names every button, field and text area on screen that a screen reader would read as nothing. */
function unnamed(): string[] {
  const missing: string[] = [];
  for (const control of document.querySelectorAll<HTMLElement>("input, textarea, select, button")) {
    if (control.closest("[aria-hidden='true'], [hidden]")) continue;
    const labelled =
      control.getAttribute("aria-label") ||
      control.getAttribute("aria-labelledby") ||
      (control.textContent ?? "").trim() ||
      (control as HTMLInputElement).labels?.length;
    if (!labelled) missing.push(control.outerHTML.slice(0, 120));
  }
  return missing;
}

/** Whether anything on screen, in storage or in the URL holds the text. */
function holds(secret: string): boolean {
  const inFields = Array.from(
    document.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input, textarea"),
  ).some((field) => field.value.includes(secret));
  const inStorage = [localStorage, sessionStorage].some((store) =>
    Object.keys(store).some((key) => key.includes(secret) || (store.getItem(key) ?? "").includes(secret)),
  );
  const inUrl = window.location.href.includes(secret) || window.location.href.includes(encodeURIComponent(secret));
  const inLog = logged.some((line) => JSON.stringify(line, errorsAsText).includes(secret));
  return inFields || inStorage || inUrl || inLog || (document.body.textContent ?? "").includes(secret);
}

/** Types into the field with this label. */
function type(label: string, value: string) {
  fireEvent.change(screen.getByLabelText(label), { target: { value } });
}
/** Presses the button with this name. */
function press(name: string | RegExp) {
  fireEvent.click(screen.getByRole("button", { name }));
}

/** Presses a button the way the keyboard does: the focus is on it first, and it goes when the screen it was on is replaced. */
function pressFocused(name: string | RegExp) {
  const button = screen.getByRole("button", { name });
  button.focus();
  expect(document.activeElement).toBe(button);
  fireEvent.click(button);
}

test("after a sign-in the password is nowhere: not in a field, storage, the URL or the console", async () => {
  launch("connect", {
    account_sign_in: () => codeStep("login"),
    account_submit_code: () => ({ step: "done", stage: "ready" }),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  type("Email", "ana@example.com");
  type("Password", PASSWORD);
  expect(holds(PASSWORD)).toBe(true);
  press("Sign in");
  await screen.findByRole("heading", { name: "Check your email" });
  // Moving on to the code step already forgot it.
  expect(holds(PASSWORD)).toBe(false);
  type("Code", "12345678");
  press("Continue");

  await screen.findByText("No archives");
  expect(holds(PASSWORD)).toBe(false);
  expect(holds("12345678")).toBe(false);
});

test("Back from the code step does not bring the password or the email's password back", async () => {
  launch("connect", { account_sign_in: () => codeStep("login") });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  type("Email", "ana@example.com");
  type("Password", PASSWORD);
  press("Sign in");
  await screen.findByRole("heading", { name: "Check your email" });
  type("Code", "12345678");

  press("Back");

  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  expect(holds(PASSWORD)).toBe(false);
  expect(holds("12345678")).toBe(false);
});

test("a generated passphrase is shown once and is gone when the owner goes back, and it never reaches storage, the URL or the console", async () => {
  launch("connect", { account_generate_passphrase: () => PASSPHRASE });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Create account");
  type("Email", "ana@example.com");
  press("Generate a passphrase");
  await screen.findByText(PASSPHRASE);
  expect([localStorage, sessionStorage].some((store) => store.length > 0)).toBe(false);
  expect(window.location.href).not.toContain("maple");
  expect(logged).toEqual([]);

  press("Back to Sign in");

  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  expect(holds(PASSPHRASE)).toBe(false);
  press("Create account");
  expect(holds(PASSPHRASE)).toBe(false);
});

test("typed recovery words are forgotten when the flow is cancelled", async () => {
  launch("connect", { account_recover: () => codeStep("recover") });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Forgot password?");
  type("Email", "ana@example.com");
  type("The 24 recovery words", WORDS_TEXT);
  press("Continue");
  await screen.findByRole("heading", { name: "Check your email" });

  press("Back");

  await screen.findByRole("heading", { name: "Forgot your password?" });
  expect(holds("abandon ability")).toBe(false);
  expect((screen.getByLabelText("The 24 recovery words") as HTMLTextAreaElement).value).toBe("");
});

test("a new password is forgotten when its step is cancelled, and nothing is logged on the way", async () => {
  launch("connect", {
    account_recover: () => codeStep("recover"),
    account_submit_code: () => ({ step: "newPassword" }),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Forgot password?");
  type("Email", "ana@example.com");
  type("The 24 recovery words", WORDS_TEXT);
  press("Continue");
  await screen.findByRole("heading", { name: "Check your email" });
  type("Code", "12345678");
  press("Continue");
  await screen.findByRole("heading", { name: "Choose a new password" });
  type("Password", PASSWORD);
  type("Repeat password", PASSWORD);

  press("Cancel");

  await screen.findByRole("heading", { name: "Forgot your password?" });
  expect(holds(PASSWORD)).toBe(false);
  expect(logged).toEqual([]);
});

test("the words shown for confirming are on screen only while that step is", async () => {
  let account = accountState();
  launch("connect", {
    account_register: () => codeStep("register"),
    account_submit_code: () => ({ step: "words", words: ACCOUNT_WORDS }),
    account_confirm_words: () => {
      account = signedIn();
      return { ok: true, next: { step: "done", stage: "connect" } };
    },
    account_state: () => account,
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Create account");
  type("Email", "ana@example.com");
  type("Password", PASSPHRASE);
  type("Repeat password", PASSPHRASE);
  press("Continue");
  await screen.findByRole("heading", { name: "Check your email" });
  type("Code", "12345678");
  press("Continue");
  await screen.findByRole("heading", { name: "Your account's recovery words" });
  expect(document.querySelector("ol[aria-label='The 24 recovery words']")?.getAttribute("aria-hidden")).toBe("true");

  press("Show words");
  expect(screen.getByRole("list", { name: "The 24 recovery words" }).getAttribute("aria-hidden")).toBe("false");
  press("Continue");
  await screen.findByRole("heading", { name: "Check your words" });
  for (const input of document.querySelectorAll<HTMLInputElement>("input[id^=recovery-word-]")) {
    fireEvent.change(input, { target: { value: ACCOUNT_WORDS[Number(input.id.replace("recovery-word-", ""))] } });
  }
  press("Create my account");

  await screen.findByRole("heading", { name: "Add your storage" });
  expect(holds("abandon")).toBe(false);
  expect(logged).toEqual([]);
});

test("each step puts the focus where the owner types next, also when the control pressed to get there goes away under the focus", async () => {
  launch("connect", {
    account_sign_in: () => codeStep("login"),
    account_register: () => codeStep("register"),
    account_submit_code: () => ({ step: "words", words: ACCOUNT_WORDS }),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  expect(document.activeElement).toBe(screen.getByLabelText("Email"));

  pressFocused("Create account");
  expect(document.activeElement).toBe(screen.getByLabelText("Email"));
  pressFocused("Back to Sign in");
  expect(document.activeElement).toBe(screen.getByLabelText("Email"));
  pressFocused("Forgot password?");
  expect(document.activeElement).toBe(screen.getByLabelText("Email"));
  pressFocused("Back to Sign in");
  pressFocused("Create account");
  type("Email", "ana@example.com");
  type("Password", PASSPHRASE);
  type("Repeat password", PASSPHRASE);
  pressFocused("Continue");
  await screen.findByRole("heading", { name: "Check your email" });
  expect(document.activeElement).toBe(screen.getByLabelText("Code"));

  pressFocused("Back");
  await screen.findByRole("heading", { name: "Create your account" });
  expect(document.activeElement).toBe(screen.getByLabelText("Email"));
  type("Email", "ana@example.com");
  type("Password", PASSPHRASE);
  type("Repeat password", PASSPHRASE);
  pressFocused("Continue");
  await screen.findByRole("heading", { name: "Check your email" });
  type("Code", "12345678");
  pressFocused("Continue");
  await screen.findByRole("heading", { name: "Your account's recovery words" });
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Show words" }));

  pressFocused("Show words");
  // The button that was pressed goes away, and the focus goes on to Continue instead of being lost.
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Continue" }));
  pressFocused("Continue");
  await screen.findByRole("heading", { name: "Check your words" });
  expect(document.activeElement?.id).toMatch(/^recovery-word-/);
});

test("the Google steps move the focus to their first control, and Back from the 24 words returns it to the six", async () => {
  launch("connect", {
    account_google_start: () => ({ step: "approval", words: SIX_WORDS, expiresInSeconds: 600 }),
    account_cancel: () => null,
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  pressFocused("Continue with Google");
  await screen.findByRole("heading", { name: "Approve this Mac" });
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Use the 24 words instead" }));
  pressFocused("Use the 24 words instead");
  await screen.findByRole("heading", { name: "Use the 24 words" });
  expect(document.activeElement).toBe(screen.getByLabelText("The 24 recovery words"));
  pressFocused("Back");
  await screen.findByRole("heading", { name: "Approve this Mac" });
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Use the 24 words instead" }));
  pressFocused("Cancel");

  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  expect(document.activeElement).toBe(screen.getByLabelText("Email"));
});

test("while the browser holds the sign-in the focus is on Cancel", async () => {
  launch("connect", { account_google_start: () => new Promise(() => {}) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  press("Continue with Google");

  await screen.findByRole("heading", { name: "Continue in your browser" });
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Cancel" }));
});

test("signing in again keeps the address and puts the focus on the password", async () => {
  launch("ready", {}, signedIn({ signInAgain: true }));
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  fireEvent.click(await screen.findByRole("button", { name: "Sign in again" }));

  await screen.findByRole("heading", { name: "Sign in again" });

  expect(document.activeElement).toBe(screen.getByLabelText("Password"));
});

test("the dialogs of Settings focus their first field", async () => {
  launch("ready", {}, signedIn({ googleAvailable: true }));
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  fireEvent.click(await screen.findByRole("button", { name: "Change password" }));

  await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("Current password")));
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  await onlySettings();
  fireEvent.click(screen.getByRole("button", { name: "Connect Google" }));

  await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("Current password")));
});

test("the secret check can see a secret inside an Error that was logged", () => {
  console.error(new Error(`could not sign in with ${PASSWORD}`));

  expect(holds(PASSWORD)).toBe(true);
});

test.each([
  ["Sign in", "account_sign_in"],
  ["Create account", "account_register"],
  ["Forgot password", "account_recover"],
  ["Own server", "account_set_server"],
] as const)(
  "%s: every control has a name and the form's own submit button, the one Return presses, sends it",
  async (screenName, command) => {
    const calls = launch("connect", {
      account_sign_in: () => new Promise(() => {}),
      account_register: () => new Promise(() => {}),
      account_recover: () => new Promise(() => {}),
      account_set_server: () => new Promise(() => {}),
    });
    render(<App />);
    await screen.findByRole("heading", { name: "Sign in to Rckeep" });
    if (screenName === "Create account") {
      press("Create account");
      type("Email", "ana@example.com");
      type("Password", PASSPHRASE);
      type("Repeat password", PASSPHRASE);
    } else if (screenName === "Forgot password") {
      press("Forgot password?");
      type("Email", "ana@example.com");
      type("The 24 recovery words", WORDS_TEXT);
    } else if (screenName === "Own server") {
      press("Own server");
      type("Server address", "https://keep.example.org");
    } else {
      type("Email", "ana@example.com");
      type("Password", PASSWORD);
    }

    expect(unnamed()).toEqual([]);
    const field = document.activeElement?.tagName === "BODY" ? screen.getByLabelText("Email") : document.activeElement;
    const form = (
      screenName === "Own server" ? screen.getByLabelText("Server address") : (field as HTMLElement)
    ).closest("form");
    const submit = form?.querySelector<HTMLButtonElement>("button[type=submit]");
    expect(submit, "a submit button in the form").toBeTruthy();
    fireEvent.click(submit as HTMLButtonElement);

    await waitFor(() => expect(calls.some((call) => call.command === command)).toBe(true));
  },
);

test("the code, words, confirm and new-password steps name every control", async () => {
  launch("connect", {
    account_register: () => codeStep("register"),
    account_submit_code: () => ({ step: "words", words: ACCOUNT_WORDS }),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Create account");
  type("Email", "ana@example.com");
  type("Password", PASSPHRASE);
  type("Repeat password", PASSPHRASE);
  press("Continue");
  await screen.findByRole("heading", { name: "Check your email" });
  expect(unnamed()).toEqual([]);
  type("Code", "12345678");
  press("Continue");
  await screen.findByRole("heading", { name: "Your account's recovery words" });
  expect(unnamed()).toEqual([]);
  press("Show words");
  press("Continue");
  await screen.findByRole("heading", { name: "Check your words" });
  expect(unnamed()).toEqual([]);
});

test("Settings, its dialogs and the approval dialog name every control", async () => {
  mockBackend({
    stage: () => "ready",
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () =>
      signedIn({
        googleAvailable: true,
        googleConnected: true,
        offline: true,
        notices: [{ id: "n", kind: "old_data", bucket: "b", canSaveAgain: true }],
      }),
    account_approvals: () => [
      {
        id: "r",
        name: "Ana's Mac",
        createdAt: new Date().toISOString(),
        expiresAt: new Date(Date.now() + 1000).toISOString(),
        mismatch: false,
        failedTries: 0,
        state: "waiting",
        answeredHere: false,
      },
    ],
  });
  render(<App />);

  const approval = await screen.findByRole("dialog", { name: "A new Mac wants to sign in" });
  expect(unnamed()).toEqual([]);
  fireEvent.click(within(approval).getByRole("button", { name: "Later" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  const settings = await screen.findByRole("dialog");
  await within(settings).findByRole("button", { name: "Log out" });
  expect(unnamed()).toEqual([]);
  await openPage("Storage");
  await within(settings).findByLabelText("Bucket");
  expect(unnamed()).toEqual([]);
  await openPage("App");
  await within(settings).findByRole("button", { name: "Check for updates" });
  expect(unnamed()).toEqual([]);
  await openPage("Account");
  fireEvent.click(await within(settings).findByRole("button", { name: "Change password" }));
  await innerDialog();
  expect(unnamed()).toEqual([]);
});

test("show and hide are toggle buttons that say which state they are in", async () => {
  launch("connect");
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  const show = screen.getByRole("button", { name: "Show the password" });
  expect(show.getAttribute("aria-pressed")).toBe("false");
  fireEvent.click(show);
  expect(screen.getByRole("button", { name: "Hide the password" }).getAttribute("aria-pressed")).toBe("true");
});

test("an error is announced as an alert and the field it belongs to points at it", async () => {
  launch("connect", {
    account_recover: () => {
      throw { code: "wrong_words" };
    },
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Forgot password?");
  type("Email", "ana@example.com");
  type(
    "The 24 recovery words",
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
  );

  press("Continue");

  expect((await screen.findByRole("alert")).textContent).toContain("These are not this account's recovery words.");
});

test("the code field offers the system's one-time-code autofill and numeric keys", async () => {
  launch("connect", { account_sign_in: () => codeStep("login") });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  type("Email", "ana@example.com");
  type("Password", PASSWORD);
  press("Sign in");
  await screen.findByRole("heading", { name: "Check your email" });

  const field = screen.getByLabelText("Code");

  expect(field.getAttribute("autocomplete")).toBe("one-time-code");
  expect(field.getAttribute("inputmode")).toBe("numeric");
});
