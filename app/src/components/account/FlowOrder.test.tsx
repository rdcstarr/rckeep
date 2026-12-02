import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { afterEach, expect, test, vi } from "vitest";
import App from "@/App";
import { RESEND_AFTER_MS } from "@/components/account/CodeStep";
import SignInScreen from "@/components/account/SignInScreen";
import { ACCOUNT_EVENT, GOOGLE_EVENT, type AccountState, type AccountStep } from "@/lib/accountApi";
import type { Stage } from "@/lib/api";
import { accountState, signedIn, SIX_WORDS } from "@/test/account";
import { mockBackend, type Handlers } from "@/test/backend";
import { fakeUpdater } from "@/test/updater";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

/** Starts the app at `stage` on a Mac whose account is read from `account()`. */
function launch(stage: Stage, account: () => AccountState, handlers: Handlers = {}) {
  return mockBackend({
    stage: () => stage,
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: account,
    account_cancel: () => null,
    ...handlers,
  });
}

/** Starts Google sign-in and waits for the six words. */
async function toApproval() {
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  fireEvent.click(screen.getByRole("button", { name: "Continue with Google" }));
  await screen.findByRole("heading", { name: "Approve this Mac" });
}

const APPROVAL: AccountStep = { step: "approval", words: SIX_WORDS, expiresInSeconds: 600 };

afterEach(() => {
  vi.useRealTimers();
  localStorage.clear();
});

test("the account changing to signed in before the Google answer arrives does not take the owner off the flow: the answer ends in the library and the flow is not cancelled", async () => {
  let account = accountState({ googleAvailable: true });
  const calls = launch("connect", () => account, { account_google_start: () => APPROVAL });
  render(<App />);
  await toApproval();

  account = signedIn();
  await act(async () => {
    await emit(ACCOUNT_EVENT, account);
  });
  expect(screen.getByRole("heading", { name: "Approve this Mac" })).toBeTruthy();
  await act(async () => {
    await emit(GOOGLE_EVENT, { step: "done", stage: "ready" } satisfies AccountStep);
  });

  expect(await screen.findByText("No archives")).toBeTruthy();
  expect(calls.some((call) => call.command === "account_cancel")).toBe(false);
});

test("the same order with a storage still to add ends on adding it, with no cancel", async () => {
  let account = accountState({ googleAvailable: true });
  const calls = launch("connect", () => account, { account_google_start: () => APPROVAL });
  render(<App />);
  await toApproval();
  account = signedIn();
  await act(async () => {
    await emit(ACCOUNT_EVENT, account);
  });

  await act(async () => {
    await emit(GOOGLE_EVENT, { step: "done", stage: "connect" } satisfies AccountStep);
  });

  expect(await screen.findByRole("heading", { name: "Add your storage" })).toBeTruthy();
  expect(calls.some((call) => call.command === "account_cancel")).toBe(false);
});

