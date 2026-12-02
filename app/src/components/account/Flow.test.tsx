import { fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import App from "@/App";
import type { AccountState } from "@/lib/accountApi";
import type { Stage } from "@/lib/api";
import { ACCOUNT_WORDS, accountState, signedIn } from "@/test/account";
import { mockBackend, type Handlers } from "@/test/backend";
import { readySave } from "@/test/save";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

/** Starts the app at `stage` on a Mac whose account is `account`. */
function launch(stage: Stage, account: AccountState, handlers: Handlers = {}) {
  return mockBackend({
    stage: () => stage,
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => account,
    account_check_password: () => null,
    ...handlers,
  });
}

const PASSPHRASE = "maple river candy forest anchor ocean";

afterEach(() => {
  localStorage.clear();
});

test("signed in with no storage: the app opens on adding one, with Log out, and the first press of Save is explicit", async () => {
  const calls = launch("connect", signedIn(), {
    test_connection: () => ({ ok: true }),
    save_connection: () => "ready",
  });
  render(<App />);

  expect(await screen.findByRole("heading", { name: "Add your storage" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Log out" })).toBeTruthy();
  for (const [label, value] of Object.entries({
    "S3 address": "https://s3.example.com",
    Bucket: "archive",
    "Access Key ID": "GK123",
    "Secret Key": "secret",
  })) {
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  }

  const save = await readySave();
  expect(calls.some((call) => call.command === "save_connection")).toBe(false);
  fireEvent.click(save);

  expect(await screen.findByText("No archives", {}, { timeout: 4000 })).toBeTruthy();
  expect(calls.filter((call) => call.command === "save_connection")).toHaveLength(1);
});

test("Log out on the add-storage screen asks first and then returns to Sign in", async () => {
  let account = signedIn();
  const calls = launch("connect", account, {
    account_state: () => account,
    account_log_out: () => {
      account = accountState();
      return { sessionEnded: true, stage: "connect" };
    },
  });
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Log out" }));

  const alert = await screen.findByRole("alertdialog");
  expect(within(alert).getByText(/This Mac forgets the account, its session and its storages\./)).toBeTruthy();
  fireEvent.click(within(alert).getByRole("button", { name: "Log out" }));

  expect(await screen.findByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
  expect(calls.filter((call) => call.command === "account_log_out")).toHaveLength(1);
});

test("logging out of a Mac with a storage the service could not be told about says so on Sign in", async () => {
  let account = signedIn({ offline: true });
  let loggedOut = false;
  mockBackend({
    stage: () => (loggedOut ? "connect" : "ready"),
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => account,
    account_log_out: () => {
      account = accountState();
      loggedOut = true;
      return { sessionEnded: false, stage: "connect" };
    },
  });
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  fireEvent.click(await screen.findByRole("button", { name: "Log out" }));
  fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Log out" }));

  expect(await screen.findByText(/Logged out on this Mac, but the service could not be told/)).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
});

test("the update prompt is on Sign in, because a Mac the service refuses never reaches the library", async () => {
  const { fakeUpdater } = await import("@/test/updater");
  fakeUpdater("0.3.0");
  launch("connect", accountState());
  render(<App />);

  expect(await screen.findByRole("button", { name: "Update to 0.3.0" })).toBeTruthy();
});

test("a failing account read keeps the app on its launch failure with Try again", async () => {
  mockBackend({
    stage: () => "connect",
    account_state: () => {
      throw "boom";
    },
  });
  render(<App />);

  expect(await screen.findByText("Rckeep could not start.")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Try again" })).toBeTruthy();
});

/** Gets to the account's words step from the Sign in screen. */
async function toWordsStep() {
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  fireEvent.click(screen.getByRole("button", { name: "Create account" }));
  fireEvent.change(screen.getByLabelText("Email"), { target: { value: "ana@example.com" } });
  fireEvent.change(screen.getByLabelText("Password"), { target: { value: PASSPHRASE } });
  fireEvent.change(screen.getByLabelText("Repeat password"), { target: { value: PASSPHRASE } });
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  await screen.findByRole("heading", { name: "Check your email" });
  fireEvent.change(screen.getByLabelText("Code"), { target: { value: "12345678" } });
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  await screen.findByRole("heading", { name: "Your account's recovery words" });
}

const WORDS_HANDLERS: Handlers = {
  account_register: () => ({ step: "code", server: "https://api.rckeep.com", email: "ana@example.com", purpose: "register", canResend: true }),
  account_submit_code: () => ({ step: "words", words: ACCOUNT_WORDS }),
  account_cancel: () => null,
};

test("the words step can be given up: the flow is cancelled, no account exists, and Sign in returns with empty fields", async () => {
  const calls = launch("connect", accountState(), WORDS_HANDLERS);
  render(<App />);
  await toWordsStep();

  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));

  expect(await screen.findByRole("heading", { name: "Create your account" })).toBeTruthy();
  expect(calls.filter((call) => call.command === "account_cancel")).toHaveLength(1);
  expect(calls.some((call) => call.command === "account_confirm_words")).toBe(false);
  expect((screen.getByLabelText("Password") as HTMLInputElement).value).toBe("");
});
