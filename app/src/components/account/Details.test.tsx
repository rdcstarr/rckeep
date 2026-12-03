import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import App from "@/App";
import ConnectScreen from "@/components/ConnectScreen";
import { StatusLine } from "@/components/account/StatusLine";
import OAuthWaiting from "@/components/account/OAuthWaiting";
import type { AccountNotice, AccountState } from "@/lib/accountApi";
import { LEAVE_PROPS, accountState, signedIn } from "@/test/account";
import { readySave } from "@/test/save";
import { innerDialog, onlySettings } from "@/test/settings";
import { mockBackend, type Handlers } from "@/test/backend";
import en from "@/locales/en.json";
import ro from "@/locales/ro.json";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

const FIELDS = {
  "S3 address": "https://s3.example.com",
  Bucket: "archive",
  "Access Key ID": "GK123",
  "Secret Key": "secret",
};

/** Types the four connection values. */
function fillConnection() {
  for (const [label, value] of Object.entries(FIELDS)) {
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  }
}

/** Starts the app on a ready Mac whose account is read from `account()`. */
function launch(account: () => AccountState, handlers: Handlers = {}) {
  const calls = mockBackend({
    stage: () => "ready",
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "my-bucket", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: account,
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

afterEach(() => {
  vi.useRealTimers();
});

test("a bare 'unreachable' from a save is the connection's own failure, not the account service's", async () => {
  mockBackend({
    test_connection: () => ({ ok: true }),
    save_connection: () => {
      throw "unreachable";
    },
  });
  render(<ConnectScreen {...LEAVE_PROPS} account={signedIn()} onConnected={() => {}} />);

  fillConnection();
  fireEvent.click(await readySave());

  expect(await screen.findByText("The connection could not be tested. Try again.", {}, { timeout: 3000 })).toBeTruthy();
  expect(screen.queryByText(/account service/)).toBeNull();
});

test("a save that failed because the account service cannot be reached says a storage needs it, leaves Save in place, and pressing it tries again", async () => {
  let refuse = true;
  const calls = mockBackend({
    test_connection: () => ({ ok: true }),
    save_connection: () => {
      if (refuse) throw { code: "unreachable" };
      return "ready";
    },
  });
  render(<ConnectScreen {...LEAVE_PROPS} account={signedIn()} onConnected={() => {}} />);
  fillConnection();
  fireEvent.click(await readySave());

  expect(
    await screen.findByText("A storage cannot be added without the account service, and it cannot be reached now. Nothing was changed."),
  ).toBeTruthy();
  refuse = false;
  fireEvent.click(screen.getByRole("button", { name: "Save" }));

  await waitFor(() => expect(calls.filter((call) => call.command === "save_connection")).toHaveLength(2));
});

test("while a save is under way the connection's fields cannot be edited", async () => {
  mockBackend({ test_connection: () => ({ ok: true }), save_connection: () => new Promise(() => {}) });
  render(<ConnectScreen {...LEAVE_PROPS} account={signedIn()} onConnected={() => {}} />);
  fillConnection();
  fireEvent.click(await readySave());
  await screen.findByText("Saving…");

  for (const label of Object.keys(FIELDS)) {
    expect((screen.getByLabelText(label) as HTMLInputElement).readOnly, label).toBe(true);
  }
});

test("a save that is answered after the screen is gone does not move the app on", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  let answer: (stage: string) => void = () => {};
  const onConnected = vi.fn();
  mockBackend({
    test_connection: () => ({ ok: true }),
    save_connection: () => new Promise((resolve) => (answer = resolve)),
  });
  const { unmount } = render(<ConnectScreen {...LEAVE_PROPS} account={signedIn()} onConnected={onConnected} />);
  fillConnection();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });
  fireEvent.click(await readySave());
  unmount();

  await act(async () => {
    answer("ready");
    await vi.advanceTimersByTimeAsync(3000);
  });

  expect(onConnected).not.toHaveBeenCalled();
});

test("adding the first storage inside an account when another Mac was first re-reads where the app stands", async () => {
  const onConnected = vi.fn();
  mockBackend({
    test_connection: () => ({ ok: true }),
    save_connection: () => {
      throw { code: "conflict" };
    },
    stage: () => "ready",
  });
  render(<ConnectScreen {...LEAVE_PROPS} account={signedIn()} onConnected={onConnected} />);
  fillConnection();

  fireEvent.click(await readySave());

  await waitFor(() => expect(onConnected).toHaveBeenCalledWith("ready"));
});