test("Google events that arrive outside a Google wait are ignored", async () => {
  const calls = launch("connect", () => accountState({ googleAvailable: true }));
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  await act(async () => {
    await emit(GOOGLE_EVENT, { step: "done", stage: "ready" } satisfies AccountStep);
  });
  await act(async () => {
    await emit(GOOGLE_EVENT, { code: "approval_ended" });
  });

  expect(screen.getByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
  expect(screen.queryByText("No archives")).toBeNull();
  expect(screen.queryByText(/This request ended/)).toBeNull();
  expect(calls.some((call) => call.command === "account_cancel")).toBe(false);
});

test("a Google event arriving on the code step does not replace it", async () => {
  launch("connect", () => accountState({ googleAvailable: true }), {
    account_sign_in: () => ({ step: "code", server: "https://api.rckeep.com", email: "ana@example.com", purpose: "login", canResend: true }),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  fireEvent.change(screen.getByLabelText("Email"), { target: { value: "ana@example.com" } });
  fireEvent.change(screen.getByLabelText("Password"), { target: { value: "a long password here" } });
  fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
  await screen.findByRole("heading", { name: "Check your email" });

  await act(async () => {
    await emit(GOOGLE_EVENT, APPROVAL);
  });

  expect(screen.getByRole("heading", { name: "Check your email" })).toBeTruthy();
});

test("leaving Sign in while a request is in flight cancels the flow it started", async () => {
  const calls = launch("connect", () => accountState(), { account_sign_in: () => new Promise(() => {}) });
  const { unmount } = render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  fireEvent.change(screen.getByLabelText("Email"), { target: { value: "ana@example.com" } });
  fireEvent.change(screen.getByLabelText("Password"), { target: { value: "a long password here" } });
  fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
  await waitFor(() => expect(calls.some((call) => call.command === "account_sign_in")).toBe(true));

  unmount();

  expect(calls.filter((call) => call.command === "account_cancel")).toHaveLength(1);
});

test("while a request is in flight the controls that would leave the form are off", async () => {
  launch("connect", () => accountState({ googleAvailable: true }), { account_sign_in: () => new Promise(() => {}) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  fireEvent.change(screen.getByLabelText("Email"), { target: { value: "ana@example.com" } });
  fireEvent.change(screen.getByLabelText("Password"), { target: { value: "a long password here" } });
  fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
  await screen.findByText("Sending…");

  for (const name of [
    "Forgot password?",
    "Create account",
    "Continue with Google",
    "Own server",
  ]) {
    expect((screen.getByRole("button", { name }) as HTMLButtonElement).disabled, name).toBe(true);
  }
});

test("a sign-in answer that comes after the screen was left is not applied", async () => {
  let answer: (step: AccountStep) => void = () => {};
  const onStage = vi.fn();
  launch("connect", () => accountState(), { account_sign_in: () => new Promise((resolve) => (answer = resolve)) });
  const { unmount } = render(
    <SignInScreen
      account={accountState()}
      onAccount={() => {}}
      hasStorage={false}
      onStage={onStage}
      onUpgradeRequired={() => {}}
    />,
  );
  fireEvent.change(screen.getByLabelText("Email"), { target: { value: "ana@example.com" } });
  fireEvent.change(screen.getByLabelText("Password"), { target: { value: "a long password here" } });
  fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
  await screen.findByText("Sending…");

  unmount();
  await act(async () => answer({ step: "done", stage: "ready" }));

  expect(onStage).not.toHaveBeenCalled();
});

/** A ready Mac that was just logged out while the service could not be told. */
async function loggedOutOffline() {
  let account = signedIn({ offline: true });
  let loggedOut = false;
  launch("ready", () => account, {
    stage: () => (loggedOut ? "connect" : "ready"),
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
  return screen.findByText(/Logged out on this Mac, but the service could not be told/);
}

test("the note that the service could not be told is read whole, above the Sign in form", async () => {
  const note = await loggedOutOffline();

  expect(note.className).not.toContain("truncate");
  expect(screen.getByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
});

/** Gets to the code step of a sign-in whose Send again is ready. */
async function toCodeStepReady(handlers: Handlers) {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  launch("connect", () => accountState(), {
    account_sign_in: () => ({ step: "code", server: "https://api.rckeep.com", email: "ana@example.com", purpose: "login", canResend: true }),
    ...handlers,
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  fireEvent.change(screen.getByLabelText("Email"), { target: { value: "ana@example.com" } });
  fireEvent.change(screen.getByLabelText("Password"), { target: { value: "a long password here" } });
  fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
  await screen.findByRole("heading", { name: "Check your email" });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(RESEND_AFTER_MS + 500);
  });
}

test("Send again meeting a step that is over takes the owner back to Sign in, as sending the code does", async () => {
  await toCodeStepReady({
    account_resend_code: () => {
      throw { code: "code_expired" };
    },
  });

  fireEvent.click(screen.getByRole("button", { name: "Send again" }));

  expect(await screen.findByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
  expect(screen.getByText("This step is over. Start again.")).toBeTruthy();
});

test("Send again refused for the version looks for the update, as sending the code does", async () => {
  fakeUpdater(null);
  await toCodeStepReady({
    account_resend_code: () => {
      throw { code: "upgrade_required" };
    },
  });
  const fake = fakeUpdater("0.3.0");

  fireEvent.click(screen.getByRole("button", { name: "Send again" }));

  expect(await screen.findByRole("button", { name: "Update to 0.3.0" })).toBeTruthy();
  expect(fake.checks).toBeGreaterThan(0);
});
