import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import App from "@/App";
import Settings from "@/components/settings/Settings";
import type { AccountState } from "@/lib/accountApi";
import { ACCOUNT_PROPS, accountState, signedIn } from "@/test/account";
import { mockBackend, type Handlers } from "@/test/backend";
import { innerDialog, onlySettings, openPage } from "@/test/settings";
import { NO_UPDATER } from "@/test/updater";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

/** Starts the app on a connected Mac whose account is `account` and returns the log of the commands it sends. */
function launch(account: AccountState, handlers: Handlers = {}) {
  const calls = mockBackend({
    stage: () => "ready",
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "my-bucket", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => account,
    ...handlers,
  });
  render(<App />);
  return calls;
}

/** Presses the gear and returns the Settings dialog. */
async function openSettings() {
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  return screen.findByRole("dialog", { name: "Settings" });
}

/** The sidebar entry with this name. */
const tab = (name: string) => screen.getByRole("tab", { name });

test("the gear opens Settings on Account, with Account, Storage and App in the sidebar", async () => {
  launch(signedIn());
  const dialog = await openSettings();

  expect(within(dialog).getAllByRole("tab").map((entry) => entry.textContent)).toEqual(["Account", "Storage", "App"]);
  expect(tab("Account").getAttribute("aria-selected")).toBe("true");
  expect(within(dialog).getByRole("heading", { name: "Account" })).toBeTruthy();
  expect(await within(dialog).findByText("ana@example.com")).toBeTruthy();
});

test("each sidebar entry shows its page and only its page", async () => {
  launch(signedIn());
  const dialog = await openSettings();
  await within(dialog).findByText("ana@example.com");

  await openPage("Storage");
  expect(await within(dialog).findByLabelText("S3 address")).toBeTruthy();
  expect(within(dialog).getByRole("heading", { name: "Storage" })).toBeTruthy();
  expect(within(dialog).queryByText("ana@example.com")).toBeNull();
  expect(within(dialog).queryByText("Version 0.2.0")).toBeNull();

  await openPage("App");
  expect(await within(dialog).findByText("Version 0.2.0")).toBeTruthy();
  expect(within(dialog).getByRole("heading", { name: "App" })).toBeTruthy();
  expect(within(dialog).queryByLabelText("S3 address")).toBeNull();

  await openPage("Account");
  expect(await within(dialog).findByText("ana@example.com")).toBeTruthy();
});

test("Settings opens on Account again after it was closed on another page", async () => {
  launch(signedIn());
  const dialog = await openSettings();
  await openPage("App");
  await within(dialog).findByText("Version 0.2.0");

  fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await openSettings();

  expect(tab("Account").getAttribute("aria-selected")).toBe("true");
});

test("the Account page's actions each open their own dialog", async () => {
  launch(signedIn({ googleAvailable: true }));
  const dialog = await openSettings();

  fireEvent.click(await within(dialog).findByRole("button", { name: "Change password" }));
  expect(within(await innerDialog()).getByRole("heading", { name: "Change password" })).toBeTruthy();
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  await onlySettings();

  fireEvent.click(within(dialog).getByRole("button", { name: "Connect Google" }));
  expect(within(await innerDialog()).getByRole("heading", { name: "Connect Google" })).toBeTruthy();
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  await onlySettings();

  fireEvent.click(within(dialog).getByRole("button", { name: "Log out other Macs" }));
  expect(await screen.findByRole("alertdialog")).toBeTruthy();
  fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());

  fireEvent.click(within(dialog).getByRole("button", { name: "Log out" }));
  expect(within(await screen.findByRole("alertdialog")).getByText("Log out of the account?")).toBeTruthy();
});

test("Log out is the last thing on the Account page, with no hairline over it", async () => {
  launch(signedIn({ googleAvailable: true }));
  const dialog = await openSettings();
  const logOut = await within(dialog).findByRole("button", { name: "Log out" });
  const buttons = within(dialog).getAllByRole("button").filter((button) => button.closest("[role=tabpanel]"));

  expect(buttons[buttons.length - 1]).toBe(logOut);
  expect(logOut.parentElement?.className).not.toContain("border-t");
});

test("the Storage page's action asks about an address that is not encrypted", async () => {
  launch(signedIn(), {
    test_connection: () => ({ ok: true }),
    save_connection: () => {
      throw "plain http";
    },
  });
  const dialog = await openSettings();
  await openPage("Storage");
  fireEvent.change(await within(dialog).findByLabelText("Secret Key"), { target: { value: "new-secret" } });
  fireEvent.click(await within(dialog).findByRole("button", { name: "Save" }, { timeout: 3000 }));

  expect(within(await screen.findByRole("alertdialog")).getByText("This address is not encrypted")).toBeTruthy();
});

