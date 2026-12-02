import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { afterEach, expect, test, vi } from "vitest";
import App from "@/App";
import CreateScreen from "@/components/CreateScreen";
import { RESEND_AFTER_MS } from "@/components/account/CodeStep";
import { ACCOUNT_EVENT, type AccountNotice, type AccountState } from "@/lib/accountApi";
import type { Stage } from "@/lib/api";
import { LEAVE_PROPS, accountState, signedIn } from "@/test/account";
import { mockBackend, type Handlers } from "@/test/backend";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

/** Starts the app where `stage()` says, on a Mac whose account is read from `account()`. */
function launch(stage: () => Stage, account: () => AccountState, handlers: Handlers = {}) {
  return mockBackend({
    stage,
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: account,
    account_cancel: () => null,
    ...handlers,
  });
}

afterEach(() => {
  vi.useRealTimers();
});

test("a Cancel pressed while the Mac was being signed in does not leave the owner on Sign in once the account is signed in", async () => {
  let account = accountState();
  launch(
    () => "connect",
    () => account,
    {
      account_sign_in: () => ({ step: "code", server: "https://api.rckeep.com", email: "ana@example.com", purpose: "login", canResend: true }),
    },
  );
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  fireEvent.change(screen.getByLabelText("Email"), { target: { value: "ana@example.com" } });
  fireEvent.change(screen.getByLabelText("Password"), { target: { value: "a long password here" } });
  fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
  await screen.findByRole("heading", { name: "Check your email" });

  // The backend finished the sign-in while the owner was pressing Back.
  account = signedIn();
  await act(async () => {
    await emit(ACCOUNT_EVENT, account);
  });
  fireEvent.click(screen.getByRole("button", { name: "Back" }));

  expect(await screen.findByRole("heading", { name: "Add your storage" })).toBeTruthy();
  expect(screen.queryByRole("heading", { name: "Sign in to Rckeep" })).toBeNull();
});

test("on Add storage, the account changing re-reads where the app stands", async () => {
  let stage: Stage = "connect";
  launch(
    () => stage,
    () => signedIn(),
  );
  render(<App />);
  await screen.findByRole("heading", { name: "Add your storage" });

  // Another Mac added the storage: the app now stands at ready.
  stage = "ready";
  await act(async () => {
    await emit(ACCOUNT_EVENT, signedIn());
  });

  expect(await screen.findByText("No archives")).toBeTruthy();
});

test("a code that cannot be asked for again has no Send again, and says how to start over", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  launch(
    () => "connect",
    () => accountState(),
    {
      account_sign_in: () => ({ step: "code", server: "https://api.rckeep.com", email: "ana@example.com", purpose: "login", canResend: false }),
    },
  );
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  fireEvent.change(screen.getByLabelText("Email"), { target: { value: "ana@example.com" } });
  fireEvent.change(screen.getByLabelText("Password"), { target: { value: "a long password here" } });
  fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
  await screen.findByRole("heading", { name: "Check your email" });

  await act(async () => {
    await vi.advanceTimersByTimeAsync(RESEND_AFTER_MS + 500);
  });

  expect(screen.queryByRole("button", { name: /Send again/ })).toBeNull();
  expect(screen.getByText("A new code cannot be sent for this step. Go back and start over.")).toBeTruthy();
});

test("a code that could be asked for again and then cannot loses its Send again", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  launch(
    () => "connect",
    () => accountState(),
    {
      account_sign_in: () => ({ step: "code", server: "https://api.rckeep.com", email: "ana@example.com", purpose: "login", canResend: true }),
      account_resend_code: () => ({ step: "code", server: "https://api.rckeep.com", email: "ana@example.com", purpose: "login", canResend: false }),
    },
  );
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  fireEvent.change(screen.getByLabelText("Email"), { target: { value: "ana@example.com" } });
  fireEvent.change(screen.getByLabelText("Password"), { target: { value: "a long password here" } });
  fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
  await screen.findByRole("heading", { name: "Check your email" });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(RESEND_AFTER_MS + 500);
  });

  fireEvent.click(screen.getByRole("button", { name: "Send again" }));

  expect(await screen.findByText("A new code cannot be sent for this step. Go back and start over.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: /Send again/ })).toBeNull();
});

/** Opens the join screen of a Mac signed in to an account. */
function launchJoin(handlers: Handlers, account: AccountState = signedIn()) {
  launch(
    () => "join",
    () => account,
    handlers,
  );
  render(<App />);
}

/** Types a recovery text into the join screen and presses Open. */
async function submitJoin() {
  fireEvent.change(await screen.findByLabelText("Recovery words"), {
    target: { value: Array.from({ length: 24 }, () => "abandon").join(" ") },
  });
  fireEvent.click(screen.getByRole("button", { name: "Open archive" }));
}

