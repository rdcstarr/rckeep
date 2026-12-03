import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import App from "@/App";
import Settings from "@/components/settings/Settings";
import type { AccountNotice, AccountState } from "@/lib/accountApi";
import type { Stage } from "@/lib/api";
import { ACCOUNT_PROPS, ACCOUNT_WORDS, accountState, signedIn } from "@/test/account";
import { innerDialog, onlySettings, openPage } from "@/test/settings";
import { emitTransfer, mockBackend, type Handlers } from "@/test/backend";
import { NO_UPDATER } from "@/test/updater";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

const BUCKET = "my-bucket";

/** Starts the app on a connected Mac whose account is `account`, with the account commands answered by `handlers`. */
function launch(account: AccountState, handlers: Handlers = {}, stage: Stage = "ready") {
  const calls = mockBackend({
    stage: () => stage,
    saved_connection: () => ({ address: "https://s3.example.com", bucket: BUCKET, accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => account,
    ...handlers,
  });
  render(<App />);
  return calls;
}

/** Opens Settings, which starts on Account, and returns the dialog once the page is there. */
async function openSettings() {
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  const dialog = await screen.findByRole("dialog");
  await within(dialog).findByRole("button", { name: "Log out" });
  return dialog;
}

/** Types into the field with this label inside `scope`. */
function type(scope: HTMLElement | typeof document.body, label: string, value: string) {
  fireEvent.change(within(scope).getByLabelText(label), { target: { value } });
}

/** A notice about the test bucket, of the given kind. */
const notice = (kind: AccountNotice["kind"], extra: Partial<AccountNotice> = {}): AccountNotice => ({
  id: `n-${kind}`,
  kind,
  bucket: BUCKET,
  canSaveAgain: false,
  ...extra,
});

afterEach(() => {
  localStorage.clear();
});

test("a signed-in Mac shows its email, the password, Google, the other Macs, and Log out", async () => {
  launch(signedIn({ googleAvailable: true }));
  const dialog = await openSettings();

  expect(within(dialog).getByText("ana@example.com")).toBeTruthy();
  expect(within(dialog).getByText("Signed in")).toBeTruthy();
  expect(within(dialog).getByRole("button", { name: "Change password" })).toBeTruthy();
  expect(within(dialog).getByText("Not connected")).toBeTruthy();
  expect(within(dialog).getByRole("button", { name: "Connect Google" })).toBeTruthy();
  expect(within(dialog).getByRole("button", { name: "Log out other Macs" })).toBeTruthy();
  expect(within(dialog).getByRole("button", { name: "Log out" })).toBeTruthy();
});

test("the server is named when the account is not on the hosted one, and a long email keeps its full text as its caption", async () => {
  const email = "anastasia.vasilescu-popescu.with.a.very.long.address@subdomain.example-company-name.com";
  launch(
    signedIn({ email, hostedServer: false, server: "keep.example.org/rckeep/account-service/v1/with/a/long/path" }),
  );
  const dialog = await openSettings();

  expect(
    within(dialog).getByText("Signed in to keep.example.org/rckeep/account-service/v1/with/a/long/path"),
  ).toBeTruthy();
  const title = within(dialog).getByText(email);
  expect(title.getAttribute("title")).toBe(email);
  expect(title.className).toContain("truncate");
});

test("every combination of the account's state shows exactly the rows it should", async () => {
  const flags = ["hasPassword", "googleConnected", "githubConnected", "signInAgain", "offline", "upgradeRequired"] as const;
  const googleAvailable: AccountState["googleAvailable"][] = [true, false, null];
  const githubAvailable: AccountState["githubAvailable"][] = [true, false];
  mockBackend({ saved_connection: () => ({ address: "https://s3.example.com", bucket: BUCKET, accessKeyId: "GK1" }) });

  for (let bits = 0; bits < 1 << flags.length; bits++) {
    for (const [google, github] of googleAvailable.flatMap((g) => githubAvailable.map((h) => [g, h] as const))) {
      const state = signedIn({ googleAvailable: google, githubAvailable: github });
      flags.forEach((flag, index) => ((state[flag] as boolean) = Boolean(bits & (1 << index))));
      const { unmount } = render(
        <Settings
          {...ACCOUNT_PROPS}
          account={state}
          updater={NO_UPDATER}
          transfersBusy={false}
          open
          onClose={() => {}}
          onConnected={() => {}}
        />,
      );
      const dialog = await screen.findByRole("dialog");
      /** Whether the dialog has a button with this name. */
      const has = (name: string) => within(dialog).queryByRole("button", { name }) !== null;
      const label = JSON.stringify({ ...state, notices: undefined });

      expect(has("Log out"), label).toBe(true);
      expect(has("Change password"), label).toBe(state.hasPassword);
      expect(has("Set a password"), label).toBe(!state.hasPassword);
      expect(has("Log out other Macs"), label).toBe(true);
      expect(has("Sign in again"), label).toBe(state.signInAgain);
      expect(has("Check again"), label).toBe(state.offline);
      expect(has("Connect Google"), label).toBe(Boolean(google) && !state.googleConnected);
      expect(has("Disconnect Google"), label).toBe(state.googleConnected);
      expect(has("Connect GitHub"), label).toBe(Boolean(github) && !state.githubConnected);
      expect(has("Disconnect GitHub"), label).toBe(state.githubConnected);
      expect(within(dialog).queryByText(/too old for the account service/) !== null, label).toBe(state.upgradeRequired);
      unmount();
    }
  }
}, 60_000);

test("without a password the account says so, offers Set a password, and Disconnect Google waits for one", async () => {
  const calls = launch(signedIn({ hasPassword: false, googleAvailable: true, googleConnected: true }));
  const dialog = await openSettings();

  expect(within(dialog).getByText("No password yet: this account opens with Google or GitHub.")).toBeTruthy();
  expect(within(dialog).getByText("Connected. Set a password first to disconnect it.")).toBeTruthy();
  expect(within(dialog).getByRole("button", { name: "Set a password" })).toBeTruthy();
  const disconnect = within(dialog).getByRole("button", { name: "Disconnect Google" });
  expect(disconnect.getAttribute("aria-disabled")).toBe("true");
  fireEvent.click(disconnect);

  await onlySettings();
  expect(calls.some((call) => call.command === "account_oauth_disconnect")).toBe(false);
});

test("Set a password opens Sign in over the library with the account's address, the 24 words, the code, then the password", async () => {
  const calls = launch(signedIn({ hasPassword: false }), {
    account_recover: () => ({ step: "code", server: "https://api.rckeep.com", email: "ana@example.com", purpose: "recover", canResend: true }),
    account_submit_code: () => ({ step: "newPassword" }),
    account_finish_recovery: () => ({ step: "done", stage: "ready" }),
    account_check_password: () => null,
  });
  const dialog = await openSettings();

  fireEvent.click(within(dialog).getByRole("button", { name: "Set a password" }));

  expect(await screen.findByRole("heading", { name: "Set a password" })).toBeTruthy();
  const email = screen.getByLabelText("Email") as HTMLInputElement;
  expect(email.value).toBe("ana@example.com");
  expect(email.readOnly).toBe(true);
  const words = ACCOUNT_WORDS.join(" ");
  fireEvent.change(screen.getByLabelText("The 24 recovery words"), { target: { value: words } });
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  await screen.findByRole("heading", { name: "Check your email" });
  fireEvent.change(screen.getByLabelText("Code"), { target: { value: "12345678" } });
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(await screen.findByRole("heading", { name: "Set a password" })).toBeTruthy();
  // A first password replaces nothing, so Google stays as it was and nothing is said about it.
  expect(screen.queryByText(/If Google was connected/)).toBeNull();
  fireEvent.change(screen.getByLabelText("Password"), { target: { value: "maple river candy forest anchor ocean" } });
  fireEvent.change(screen.getByLabelText("Repeat password"), {
    target: { value: "maple river candy forest anchor ocean" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Set the password" }));

  expect(await screen.findByText("No archives")).toBeTruthy();
  expect(calls.find((call) => call.command === "account_recover")?.args).toEqual({ email: "ana@example.com", words });
  expect(screen.queryByRole("heading", { name: "Set a password" })).toBeNull();
});

test("Change password: the current password and a new one, then a note that the other Macs sign in again", async () => {
  const calls = launch(signedIn(), { account_check_password: () => null, account_change_password: () => signedIn() });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Change password" }));
  const change = await innerDialog();
  expect(within(change).queryByText(/will be disconnected/)).toBeNull();

  type(change, "Current password", "old password here");
  type(change, "New password", "maple river candy forest anchor ocean");
  type(change, "Repeat new password", "maple river candy forest anchor ocean");
  fireEvent.click(within(change).getByRole("button", { name: "Change password" }));

  expect(await screen.findByText("Password changed. Your other Macs are asked to sign in again.")).toBeTruthy();
  expect(calls.find((call) => call.command === "account_change_password")?.args).toEqual({
    current: "old password here",
    next: "maple river candy forest anchor ocean",
  });
  await onlySettings();
});

test.each([{ googleConnected: true }, { githubConnected: true }])(
  "Change password says before the change that the connected accounts will be disconnected, when one is connected: %o",
  async (connected) => {
    launch(signedIn(connected));
    const dialog = await openSettings();
    fireEvent.click(within(dialog).getByRole("button", { name: "Change password" }));
    const change = await innerDialog();

    expect(
      within(change).getByText(
        "Connected Google and GitHub accounts will be disconnected: connect them again in Settings afterwards.",
      ),
    ).toBeTruthy();
  },
);

test("Change password with the wrong current password says so and changes nothing", async () => {
  launch(signedIn(), {
    account_check_password: () => null,
    account_change_password: () => {
      throw { code: "wrong_credentials" };
    },
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Change password" }));
  const change = await innerDialog();
  type(change, "Current password", "wrong");
  type(change, "New password", "maple river candy forest anchor ocean");
  type(change, "Repeat new password", "maple river candy forest anchor ocean");

  fireEvent.click(within(change).getByRole("button", { name: "Change password" }));

  expect(await within(change).findByText("The current password is wrong. Nothing changed.")).toBeTruthy();
});

test.each([
  ["password_too_short", "Too short: use at least 14 characters."],
  [
    "password_too_guessable",
    "Too easy to guess: avoid your name, your email and common words. A generated passphrase is the safest.",
  ],
] as const)(
  "Change password with a weak new password (%s) says why, offers a passphrase and changes nothing",
  async (reason, sentence) => {
    const calls = launch(signedIn(), {
      account_check_password: () => reason,
      account_change_password: () => signedIn(),
    });
    const dialog = await openSettings();
    fireEvent.click(within(dialog).getByRole("button", { name: "Change password" }));
    const change = await innerDialog();
    type(change, "Current password", "old password here");
    type(change, "New password", "weak");
    type(change, "Repeat new password", "weak");

    fireEvent.click(within(change).getByRole("button", { name: "Change password" }));

    expect(await within(change).findByText(sentence)).toBeTruthy();
    expect(within(change).getByRole("button", { name: "Generate a passphrase" })).toBeTruthy();
    expect(calls.some((call) => call.command === "account_change_password")).toBe(false);
  },
);

test.each([
  ["unreachable", "The account service cannot be reached. The password was not changed."],
  [
    "no_answer",
    "The change was sent but no answer came back, so it could not be confirmed. Sign in with the new password.",
  ],
] as const)(
  "Change password when the service is %s: the dialog says what happened to the password",
  async (code, sentence) => {
    launch(signedIn(), {
      account_check_password: () => null,
      account_change_password: () => {
        throw { code };
      },
    });
    const dialog = await openSettings();
    fireEvent.click(within(dialog).getByRole("button", { name: "Change password" }));
    const change = await innerDialog();
    type(change, "Current password", "old password here");
    type(change, "New password", "maple river candy forest anchor ocean");
    type(change, "Repeat new password", "maple river candy forest anchor ocean");

    fireEvent.click(within(change).getByRole("button", { name: "Change password" }));

    expect(await within(change).findByText(sentence)).toBeTruthy();
  },
);

test("cancelling Change password forgets what was typed", async () => {
  launch(signedIn());
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Change password" }));
  let change = await innerDialog();
  type(change, "Current password", "old password here");
  type(change, "New password", "something new and long");

  fireEvent.click(within(change).getByRole("button", { name: "Cancel" }));
  await onlySettings();
  expect(screen.queryByDisplayValue("old password here")).toBeNull();
  fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Change password" }));
  change = await innerDialog();

  expect((within(change).getByLabelText("Current password") as HTMLInputElement).value).toBe("");
  expect((within(change).getByLabelText("New password") as HTMLInputElement).value).toBe("");
});

test("Connect Google asks for the password, waits for the browser, and the account then shows Connected", async () => {
  let account = signedIn({ googleAvailable: true });
  let finish: (state: AccountState) => void = () => {};
  const calls = launch(account, {
    account_state: () => account,
    account_oauth_connect: () => new Promise((resolve) => (finish = resolve)),
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Connect Google" }));
  const ask = await innerDialog();

  type(ask, "Current password", "my password here");
  fireEvent.click(within(ask).getByRole("button", { name: "Connect Google" }));

  expect(await within(ask).findByText("Waiting for the browser…")).toBeTruthy();
  expect(calls.find((call) => call.command === "account_oauth_connect")?.args).toEqual({
    provider: "google",
    password: "my password here",
  });
  account = { ...account, googleConnected: true };
  await act(async () => finish(account));

  expect(await screen.findByText("Google is connected.")).toBeTruthy();
  expect(within(screen.getByRole("dialog")).getByRole("button", { name: "Disconnect Google" })).toBeTruthy();
  expect(screen.queryByDisplayValue("my password here")).toBeNull();
});

test("closing the Connect Google dialog while the browser is open cancels the wait, and its late answer changes nothing", async () => {
  let answer: (state: AccountState) => void = () => {};
  const calls = launch(signedIn({ googleAvailable: true }), {
    account_oauth_connect: () => new Promise((resolve) => (answer = resolve)),
    account_cancel: () => null,
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Connect Google" }));
  const ask = await innerDialog();
  type(ask, "Current password", "my password here");
  fireEvent.click(within(ask).getByRole("button", { name: "Connect Google" }));
  await within(ask).findByText("Waiting for the browser…");

  fireEvent.click(within(ask).getByRole("button", { name: "Cancel" }));

  await waitFor(() => expect(calls.filter((call) => call.command === "account_cancel")).toHaveLength(1));
  await onlySettings();
  await act(async () => answer(signedIn({ googleAvailable: true, googleConnected: true })));
  expect(screen.queryByText("Google is connected.")).toBeNull();
});

test.each([
  ["oauth_in_use", "This Google account is already connected to another account. Nothing changed."],
  ["wrong_credentials", "The password is wrong. Nothing changed."],
  ["oauth_cancelled", "Google sign-in was cancelled. Nothing changed."],
] as const)("Connect Google refused with %s says so and changes nothing", async (code, sentence) => {
  launch(signedIn({ googleAvailable: true }), {
    account_oauth_connect: () => {
      throw { code };
    },
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Connect Google" }));
  const ask = await innerDialog();
  type(ask, "Current password", "my password here");

  fireEvent.click(within(ask).getByRole("button", { name: "Connect Google" }));

  expect(await within(ask).findByText(sentence)).toBeTruthy();
  expect(within(dialog).queryByText("Google is connected.")).toBeNull();
});

test("Disconnect Google asks for the password and then the row says Not connected", async () => {
  let account = signedIn({ googleAvailable: true, googleConnected: true });
  const calls = launch(account, {
    account_state: () => account,
    account_oauth_disconnect: () => (account = { ...account, googleConnected: false }),
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Disconnect Google" }));
  const ask = await innerDialog();

  type(ask, "Current password", "my password here");
  fireEvent.click(within(ask).getByRole("button", { name: "Disconnect Google" }));

  expect(await screen.findByText("Google is disconnected.")).toBeTruthy();
  expect(calls.find((call) => call.command === "account_oauth_disconnect")?.args).toEqual({
    provider: "google",
    password: "my password here",
  });
  expect(within(screen.getByRole("dialog")).getByText("Not connected")).toBeTruthy();
});

test("the GitHub row sits directly below Google's, with its own words, and is not there when the service has no GitHub", async () => {
  launch(signedIn({ googleAvailable: true, githubAvailable: true }));
  const dialog = await openSettings();

  const connect = within(dialog).getByRole("button", { name: "Connect GitHub" });
  expect(within(dialog).getByRole("button", { name: "Connect Google" })).toBeTruthy();
  expect(connect.querySelector("svg[aria-hidden] path")?.getAttribute("fill")).toBe("currentColor");
  const rows = within(dialog)
    .getAllByRole("button")
    .map((button) => button.textContent);
  expect(rows.indexOf("Connect GitHub")).toBe(rows.indexOf("Connect Google") + 1);
  expect(within(dialog).getAllByText("Not connected")).toHaveLength(2);
});

test("a GitHub account stays on the page while it is connected, even when the service no longer has GitHub", async () => {
  launch(signedIn({ githubAvailable: false, githubConnected: true }));
  const dialog = await openSettings();

  expect(within(dialog).getByRole("button", { name: "Disconnect GitHub" })).toBeTruthy();
  expect(within(dialog).queryByRole("button", { name: "Connect Google" })).toBeNull();
});

test("without a password the account says so and Disconnect GitHub waits for one", async () => {
  launch(signedIn({ hasPassword: false, githubAvailable: true, githubConnected: true }));
  const dialog = await openSettings();

  expect(within(dialog).getByText("Connected. Set a password first to disconnect it.")).toBeTruthy();
  const disconnect = within(dialog).getByRole("button", { name: "Disconnect GitHub" });
  expect(disconnect.getAttribute("aria-disabled")).toBe("true");
});

test("Connect GitHub asks for the password, names GitHub to the command, and the account then shows Connected", async () => {
  let account = signedIn({ googleAvailable: true, githubAvailable: true });
  let finish: (state: AccountState) => void = () => {};
  const calls = launch(account, {
    account_state: () => account,
    account_oauth_connect: () => new Promise((resolve) => (finish = resolve)),
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Connect GitHub" }));
  const ask = await innerDialog();

  type(ask, "Current password", "my password here");
  fireEvent.click(within(ask).getByRole("button", { name: "Connect GitHub" }));

  expect(await within(ask).findByText("Waiting for the browser…")).toBeTruthy();
  expect(calls.find((call) => call.command === "account_oauth_connect")?.args).toEqual({
    provider: "github",
    password: "my password here",
  });
  account = { ...account, githubConnected: true };
  await act(async () => finish(account));

  expect(await screen.findByText("GitHub is connected.")).toBeTruthy();
  expect(within(screen.getByRole("dialog")).getByRole("button", { name: "Disconnect GitHub" })).toBeTruthy();
  expect(within(screen.getByRole("dialog")).getByRole("button", { name: "Connect Google" })).toBeTruthy();
});

test.each([
  ["oauth_in_use", "This GitHub account is already connected to another account. Nothing changed."],
  ["github_no_email", "This GitHub account has no verified primary email address. Verify one on GitHub, then try again."],
  ["oauth_failed", "GitHub sign-in did not work. Try again."],
] as const)("Connect GitHub refused with %s says so, in GitHub's name, and changes nothing", async (code, sentence) => {
  launch(signedIn({ githubAvailable: true }), {
    account_oauth_connect: () => {
      throw { code };
    },
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Connect GitHub" }));
  const ask = await innerDialog();
  type(ask, "Current password", "my password here");

  fireEvent.click(within(ask).getByRole("button", { name: "Connect GitHub" }));

  expect(await within(ask).findByText(sentence)).toBeTruthy();
  expect(within(dialog).queryByText("GitHub is connected.")).toBeNull();
});

test("Disconnect GitHub asks for the password and then the row says Not connected", async () => {
  let account = signedIn({ githubAvailable: true, githubConnected: true });
  const calls = launch(account, {
    account_state: () => account,
    account_oauth_disconnect: () => (account = { ...account, githubConnected: false }),
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Disconnect GitHub" }));
  const ask = await innerDialog();

  type(ask, "Current password", "my password here");
  fireEvent.click(within(ask).getByRole("button", { name: "Disconnect GitHub" }));

  expect(await screen.findByText("GitHub is disconnected.")).toBeTruthy();
  expect(calls.find((call) => call.command === "account_oauth_disconnect")?.args).toEqual({
    provider: "github",
    password: "my password here",
  });
  expect(within(screen.getByRole("dialog")).getByText("Not connected")).toBeTruthy();
});

test("Log out other Macs asks first, says what it cannot undo, and afterwards advises a new key and account", async () => {
  const calls = launch(signedIn(), { account_log_out_others: () => null });
  const dialog = await openSettings();

  fireEvent.click(within(dialog).getByRole("button", { name: "Log out other Macs" }));
  const alert = await screen.findByRole("alertdialog");
  expect(within(alert).getByText(/A Mac in someone else's hands still knows the keys and words it had/)).toBeTruthy();
  expect(within(alert).getByRole("button", { name: "Cancel" }).getAttribute("data-variant")).toBe("default");
  expect(calls.some((call) => call.command === "account_log_out_others")).toBe(false);

  fireEvent.click(within(alert).getByRole("button", { name: "Log out" }));

  expect(await screen.findByText(/make a new S3 key and a new account/)).toBeTruthy();
  expect(calls.filter((call) => call.command === "account_log_out_others")).toHaveLength(1);
});

test("Log out other Macs can be cancelled and does nothing", async () => {
  const calls = launch(signedIn());
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Log out other Macs" }));

  fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Cancel" }));

  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  expect(calls.some((call) => call.command === "account_log_out_others")).toBe(false);
});

test("Log out forgets the account and its storages and names nothing as staying behind, and after the confirmation this Mac goes back to Sign in", async () => {
  let account = signedIn();
  const calls = launch(account, {
    account_state: () => account,
    account_log_out: () => {
      account = accountState();
      return { sessionEnded: true, stage: "connect" };
    },
  });
  const dialog = await openSettings();

  fireEvent.click(within(dialog).getByRole("button", { name: "Log out" }));
  const alert = await screen.findByRole("alertdialog");
  expect(within(alert).getByText(/This Mac forgets the account, its session and its storages\./)).toBeTruthy();
  expect(within(alert).getByText(/Nothing changes in your buckets or on your other Macs/)).toBeTruthy();
  expect(within(alert).queryByText(/stays connected|not confirmed/)).toBeNull();
  fireEvent.click(within(alert).getByRole("button", { name: "Log out" }));

  expect(await screen.findByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
  expect(calls.filter((call) => call.command === "account_log_out")).toHaveLength(1);
  expect(screen.queryByRole("dialog")).toBeNull();
  // The service was told, so there is nothing more to say.
  expect(screen.queryByText(/the service could not be told/)).toBeNull();
});

test("Log out while the service is unreachable says so before and, after, that the session ends only with Log out other Macs or a password change", async () => {
  let account = signedIn({ offline: true });
  launch(account, {
    account_state: () => account,
    account_log_out: () => {
      account = accountState();
      return { sessionEnded: false, stage: "connect" };
    },
  });
  const dialog = await openSettings();

  fireEvent.click(within(dialog).getByRole("button", { name: "Log out" }));
  const alert = await screen.findByRole("alertdialog");
  expect(
    within(alert).getByText(/The account service cannot be reached, so the session cannot be ended now\./),
  ).toBeTruthy();
  fireEvent.click(within(alert).getByRole("button", { name: "Log out" }));

  expect(
    await screen.findByText(
      /Logged out on this Mac, but the service could not be told\. The session ends only with Log out other Macs or a password change\./,
    ),
  ).toBeTruthy();
});

test("Log out refused while a transfer runs keeps the alert open with the reason", async () => {
  launch(signedIn(), {
    account_log_out: () => {
      throw { code: "busy" };
    },
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Log out" }));
  const alert = await screen.findByRole("alertdialog");

  fireEvent.click(within(alert).getByRole("button", { name: "Log out" }));

  expect(await within(alert).findByText("Finish the running transfers first, then try again.")).toBeTruthy();
  expect(screen.queryByRole("heading", { name: "Sign in to Rckeep" })).toBeNull();
});

test("Log out waits for the transfers, with a caption, and opens nothing", async () => {
  launch(signedIn());
  const dialog = await openSettings();
  const button = within(dialog).getByRole("button", { name: "Log out" });
  expect(button.getAttribute("aria-disabled")).toBeNull();

  await act(async () => {
    await emitTransfer({ id: "u1", name: "taxes", step: "uploading" });
  });
  await waitFor(() => expect(button.getAttribute("aria-disabled")).toBe("true"));
  fireEvent.click(button);

  expect(screen.queryByRole("alertdialog")).toBeNull();
});

test("Cancel on the Log out alert leaves this Mac signed in", async () => {
  const calls = launch(signedIn());
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Log out" }));

  const alert = await screen.findByRole("alertdialog");
  expect(within(alert).getByRole("button", { name: "Cancel" }).getAttribute("data-variant")).toBe("default");
  fireEvent.click(within(alert).getByRole("button", { name: "Cancel" }));

  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  expect(calls.some((call) => call.command === "account_log_out")).toBe(false);
});

test("the session ended elsewhere: the archive keeps working and Settings offers Sign in again, with the address kept", async () => {
  launch(signedIn({ signInAgain: true }), { account_cancel: () => null });
  expect(await screen.findByText("No archives")).toBeTruthy();
  const dialog = await openSettings();

  expect(
    within(dialog).getByText(
      /Your session ended elsewhere\. Your archive works from this Mac's copy until you sign in again\./,
    ),
  ).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Sign in again" }));

  expect(await screen.findByRole("heading", { name: "Sign in again" })).toBeTruthy();
  const email = screen.getByLabelText("Email") as HTMLInputElement;
  expect(email.value).toBe("ana@example.com");
  expect(email.readOnly).toBe(true);
});

test("the service is down: Settings says storage changes wait for it, and Check again asks the service", async () => {
  const calls = launch(signedIn({ offline: true }), { account_sync: () => signedIn({ offline: true }) });
  const dialog = await openSettings();

  expect(
    within(dialog).getByText(
      "The account service cannot be reached. Your archive keeps working; changes to the account's storage wait for it.",
    ),
  ).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Check again" }));

  await waitFor(() => expect(calls.filter((call) => call.command === "account_sync")).toHaveLength(1));
});

test("the service refuses this version: Settings says an update is needed", async () => {
  launch(signedIn({ upgradeRequired: true }));
  const dialog = await openSettings();

  expect(
    within(dialog).getByText(
      "This version of Rckeep is too old for the account service. Update Rckeep, then try again.",
    ),
  ).toBeTruthy();
});

const NOTICE_TEXT: Record<AccountNotice["kind"], string> = {
  old_data: "The account service returned older data than this Mac has. This Mac keeps its newer copy.",
  conflicting_data:
    "The account service returned different content for a version this Mac already has. This Mac keeps its own copy.",
  missing: "The account no longer lists this storage. This Mac keeps using it.",
  unreadable: "An item of the account could not be read on this Mac. Nothing was changed.",
};

test.each(Object.entries(NOTICE_TEXT) as [AccountNotice["kind"], string][])(
  "the %s notice has its own text, names the bucket and can be dismissed",
  async (kind, text) => {
    let account = signedIn({ notices: [notice(kind)] });
    const calls = launch(account, {
      account_state: () => account,
      account_dismiss_notice: () => (account = { ...account, notices: [] }),
    });
    const dialog = await openSettings();

    const line = within(dialog).getByText(text);
    expect(line.textContent).toContain(`${BUCKET}: `);
    fireEvent.click(within(dialog).getByRole("button", { name: "Dismiss" }));

    await waitFor(() => expect(within(dialog).queryByText(text)).toBeNull());
    expect(calls.find((call) => call.command === "account_dismiss_notice")?.args).toEqual({ noticeId: `n-${kind}` });
  },
);

test("a notice offers to save this Mac's copy again only when that answers it", async () => {
  let account = signedIn({ notices: [notice("old_data", { canSaveAgain: true }), notice("missing")] });
  const calls = launch(account, {
    account_state: () => account,
    account_save_again: () => (account = { ...account, notices: [account.notices[1]] }),
  });
  const dialog = await openSettings();

  const saves = within(dialog).getAllByRole("button", { name: "Save this Mac's copy again" });
  expect(saves).toHaveLength(1);
  fireEvent.click(saves[0]);

  await waitFor(() =>
    expect(calls.find((call) => call.command === "account_save_again")?.args).toEqual({ noticeId: "n-old_data" }),
  );
  await waitFor(() => expect(within(dialog).queryByRole("button", { name: "Save this Mac's copy again" })).toBeNull());
});

test("only the keys can be edited, saving is an explicit press, and the app says an account keeps one storage", async () => {
  const calls = launch(signedIn(), { test_connection: () => ({ ok: true }), save_connection: () => "ready" });
  const dialog = await openSettings();
  await openPage("Storage");
  await within(dialog).findByLabelText("Bucket");

  expect((within(dialog).getByLabelText("S3 address") as HTMLInputElement).readOnly).toBe(true);
  expect((within(dialog).getByLabelText("Bucket") as HTMLInputElement).readOnly).toBe(true);
  expect((within(dialog).getByLabelText("Access Key ID") as HTMLInputElement).readOnly).toBe(false);
  expect(within(dialog).getByText(/^An account keeps one storage, so its address and bucket cannot change\./)).toBeTruthy();

  type(dialog, "Secret Key", "new-secret");
  expect(
    await within(dialog).findByText("The connection works. Save to use it.", {}, { timeout: 3000 }),
  ).toBeTruthy();
  expect(calls.some((call) => call.command === "save_connection")).toBe(false);
  fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));

  await waitFor(() => expect(calls.filter((call) => call.command === "save_connection")).toHaveLength(1));
  expect(await within(dialog).findByText("Connected")).toBeTruthy();
});

test("another Mac changed the storage first: the screen says so and shows the current values", async () => {
  let accessKeyId = "GK1";
  launch(signedIn(), {
    saved_connection: () => ({ address: "https://s3.example.com", bucket: BUCKET, accessKeyId }),
    test_connection: () => ({ ok: true }),
    save_connection: () => {
      accessKeyId = "GK-from-the-other-mac";
      throw { code: "conflict" };
    },
  });
  const dialog = await openSettings();
  await openPage("Storage");
  await within(dialog).findByLabelText("Bucket");
  type(dialog, "Secret Key", "new-secret");
  await within(dialog).findByRole("button", { name: "Save" }, { timeout: 3000 });
  fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));

  await waitFor(() =>
    expect((within(dialog).getByLabelText("Access Key ID") as HTMLInputElement).value).toBe("GK-from-the-other-mac"),
  );
  expect(within(dialog).getByText("Another Mac changed this first. The current values are shown.")).toBeTruthy();
  expect((within(dialog).getByLabelText("Secret Key") as HTMLInputElement).value).toBe("");
});

test("a save the account refuses is told in its own words and nothing is saved here", async () => {
  launch(signedIn(), {
    test_connection: () => ({ ok: true }),
    save_connection: () => {
      throw { code: "unreachable" };
    },
  });
  const dialog = await openSettings();
  await openPage("Storage");
  await within(dialog).findByLabelText("Bucket");
  type(dialog, "Secret Key", "new-secret");
  await within(dialog).findByRole("button", { name: "Save" }, { timeout: 3000 });

  fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));

  expect(
    await within(dialog).findByText("A storage cannot be added without the account service, and it cannot be reached now. Nothing was changed."),
  ).toBeTruthy();
  // Nothing moved on, and the press can be made again.
  expect(within(dialog).getByRole("button", { name: "Save" })).toBeTruthy();
  expect((within(dialog).getByLabelText("Bucket") as HTMLInputElement).readOnly).toBe(true);
});