test("Close is a normal button on every page, so Save is the one default button of Storage", async () => {
  launch(signedIn(), { test_connection: () => ({ ok: true }), save_connection: () => "ready" });
  const dialog = await openSettings();
  const close = within(dialog).getByRole("button", { name: "Close" });
  expect(close.getAttribute("data-variant")).toBe("outline");

  await openPage("Storage");
  fireEvent.change(await within(dialog).findByLabelText("Secret Key"), { target: { value: "new-secret" } });
  const save = await within(dialog).findByRole("button", { name: "Save" }, { timeout: 3000 });

  expect(save.getAttribute("data-variant")).toBe("default");
  expect(close.getAttribute("data-variant")).toBe("outline");
  const defaults = within(dialog).getAllByRole("button").filter((button) => button.getAttribute("data-variant") === "default");
  expect(defaults).toEqual([save]);
});

test("the Storage page explains in one paragraph above the box why the address is locked and when the saved connection is replaced", async () => {
  launch(signedIn());
  const dialog = await openSettings();
  await openPage("Storage");

  expect(
    await within(dialog).findByText(
      "An account keeps one storage, so its address and bucket cannot change. Type a new Secret Key and the keys are tested automatically; the saved connection is replaced only if they work.",
    ),
  ).toBeTruthy();
});

test("a saved connection that cannot be read says so with Try again, instead of empty locked fields, and Try again reads it again", async () => {
  let failing = true;
  const calls: string[] = [];
  launch(signedIn(), {
    saved_connection: () => {
      calls.push("read");
      if (failing) throw new Error("backend unavailable");
      return { address: "https://s3.example.com", bucket: "my-bucket", accessKeyId: "GK1" };
    },
  });
  const dialog = await openSettings();
  await openPage("Storage");

  expect(await within(dialog).findByText("The saved connection could not be read.")).toBeTruthy();
  expect(within(dialog).queryByLabelText("Bucket")).toBeNull();

  failing = false;
  fireEvent.click(within(dialog).getByRole("button", { name: "Try again" }));

  expect(((await within(dialog).findByLabelText("Bucket")) as HTMLInputElement).value).toBe("my-bucket");
  expect(within(dialog).queryByText("The saved connection could not be read.")).toBeNull();
  expect(calls.length).toBeGreaterThanOrEqual(2);
});

test("the App page's action checks for updates and says what it found", async () => {
  launch(signedIn());
  const dialog = await openSettings();
  await openPage("App");

  fireEvent.click(await within(dialog).findByRole("button", { name: "Check for updates" }));

  expect(await within(dialog).findByText("You have the latest version.")).toBeTruthy();
});

/** The Open at login switch of the App page. */
const loginSwitch = (dialog: HTMLElement) => within(dialog).findByRole("switch", { name: "Open at login" });

test("the Open at login switch is off until the owner turns it on", async () => {
  launch(signedIn());
  const dialog = await openSettings();
  await openPage("App");

  const login = await loginSwitch(dialog);
  await waitFor(() => expect((login as HTMLButtonElement).disabled).toBe(false));
  expect(login.getAttribute("aria-checked")).toBe("false");
  expect(login.getAttribute("aria-describedby")).toBeTruthy();
  expect(within(dialog).getByText("Rckeep starts in the menu bar when you log in to this Mac.").id).toBe(
    login.getAttribute("aria-describedby"),
  );
});

test("turning Open at login on sets it and the switch stays on when Settings is opened again", async () => {
  const calls = launch(signedIn());
  const dialog = await openSettings();
  await openPage("App");
  const login = await loginSwitch(dialog);
  await waitFor(() => expect((login as HTMLButtonElement).disabled).toBe(false));

  fireEvent.click(login);
  await waitFor(() => expect(login.getAttribute("aria-checked")).toBe("true"));
  expect(calls.filter((call) => call.command === "set_open_at_login").map((call) => call.args)).toEqual([{ on: true }]);

  fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  const reopened = await openSettings();
  await openPage("App");
  await waitFor(async () => expect((await loginSwitch(reopened)).getAttribute("aria-checked")).toBe("true"));
});

test("turning Open at login off removes it and the switch stays off when Settings is opened again", async () => {
  const calls = launch(signedIn());
  const dialog = await openSettings();
  await openPage("App");
  const login = await loginSwitch(dialog);
  await waitFor(() => expect((login as HTMLButtonElement).disabled).toBe(false));
  fireEvent.click(login);
  await waitFor(() => expect(login.getAttribute("aria-checked")).toBe("true"));
  await waitFor(() => expect((login as HTMLButtonElement).disabled).toBe(false));

  fireEvent.click(login);
  await waitFor(() => expect(login.getAttribute("aria-checked")).toBe("false"));
  expect(calls.filter((call) => call.command === "set_open_at_login").map((call) => call.args)).toEqual([{ on: true }, { on: false }]);

  fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  const reopened = await openSettings();
  await openPage("App");
  await waitFor(async () => expect((await loginSwitch(reopened)).getAttribute("aria-checked")).toBe("false"));
});