test("the join screen tells an account failure in its own sentence, with the wait in minutes", async () => {
  launchJoin({
    join_archive: () => {
      throw { code: "too_many_attempts", retryAfter: 120 };
    },
  });

  await submitJoin();

  expect(await screen.findByText("Too many attempts. Try again in 2 minutes.")).toBeTruthy();
});

test("a storage failure on the join screen is still told as before", async () => {
  launchJoin({
    join_archive: () => {
      throw "unreachable";
    },
  });

  await submitJoin();

  expect(
    await screen.findByText("The storage cannot be reached. Check your internet connection and try again."),
  ).toBeTruthy();
});

test("an ended session on the join screen says so and offers Sign in again and Log out", async () => {
  launchJoin({
    join_archive: () => {
      throw { code: "session_ended" };
    },
    account_log_out: () => ({ sessionEnded: true, stage: "connect" }),
  });

  await submitJoin();

  expect(await screen.findByText("Your session ended. Sign in again.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Sign in again" }));
  expect(await screen.findByRole("heading", { name: "Sign in again" })).toBeTruthy();
});

test("Log out is reachable from the join screen when the session ended", async () => {
  const calls = mockBackend({
    stage: () => "join",
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    account_state: () => signedIn({ signInAgain: true }),
    account_log_out: () => ({ sessionEnded: true, stage: "connect" }),
    join_archive: () => {
      throw { code: "session_ended" };
    },
  });
  render(<App />);
  await submitJoin();
  await screen.findByText("Your session ended. Sign in again.");

  fireEvent.click(screen.getByRole("button", { name: "Log out" }));
  fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Log out" }));

  await waitFor(() => expect(calls.some((call) => call.command === "account_log_out")).toBe(true));
});

test("a join that meets a conflict re-reads where the app stands, since the served item was taken in", async () => {
  let stage: Stage = "join";
  launch(
    () => stage,
    () => signedIn(),
    {
      join_archive: () => {
        stage = "ready";
        throw { code: "conflict" };
      },
    },
  );
  render(<App />);

  fireEvent.change(await screen.findByLabelText("Recovery words"), {
    target: { value: Array.from({ length: 24 }, () => "abandon").join(" ") },
  });
  fireEvent.click(screen.getByRole("button", { name: "Open archive" }));

  expect(await screen.findByText("No archives")).toBeTruthy();
});

test("with the session ended, Open archive is a normal button and Sign in again the only default", async () => {
  launchJoin({
    join_archive: () => {
      throw { code: "session_ended" };
    },
  });
  await submitJoin();
  await screen.findByText("Your session ended. Sign in again.");

  expect(screen.getByRole("button", { name: "Open archive" }).getAttribute("data-variant")).toBe("outline");
  expect(screen.getByRole("button", { name: "Sign in again" }).getAttribute("data-variant")).toBe("default");
  expect(screen.getByRole("button", { name: "Log out" }).getAttribute("data-variant")).toBe("destructive");
  // All three sit in one wrapping row, so they are never spread over rows with a gap of their own.
  const row = screen.getByRole("button", { name: "Sign in again" }).closest("div[class*=flex-wrap]");
  expect(row?.contains(screen.getByRole("button", { name: "Open archive" }))).toBe(true);
});

test("the create screen tells an account failure in its own sentence too", async () => {
  mockBackend({
    create_archive: () => {
      throw { code: "unreachable" };
    },
  });

  render(<CreateScreen {...LEAVE_PROPS} onDone={() => {}} />);

  expect(await screen.findByText("The account service cannot be reached. Nothing was changed.")).toBeTruthy();
});

test("with the session ended, saving this Mac's copy again is inert like the rest", async () => {
  const notice: AccountNotice = { id: "n1", kind: "old_data", bucket: "b", canSaveAgain: true };
  const calls = launch(
    () => "ready",
    () => signedIn({ signInAgain: true, notices: [notice] }),
  );
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  const dialog = await screen.findByRole("dialog");
  await within(dialog).findByRole("button", { name: "Log out" });

  const button = within(dialog).getByRole("button", { name: "Save this Mac's copy again" });
  expect(button.getAttribute("aria-disabled")).toBe("true");
  fireEvent.click(button);

  expect(calls.some((call) => call.command === "account_save_again")).toBe(false);
});