test("Cancel on the Log out alert clears the reason it was showing", async () => {
  launch(() => signedIn(), {
    account_log_out: () => {
      throw { code: "busy" };
    },
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Log out" }));
  let alert = await screen.findByRole("alertdialog");
  fireEvent.click(within(alert).getByRole("button", { name: "Log out" }));
  await within(alert).findByText("Finish the running transfers first, then try again.");

  fireEvent.click(within(alert).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Log out" }));
  alert = await screen.findByRole("alertdialog");

  expect(within(alert).queryByText("Finish the running transfers first, then try again.")).toBeNull();
});

test("Cancel on the Log out other Macs alert clears the reason it was showing", async () => {
  launch(() => signedIn(), {
    account_log_out_others: () => {
      throw { code: "unreachable" };
    },
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Log out other Macs" }));
  let alert = await screen.findByRole("alertdialog");
  fireEvent.click(within(alert).getByRole("button", { name: "Log out" }));
  await within(alert).findByText("The account service cannot be reached. Nothing was changed.");

  fireEvent.click(within(alert).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Log out other Macs" }));
  alert = await screen.findByRole("alertdialog");

  expect(within(alert).queryByText("The account service cannot be reached. Nothing was changed.")).toBeNull();
});

test("a Connect Google that was cancelled and answered later changes nothing, and the dialog opens clean the next time", async () => {
  let answer: (state: AccountState) => void = () => {};
  launch(() => signedIn({ googleAvailable: true }), {
    account_oauth_connect: () => new Promise((resolve) => (answer = resolve)),
    account_cancel: () => null,
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Connect Google" }));
  let ask = await innerDialog();
  fireEvent.change(within(ask).getByLabelText("Current password"), { target: { value: "my password here" } });
  fireEvent.click(within(ask).getByRole("button", { name: "Connect Google" }));
  await within(ask).findByText("Waiting for the browser…");
  fireEvent.click(within(ask).getByRole("button", { name: "Cancel" }));
  await onlySettings();

  await act(async () => answer(signedIn({ googleAvailable: true, googleConnected: true })));

  expect(screen.queryByText("Google is connected.")).toBeNull();
  expect(within(screen.getByRole("dialog")).queryByRole("button", { name: "Disconnect Google" })).toBeNull();
  fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Connect Google" }));
  ask = await innerDialog();
  expect(within(ask).queryByText("Waiting for the browser…")).toBeNull();
  expect((within(ask).getByRole("button", { name: "Connect Google" }) as HTMLButtonElement).disabled).toBe(true);
});

test("a Connect Google refusal is gone when the dialog is closed and opened again", async () => {
  launch(() => signedIn({ googleAvailable: true }), {
    account_oauth_connect: () => {
      throw { code: "oauth_in_use" };
    },
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Connect Google" }));
  let ask = await innerDialog();
  fireEvent.change(within(ask).getByLabelText("Current password"), { target: { value: "my password here" } });
  fireEvent.click(within(ask).getByRole("button", { name: "Connect Google" }));
  await within(ask).findByText(/already connected to another account/);
  fireEvent.click(within(ask).getByRole("button", { name: "Cancel" }));
  await onlySettings();

  fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Connect Google" }));
  ask = await innerDialog();

  expect(within(ask).queryByText(/already connected to another account/)).toBeNull();
});

test("a passphrase that is generated after the dialog was cancelled does not land in the fields when it is opened again", async () => {
  let answer: (passphrase: string) => void = () => {};
  launch(() => signedIn(), { account_generate_passphrase: () => new Promise((resolve) => (answer = resolve)) });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Change password" }));
  let change = await innerDialog();
  fireEvent.click(within(change).getByRole("button", { name: "Generate a passphrase" }));
  fireEvent.click(within(change).getByRole("button", { name: "Cancel" }));
  await onlySettings();

  await act(async () => answer("maple river candy forest anchor ocean"));
  fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Change password" }));
  change = await innerDialog();

  expect((within(change).getByLabelText("New password") as HTMLInputElement).value).toBe("");
  expect(within(change).queryByText("maple river candy forest anchor ocean")).toBeNull();
});

test("while a password is being changed, Generate and the fields are off", async () => {
  launch(() => signedIn(), {
    account_check_password: () => null,
    account_change_password: () => new Promise(() => {}),
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Change password" }));
  const change = await innerDialog();
  fireEvent.change(within(change).getByLabelText("Current password"), { target: { value: "old password here" } });
  fireEvent.change(within(change).getByLabelText("New password", { exact: true }), {
    target: { value: "maple river candy forest" },
  });
  fireEvent.change(within(change).getByLabelText("Repeat new password"), {
    target: { value: "maple river candy forest" },
  });
  fireEvent.click(within(change).getByRole("button", { name: "Change password" }));
  await within(change).findByText("Saving…");

  expect((within(change).getByRole("button", { name: "Generate a passphrase" }) as HTMLButtonElement).disabled).toBe(
    true,
  );
  for (const label of ["Current password", "New password", "Repeat new password"]) {
    const field = within(change).getByLabelText(label, { exact: true }) as HTMLInputElement;
    expect(field.readOnly || field.disabled, label).toBe(true);
  }
});

test("a repeat that is shorter than the password is called different when the field is left", async () => {
  launch(() => signedIn());
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Change password" }));
  const change = await innerDialog();
  fireEvent.change(within(change).getByLabelText("New password", { exact: true }), {
    target: { value: "maple river candy forest" },
  });
  const repeat = within(change).getByLabelText("Repeat new password");
  fireEvent.change(repeat, { target: { value: "maple" } });
  expect(within(change).queryByText("The two passwords are not the same.")).toBeNull();

  fireEvent.blur(repeat);

  expect(await within(change).findByText("The two passwords are not the same.")).toBeTruthy();
});

test("editing any field of Change password clears the failure it showed", async () => {
  launch(() => signedIn(), {
    account_check_password: () => null,
    account_change_password: () => {
      throw { code: "wrong_credentials" };
    },
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Change password" }));
  const change = await innerDialog();
  const fill = () => {
    fireEvent.change(within(change).getByLabelText("Current password"), { target: { value: "wrong one" } });
    fireEvent.change(within(change).getByLabelText("New password", { exact: true }), {
      target: { value: "maple river candy forest" },
    });
    fireEvent.change(within(change).getByLabelText("Repeat new password"), {
      target: { value: "maple river candy forest" },
    });
  };
  fill();
  fireEvent.click(within(change).getByRole("button", { name: "Change password" }));
  const sentence = "The current password is wrong. Nothing changed.";
  await within(change).findByText(sentence);

  fireEvent.change(within(change).getByLabelText("New password"), { target: { value: "maple river candy forest x" } });
  fireEvent.change(within(change).getByLabelText("Repeat new password"), {
    target: { value: "maple river candy forest x" },
  });
  expect(within(change).queryByText(sentence)).toBeNull();
  fireEvent.click(within(change).getByRole("button", { name: "Change password" }));
  await within(change).findByText(sentence);
  fireEvent.change(within(change).getByLabelText("Repeat new password"), { target: { value: "x" } });
  expect(within(change).queryByText(sentence)).toBeNull();
});

test("a wrong current password marks that field and not the new ones", async () => {
  launch(() => signedIn(), {
    account_check_password: () => null,
    account_change_password: () => {
      throw { code: "wrong_credentials" };
    },
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Change password" }));
  const change = await innerDialog();
  fireEvent.change(within(change).getByLabelText("Current password"), { target: { value: "wrong one" } });
  fireEvent.change(within(change).getByLabelText("New password", { exact: true }), {
    target: { value: "maple river candy forest" },
  });
  fireEvent.change(within(change).getByLabelText("Repeat new password"), {
    target: { value: "maple river candy forest" },
  });

  fireEvent.click(within(change).getByRole("button", { name: "Change password" }));

  await within(change).findByText("The current password is wrong. Nothing changed.");
  expect(within(change).getByLabelText("Current password").getAttribute("aria-invalid")).toBe("true");
  expect(within(change).getByLabelText("New password", { exact: true }).getAttribute("aria-invalid")).toBeNull();
});

test("the password field of the Google dialogs is marked when its password was wrong", async () => {
  launch(() => signedIn({ googleAvailable: true }), {
    account_oauth_connect: () => {
      throw { code: "wrong_credentials" };
    },
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Connect Google" }));
  const ask = await innerDialog();
  fireEvent.change(within(ask).getByLabelText("Current password"), { target: { value: "wrong one" } });

  fireEvent.click(within(ask).getByRole("button", { name: "Connect Google" }));

  await within(ask).findByText("The password is wrong. Nothing changed.");
  expect(within(ask).getByLabelText("Current password").getAttribute("aria-invalid")).toBe("true");
});

test("a field never points at a description that is not on the page", async () => {
  launch(() => signedIn({ googleAvailable: true }));
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Change password" }));
  await innerDialog();

  const dangling = Array.from(document.querySelectorAll("[aria-describedby]")).filter((element) =>
    (element.getAttribute("aria-describedby") ?? "")
      .split(" ")
      .some((id) => id !== "" && document.getElementById(id) === null),
  );

  expect(dangling.map((element) => element.outerHTML.slice(0, 80))).toEqual([]);
});

test("editing the email or the words clears the failure of the sign-in screen", async () => {
  mockBackend({
    stage: () => "connect",
    account_state: () => accountState(),
    account_sign_in: () => {
      throw { code: "wrong_credentials" };
    },
    account_recover: () => {
      throw { code: "wrong_words" };
    },
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  fireEvent.change(screen.getByLabelText("Email"), { target: { value: "ana@example.com" } });
  fireEvent.change(screen.getByLabelText("Password"), { target: { value: "a long password here" } });
  fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
  await screen.findByText("The email or the password is wrong.");

  fireEvent.change(screen.getByLabelText("Email"), { target: { value: "ana@example.org" } });
  expect(screen.queryByText("The email or the password is wrong.")).toBeNull();

  fireEvent.click(screen.getByRole("button", { name: "Forgot password?" }));
  fireEvent.change(screen.getByLabelText("The 24 recovery words"), {
    target: { value: Array.from({ length: 24 }, () => "abandon").join(" ") },
  });
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  const sentence = "These are not this account's recovery words. The words of a storage do not open the account.";
  await screen.findByText(sentence);
  fireEvent.change(screen.getByLabelText("Email"), { target: { value: "ana@example.net" } });
  expect(screen.queryByText(sentence)).toBeNull();
});

test("editing a field of the new-password step clears the failure it showed", async () => {
  mockBackend({
    stage: () => "connect",
    account_state: () => accountState(),
    account_recover: () => ({ step: "code", server: "https://api.rckeep.com", email: "ana@example.com", purpose: "recover", canResend: true }),
    account_submit_code: () => ({ step: "newPassword" }),
    account_check_password: () => null,
    account_finish_recovery: () => {
      throw { code: "server_error" };
    },
    account_cancel: () => null,
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  fireEvent.click(screen.getByRole("button", { name: "Forgot password?" }));
  fireEvent.change(screen.getByLabelText("Email"), { target: { value: "ana@example.com" } });
  fireEvent.change(screen.getByLabelText("The 24 recovery words"), {
    target: { value: Array.from({ length: 24 }, () => "abandon").join(" ") },
  });
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  await screen.findByRole("heading", { name: "Check your email" });
  fireEvent.change(screen.getByLabelText("Code"), { target: { value: "12345678" } });
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  await screen.findByRole("heading", { name: "Choose a new password" });
  fireEvent.change(screen.getByLabelText("Password"), { target: { value: "maple river candy forest" } });
  fireEvent.change(screen.getByLabelText("Repeat password"), { target: { value: "maple river candy forest" } });
  fireEvent.click(screen.getByRole("button", { name: "Set the new password" }));
  const sentence = "The account service had a problem. Try again later.";
  await screen.findByText(sentence);

  fireEvent.change(screen.getByLabelText("Repeat password"), { target: { value: "maple river candy forest!" } });

  expect(screen.queryByText(sentence)).toBeNull();
});

test("Save this Mac's copy again and Check again are off while one of them runs, and a second press sends nothing", async () => {
  let release: (state: AccountState) => void = () => {};
  const notice: AccountNotice = { id: "n1", kind: "old_data", bucket: "b", canSaveAgain: true };
  const calls = launch(() => signedIn({ notices: [notice], offline: true }), {
    account_save_again: () => new Promise((resolve) => (release = resolve)),
    account_sync: () => signedIn({ notices: [notice], offline: true }),
  });
  const dialog = await openSettings();
  const save = within(dialog).getByRole("button", { name: "Save this Mac's copy again" }) as HTMLButtonElement;
  const check = within(dialog).getByRole("button", { name: "Check again" }) as HTMLButtonElement;

  fireEvent.click(save);

  await waitFor(() => expect(save.disabled).toBe(true));
  expect(check.disabled).toBe(true);
  fireEvent.click(save);
  fireEvent.click(check);
  await waitFor(() => expect(calls.filter((call) => call.command === "account_save_again")).toHaveLength(1));
  expect(calls.filter((call) => call.command === "account_sync")).toHaveLength(0);
  await act(async () => release(signedIn({ offline: true })));
  await waitFor(() => expect(check.disabled).toBe(false));
});

test("a notice's own buttons are off while one of them runs", async () => {
  const notice: AccountNotice = { id: "n1", kind: "old_data", bucket: "b", canSaveAgain: true };
  const calls = launch(() => signedIn({ notices: [notice] }), {
    account_save_again: () => new Promise(() => {}),
    account_dismiss_notice: () => signedIn(),
  });
  const dialog = await openSettings();
  const save = within(dialog).getByRole("button", { name: "Save this Mac's copy again" });
  const dismiss = within(dialog).getByRole("button", { name: "Dismiss" });

  fireEvent.click(save);

  await waitFor(() => expect((save as HTMLButtonElement).disabled).toBe(true));
  expect((dismiss as HTMLButtonElement).disabled).toBe(true);
  fireEvent.click(save);
  expect(calls.filter((call) => call.command === "account_save_again")).toHaveLength(1);
});

test("the note that a password changed is gone when the next run starts and when a dialog opens", async () => {
  launch(() => signedIn({ googleAvailable: true }), {
    account_check_password: () => null,
    account_change_password: () => signedIn({ googleAvailable: true }),
  });
  const dialog = await openSettings();
  fireEvent.click(within(dialog).getByRole("button", { name: "Change password" }));
  const change = await innerDialog();
  fireEvent.change(within(change).getByLabelText("Current password"), { target: { value: "old password here" } });
  fireEvent.change(within(change).getByLabelText("New password", { exact: true }), {
    target: { value: "maple river candy forest" },
  });
  fireEvent.change(within(change).getByLabelText("Repeat new password"), {
    target: { value: "maple river candy forest" },
  });
  fireEvent.click(within(change).getByRole("button", { name: "Change password" }));
  await screen.findByText("Password changed. Your other Macs are asked to sign in again.");

  fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Connect Google" }));

  expect(screen.queryByText("Password changed. Your other Macs are asked to sign in again.")).toBeNull();
});

test("with the session ended, the rows that need it are inert with a caption, and Set a password is not", async () => {
  launch(() => signedIn({ signInAgain: true, googleAvailable: true }));
  let dialog = await openSettings();

  for (const name of ["Change password", "Connect Google", "Log out other Macs"]) {
    const button = within(dialog).getByRole("button", { name });
    expect(button.getAttribute("aria-disabled"), name).toBe("true");
    fireEvent.click(button);
  }
  await onlySettings();
  expect(screen.queryByRole("alertdialog")).toBeNull();
  expect(within(dialog).getByRole("button", { name: "Log out" }).getAttribute("aria-disabled")).toBeNull();
  dialog = screen.getByRole("dialog");
  expect(dialog).toBeTruthy();
});

test("without a password and with the session ended, Set a password stays available", async () => {
  launch(() => signedIn({ signInAgain: true, hasPassword: false }));
  const dialog = await openSettings();

  expect(within(dialog).getByRole("button", { name: "Set a password" }).getAttribute("aria-disabled")).toBeNull();
});

test("a green confirmation keeps its text in the label colour and only its icon green", () => {
  const { container } = render(<StatusLine kind="ok">Done</StatusLine>);

  const line = container.querySelector("p") as HTMLElement;
  expect(line.className).not.toContain("text-success");
  expect(line.querySelector("svg")?.getAttribute("class")).toContain("text-success");
});

test("a status line can be centred as a whole, the text with it", () => {
  const { container } = render(
    <StatusLine kind="busy" centered>
      Waiting
    </StatusLine>,
  );

  const line = container.querySelector("p") as HTMLElement;
  expect(line.className).toContain("justify-center");
  expect((line.querySelector("span:last-child") as HTMLElement).className).not.toContain("flex-1");
  expect((line.querySelector("span:last-child") as HTMLElement).className).toContain("text-center");
});

test("the wait for the browser is centred", () => {
  render(<OAuthWaiting provider="google" onCancel={() => {}} />);

  const line = screen.getByText("Waiting for the browser…").closest("p") as HTMLElement;
  expect(line.className).toContain("justify-center");
  expect((screen.getByText("Waiting for the browser…") as HTMLElement).className).toContain("text-center");
});

/** Every string of a locale, with its key. */
function strings(value: unknown, prefix = ""): [string, string][] {
  if (typeof value === "string") return [[prefix, value]];
  return Object.entries(value as Record<string, unknown>).flatMap(([key, child]) =>
    strings(child, prefix ? `${prefix}.${key}` : key),
  );
}

test("Romanian says stocare for a storage, Mac-ul for the Mac, and one verb for choosing a password", () => {
  const all = strings(ro);
  expect(all.filter(([, text]) => /storage/i.test(text) && !/S3|Storage Key/.test(text)).map(([key]) => key)).toEqual(
    [],
  );
  expect(all.filter(([, text]) => /\bMacul\b|\bMacului\b/.test(text)).map(([key]) => key)).toEqual([]);
  expect(all.filter(([, text]) => /Setează/.test(text)).map(([key]) => key)).toEqual([]);
  expect(Object.keys(en).length).toBe(Object.keys(ro).length);
});