test("when the Mac refuses the change the switch returns to what is set and the page says so, until a change works", async () => {
  let refusing = true;
  launch(signedIn(), {
    set_open_at_login: (args) => {
      if (refusing) throw "The login item could not be changed.";
      return args.on;
    },
  });
  const dialog = await openSettings();
  await openPage("App");
  const login = await loginSwitch(dialog);
  await waitFor(() => expect((login as HTMLButtonElement).disabled).toBe(false));

  fireEvent.click(login);

  expect(await within(dialog).findByText("Open at login could not be changed. Try again.")).toBeTruthy();
  await waitFor(() => expect((login as HTMLButtonElement).disabled).toBe(false));
  expect(login.getAttribute("aria-checked")).toBe("false");

  refusing = false;
  fireEvent.click(login);

  await waitFor(() => expect(login.getAttribute("aria-checked")).toBe("true"));
  expect(within(dialog).queryByText("Open at login could not be changed. Try again.")).toBeNull();
});

test("the Open at login switch cannot be pressed until the setting has been read", async () => {
  let answer: (on: boolean) => void = () => {};
  const read = new Promise<boolean>((resolve) => (answer = resolve));
  launch(signedIn(), { open_at_login: () => read });
  const dialog = await openSettings();
  await openPage("App");

  const login = await loginSwitch(dialog);
  expect((login as HTMLButtonElement).disabled).toBe(true);
  expect(login.getAttribute("aria-checked")).toBe("false");

  answer(true);

  await waitFor(() => expect((login as HTMLButtonElement).disabled).toBe(false));
  expect(login.getAttribute("aria-checked")).toBe("true");
});

test("the App page shows the legal line for the hosted service and its links ask for their pages", async () => {
  const open = vi.fn((_args: Record<string, unknown>) => null);
  launch(signedIn(), { open_legal_page: open });
  const dialog = await openSettings();
  await openPage("App");

  expect(
    await within(dialog).findByText(
      (_, element) =>
        element?.tagName === "P" &&
        element.textContent === "By using an Rckeep account, you agree to the Terms of Use and have read the Privacy Policy.",
    ),
  ).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Terms of Use" }));
  fireEvent.click(within(dialog).getByRole("button", { name: "Privacy Policy" }));

  await waitFor(() => expect(open).toHaveBeenCalledTimes(2));
  expect(open.mock.calls.map(([args]) => args)).toEqual([{ page: "terms" }, { page: "privacy" }]);
});

test("the App page shows no legal line for an own server", async () => {
  launch(signedIn({ server: "keep.example.org", hostedServer: false }));
  const dialog = await openSettings();
  await openPage("App");

  expect(await within(dialog).findByText("Version 0.2.0")).toBeTruthy();
  expect(within(dialog).queryByRole("button", { name: "Terms of Use" })).toBeNull();
  expect(within(dialog).queryByRole("button", { name: "Privacy Policy" })).toBeNull();
});

test("the arrow keys move through the sidebar and show the page they land on", async () => {
  launch(signedIn());
  const dialog = await openSettings();
  await within(dialog).findByText("ana@example.com");
  tab("Account").focus();

  fireEvent.keyDown(tab("Account"), { key: "ArrowDown" });
  await waitFor(() => expect(tab("Storage").getAttribute("aria-selected")).toBe("true"));
  expect(document.activeElement).toBe(tab("Storage"));
  expect(await within(dialog).findByLabelText("S3 address")).toBeTruthy();

  fireEvent.keyDown(tab("Storage"), { key: "ArrowDown" });
  await waitFor(() => expect(tab("App").getAttribute("aria-selected")).toBe("true"));
  expect(await within(dialog).findByText("Version 0.2.0")).toBeTruthy();

  fireEvent.keyDown(tab("App"), { key: "ArrowUp" });
  await waitFor(() => expect(tab("Storage").getAttribute("aria-selected")).toBe("true"));
});

test("Escape closes Settings and leaves the library as it was", async () => {
  launch(signedIn());
  const dialog = await openSettings();
  await within(dialog).findByText("ana@example.com");

  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });

  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(screen.getByRole("heading", { name: "Archives" })).toBeTruthy();
});

test("without an account no page of Settings is shown", () => {
  mockBackend({ saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }) });
  const onClose = vi.fn();
  render(
    <Settings
      {...ACCOUNT_PROPS}
      account={accountState()}
      updater={NO_UPDATER}
      transfersBusy={false}
      open
      onClose={onClose}
      onConnected={() => {}}
    />,
  );

  expect(screen.queryByRole("dialog")).toBeNull();
  expect(screen.queryByRole("tab")).toBeNull();
  expect(onClose).toHaveBeenCalled();
});

test("a Mac that is not signed in shows Sign in, with no gear and no Settings", async () => {
  launch(accountState(), { stage: () => "connect" });

  expect(await screen.findByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Settings" })).toBeNull();
  expect(screen.queryByRole("tab")).toBeNull();
});
