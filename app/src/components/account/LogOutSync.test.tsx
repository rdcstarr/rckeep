import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import App from "@/App";
import ConnectScreen from "@/components/ConnectScreen";
import { emit } from "@tauri-apps/api/event";
import { ACCOUNT_EVENT, type AccountState } from "@/lib/accountApi";
import { LEAVE_PROPS, signedIn } from "@/test/account";
import { mockBackend, type Handlers } from "@/test/backend";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

const OFFLINE = /The account service cannot be reached, so the session cannot be ended now\./;

/** Opens Settings on a ready Mac signed in with `account`, and returns the dialog. */
async function settings(account: AccountState, handlers: Handlers) {
  const calls = mockBackend({
    stage: () => "ready",
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => account,
    ...handlers,
  });
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  const dialog = await screen.findByRole("dialog");
  await within(dialog).findByRole("button", { name: "Log out" });
  return { calls, dialog };
}

test("pressing Log out asks the service first, and the alert says what the answer says", async () => {
  const { calls, dialog } = await settings(signedIn(), {
    account_sync: () => signedIn({ offline: true }),
  });

  fireEvent.click(within(dialog).getByRole("button", { name: "Log out" }));

  const alert = await screen.findByRole("alertdialog");
  expect(within(alert).getByText(OFFLINE)).toBeTruthy();
  expect(calls.filter((call) => call.command === "account_sync").length).toBeGreaterThan(0);
});

test("while the service is being asked the button is busy and the alert is not open yet", async () => {
  let answer: (state: AccountState) => void = () => {};
  const { dialog } = await settings(signedIn(), { account_sync: () => new Promise((resolve) => (answer = resolve)) });
  const button = within(dialog).getByRole("button", { name: "Log out" }) as HTMLButtonElement;

  fireEvent.click(button);

  await waitFor(() => expect(button.disabled).toBe(true));
  expect(button.getAttribute("aria-busy")).toBe("true");
  expect(screen.queryByRole("alertdialog")).toBeNull();
  await act(async () => answer(signedIn()));
  expect(await screen.findByRole("alertdialog")).toBeTruthy();
  expect(button.disabled).toBe(false);
});

test("when the service cannot be asked, the alert opens with what is known", async () => {
  const { dialog } = await settings(signedIn({ offline: true }), {
    account_sync: () => {
      throw { code: "unreachable" };
    },
  });

  fireEvent.click(within(dialog).getByRole("button", { name: "Log out" }));

  const alert = await screen.findByRole("alertdialog");
  expect(within(alert).getByText(OFFLINE)).toBeTruthy();
});

test("on Add storage and on Join the same press asks first", async () => {
  mockBackend({ account_sync: () => signedIn({ offline: true }) });
  render(<ConnectScreen {...LEAVE_PROPS} account={signedIn()} onConnected={() => {}} />);

  fireEvent.click(screen.getByRole("button", { name: "Log out" }));

  expect(within(await screen.findByRole("alertdialog")).getByText(OFFLINE)).toBeTruthy();
});

test("while the service is being asked the button says Checking…", async () => {
  const { dialog } = await settings(signedIn(), { account_sync: () => new Promise(() => {}) });

  fireEvent.click(within(dialog).getByRole("button", { name: "Log out" }));

  expect(await within(dialog).findByRole("button", { name: "Checking…" })).toBeTruthy();
});

test("closing Settings while the service is asked drops the question: no alert opens later over the library", async () => {
  let answer: (state: AccountState) => void = () => {};
  const { dialog } = await settings(signedIn(), { account_sync: () => new Promise((resolve) => (answer = resolve)) });
  fireEvent.click(within(dialog).getByRole("button", { name: "Log out" }));
  await within(dialog).findByRole("button", { name: "Checking…" });

  fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await act(async () => answer(signedIn()));

  expect(screen.queryByRole("alertdialog")).toBeNull();
});