test("opening Sign in asks the service once what it offers, and uses its answer: nothing is published by itself", async () => {
  let account: AccountState = { ...accountState(), googleAvailable: null };
  let asked = 0;
  launch(
    () => "connect",
    () => account,
    {
      account_sync: () => {
        asked += 1;
        // The service says so in the answer; the window is told nothing else.
        return { ...account, googleAvailable: true };
      },
    },
  );

  render(<App />);

  expect(await screen.findByRole("button", { name: "Continue with Google" })).toBeTruthy();
  expect(asked).toBe(1);
});

/** Lets what an account event could start settle, for a test that expects nothing to move. */
async function settle() {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 50));
  });
}

test("on the join screen, the account bringing the words takes the window to the library", async () => {
  let stage: Stage = "join";
  launch(
    () => stage,
    () => signedIn(),
  );
  render(<App />);
  await screen.findByLabelText("Recovery words");

  // The account's copy was merged: the words are saved and the bucket opens without being asked.
  stage = "ready";
  await act(async () => {
    await emit(ACCOUNT_EVENT, signedIn());
  });

  expect(await screen.findByText("No archives")).toBeTruthy();
});

test("on the create screen's failure, the account bringing the archive takes the window to the library", async () => {
  let stage: Stage = "create";
  launch(
    () => stage,
    () => signedIn(),
    {
      create_archive: () => {
        throw "unreachable";
      },
    },
  );
  render(<App />);
  await screen.findByRole("button", { name: "Try again" });

  // Another Mac of the account created the archive meanwhile: Try again could only be refused.
  stage = "ready";
  await act(async () => {
    await emit(ACCOUNT_EVENT, signedIn());
  });

  expect(await screen.findByText("No archives")).toBeTruthy();
});

test("while the archive is being made, an account event does not take the owner out of the create screen", async () => {
  let stage: Stage = "create";
  launch(
    () => stage,
    () => signedIn(),
    { create_archive: () => new Promise(() => {}) },
  );
  render(<App />);
  await screen.findByText("Preparing your archive…");

  stage = "ready";
  await act(async () => {
    await emit(ACCOUNT_EVENT, signedIn());
  });
  await settle();

  expect(screen.getByText("Preparing your archive…")).toBeTruthy();
  expect(screen.queryByText("No archives")).toBeNull();
});

test("while a join request is in flight, an account event does not move the window", async () => {
  let stage: Stage = "join";
  launch(
    () => stage,
    () => signedIn(),
    { join_archive: () => new Promise(() => {}) },
  );
  render(<App />);
  await submitJoin();
  await waitFor(() => expect(screen.getByRole("button", { name: "Open archive" }).hasAttribute("disabled")).toBe(true));

  stage = "ready";
  await act(async () => {
    await emit(ACCOUNT_EVENT, signedIn());
  });
  await settle();

  expect(screen.getByLabelText("Recovery words")).toBeTruthy();
  expect(screen.queryByText("No archives")).toBeNull();
});

test("with Sign in again laid over the join screen, an account event does not close it", async () => {
  let stage: Stage = "join";
  launch(
    () => stage,
    () => signedIn({ signInAgain: true }),
  );
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Sign in again" }));
  await screen.findByRole("heading", { name: "Sign in again" });

  stage = "ready";
  await act(async () => {
    await emit(ACCOUNT_EVENT, signedIn({ signInAgain: true }));
  });
  await settle();

  expect(screen.getByRole("heading", { name: "Sign in again" })).toBeTruthy();
  expect(screen.queryByText("No archives")).toBeNull();
});

test("on the join screen, a Log out whose sync takes the words in still shows its question and keeps the window", async () => {
  let stage: Stage = "join";
  launch(
    () => stage,
    () => signedIn(),
    {
      account_sync: () => {
        stage = "ready";
        void emit(ACCOUNT_EVENT, signedIn());
        return signedIn();
      },
    },
  );
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Log out" }));

  expect(await screen.findByRole("alertdialog")).toBeTruthy();
  await settle();

  expect(screen.getByRole("alertdialog")).toBeTruthy();
  expect(screen.getByLabelText("Recovery words")).toBeTruthy();
  expect(screen.queryByText("No archives")).toBeNull();
});

test("on the create screen's failure, a Log out whose sync takes the archive in still shows its question and keeps the window", async () => {
  let stage: Stage = "create";
  launch(
    () => stage,
    () => signedIn(),
    {
      create_archive: () => {
        throw "unreachable";
      },
      account_sync: () => {
        stage = "ready";
        void emit(ACCOUNT_EVENT, signedIn());
        return signedIn();
      },
    },
  );
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Log out" }));

  expect(await screen.findByRole("alertdialog")).toBeTruthy();
  await settle();

  expect(screen.getByRole("alertdialog")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Try again", hidden: true })).toBeTruthy();
  expect(screen.queryByText("No archives")).toBeNull();
});
