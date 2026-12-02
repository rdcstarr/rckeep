import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import App from "@/App";
import { signedIn } from "@/test/account";
import { emitTransfer, mockBackend } from "@/test/backend";
import { openPage } from "@/test/settings";
import { fakeUpdater } from "@/test/updater";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

/** Starts the app on a connected Mac with one folder archive. */
function launch() {
  mockBackend({
    stage: () => "ready",
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [{ name: "taxes", kind: "folder", size: 10, uploaded: "2026-11-01T00:00:00Z" }],
    list_contents: () => [],
  });
  render(<App />);
}

test("the toolbar offers the update, in the library and in a browse view", async () => {
  fakeUpdater("0.2.1");
  launch();

  expect(await screen.findByRole("button", { name: "Update to 0.2.1" })).toBeTruthy();
  fireEvent.doubleClick(await screen.findByRole("option", { name: /taxes/ }));
  await screen.findByRole("button", { name: "Back" });
  expect(screen.getByRole("button", { name: "Update to 0.2.1" })).toBeTruthy();
});

test("no button appears when there is nothing newer", async () => {
  const fake = fakeUpdater(null);
  launch();
  await screen.findByText("taxes");

  await waitFor(() => expect(fake.checks).toBe(1));
  expect(screen.queryByRole("button", { name: /^Update to/ })).toBeNull();
});

test("an unreachable release server shows nothing", async () => {
  const fake = fakeUpdater(new Error("offline"));
  launch();
  await screen.findByText("taxes");

  await waitFor(() => expect(fake.checks).toBe(1));
  expect(screen.queryByRole("button", { name: /Update|Check/ })).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
});

test("while a transfer is queued the button is disabled with a reason, and it waits for the transfer to finish", async () => {
  const fake = fakeUpdater("0.2.1");
  launch();
  const button = await screen.findByRole("button", { name: "Update to 0.2.1" });
  expect(button.getAttribute("aria-disabled")).toBeNull();

  await act(async () => {
    await emitTransfer({ id: "u1", name: "taxes", step: "queued" });
  });
  await waitFor(() => expect(button.getAttribute("aria-disabled")).toBe("true"));
  fireEvent.click(button);
  expect(fake.installs).toBe(0);

  await act(async () => {
    await emitTransfer({ id: "u1", name: "taxes", step: "done" });
  });
  await waitFor(() => expect(button.getAttribute("aria-disabled")).toBeNull());
  fireEvent.click(button);
  await waitFor(() => expect(fake.installs).toBe(1));
});

test("the button shows the download percent", async () => {
  const fake = fakeUpdater("0.2.1");
  fake.script.events = [
    { event: "Started", data: { contentLength: 100 } },
    { event: "Progress", data: { chunkLength: 42 } },
  ];
  fake.script.hold = new Promise(() => {});
  launch();

  fireEvent.click(await screen.findByRole("button", { name: "Update to 0.2.1" }));

  expect(await screen.findByText("Downloading… 42%")).toBeTruthy();
});

test("a failed signature shows a red button that retries", async () => {
  const fake = fakeUpdater("0.2.1");
  fake.script.error = new Error("signature verification failed");
  launch();

  fireEvent.click(await screen.findByRole("button", { name: "Update to 0.2.1" }));
  const failed = await screen.findByRole("button", { name: "Update could not be verified" });
  expect(failed.className).toContain("text-destructive");

  fake.script.error = undefined;
  fireEvent.click(failed);
  await waitFor(() => expect(fake.relaunched).toBe(1));
});

/** Opens Settings on its App page. */
async function openSettings() {
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  await openPage("App");
  await screen.findByText("Version 0.2.0");
}

test("settings show the installed version and a manual check that says up to date", async () => {
  fakeUpdater(null);
  mockBackend({
    stage: () => "ready",
    saved_connection: () => null,
    list_archives: () => [],
    account_state: () => signedIn(),
  });
  render(<App />);
  await openSettings();

  fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));

  expect(await screen.findByText("You have the latest version.")).toBeTruthy();
});

test("settings say the version is the latest after the automatic check, before any manual one", async () => {
  fakeUpdater(null);
  mockBackend({
    stage: () => "ready",
    saved_connection: () => null,
    list_archives: () => [],
    account_state: () => signedIn(),
  });
  render(<App />);
  await openSettings();

  expect(await screen.findByText("You have the latest version.")).toBeTruthy();
});

test("a manual check can offer the update, and installing from settings uses the same path", async () => {
  fakeUpdater(null);
  mockBackend({ stage: () => "ready", saved_connection: () => null, list_archives: () => [], account_state: () => signedIn() });
  render(<App />);
  await openSettings();
  const fake = fakeUpdater("0.2.1");

  fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));
  expect(await screen.findByText("Version 0.2.1 is available.")).toBeTruthy();
  const buttons = screen.getAllByRole("button", { name: "Update to 0.2.1" });
  fireEvent.click(buttons[buttons.length - 1]);

  await waitFor(() => expect(fake.installs).toBe(1));
  await waitFor(() => expect(fake.relaunched).toBe(1));
});

test("a manual check that cannot reach the server says so", async () => {
  fakeUpdater(new Error("offline"));
  mockBackend({ stage: () => "ready", saved_connection: () => null, list_archives: () => [], account_state: () => signedIn() });
  render(<App />);
  await openSettings();

  fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));

  expect(await screen.findByText("Could not check for updates right now.")).toBeTruthy();
});