test("leaving the screen drops the question too", async () => {
  let answer: (state: AccountState) => void = () => {};
  mockBackend({ account_sync: () => new Promise((resolve) => (answer = resolve)) });
  const { unmount } = render(<ConnectScreen {...LEAVE_PROPS} account={signedIn()} onConnected={() => {}} />);
  fireEvent.click(screen.getByRole("button", { name: "Log out" }));
  await screen.findByRole("button", { name: "Checking…" });

  unmount();
  await act(async () => answer(signedIn()));

  expect(screen.queryByRole("alertdialog")).toBeNull();
});

test("the wait for the service is capped at five seconds: then the alert opens with what is known", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const { dialog } = await settings(signedIn({ offline: true }), {
    account_sync: () => new Promise(() => {}),
  });
  fireEvent.click(within(dialog).getByRole("button", { name: "Log out" }));
  await within(dialog).findByRole("button", { name: "Checking…" });
  expect(screen.queryByRole("alertdialog")).toBeNull();

  await act(async () => {
    await vi.advanceTimersByTimeAsync(5_100);
  });

  expect(within(await screen.findByRole("alertdialog")).getByText(OFFLINE)).toBeTruthy();
  vi.useRealTimers();
});

test("when the account turns signed out while the question is open, it closes and the stage is read again", async () => {
  let account = signedIn();
  let stage: "ready" | "connect" = "ready";
  mockBackend({
    stage: () => stage,
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => account,
    account_sync: () => account,
    account_log_out: () => {
      throw { code: "session_ended" };
    },
  });
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  const dialog = await screen.findByRole("dialog");
  await within(dialog).findByRole("button", { name: "Log out" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Log out" }));
  await screen.findByRole("alertdialog");

  // The Mac is logged out: the account says so, and the stage is no longer ready.
  account = { ...signedIn(), signedIn: false, email: null };
  stage = "connect";
  await act(async () => {
    await emit(ACCOUNT_EVENT, account);
  });

  expect(await screen.findByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
  expect(screen.queryByRole("alertdialog")).toBeNull();
});

/** Starts a ready Mac that is offline and signed in, presses Log out in Settings and confirms it, and returns the two events whose order the tests vary. */
async function loggingOutOffline() {
  let account = signedIn({ offline: true });
  let reply: (outcome: { sessionEnded: boolean; stage: string }) => void = () => {};
  // The backend reads the stage as connect from the moment the log out is done, whatever the account event says.
  let loggedOut = false;
  mockBackend({
    stage: () => (loggedOut ? "connect" : "ready"),
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => account,
    account_sync: () => account,
    account_log_out: () =>
      new Promise((resolve) => {
        reply = (outcome) => {
          loggedOut = true;
          resolve(outcome);
        };
      }),
  });
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  const dialog = await screen.findByRole("dialog");
  await within(dialog).findByRole("button", { name: "Log out" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Log out" }));
  const alert = await screen.findByRole("alertdialog");
  fireEvent.click(within(alert).getByRole("button", { name: "Log out" }));
  const gone = async () => {
    account = { ...signedIn(), signedIn: false, email: null };
    await act(async () => {
      await emit(ACCOUNT_EVENT, account);
    });
  };
  const answer = async () => {
    await act(async () => reply({ sessionEnded: false, stage: "connect" }));
  };
  return { gone, answer };
}

const NOTE = /Logged out on this Mac, but the service could not be told/;

test("the account turning signed out while the log out is in flight does not decide: the reply's note is shown on Sign in", async () => {
  const { gone, answer } = await loggingOutOffline();

  await gone();
  await answer();

  expect(await screen.findByText(NOTE)).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});

test("the reply first and the account turning signed out after it: the note is shown on Sign in", async () => {
  const { gone, answer } = await loggingOutOffline();

  await answer();
  await gone();

  expect(await screen.findByText(NOTE)).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});
