import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import App from "@/App";
import { REFRESH_EVERY_MS } from "@/hooks/useListRefresh";
import { WRONG_WORDS, type Stage } from "@/lib/api";
import { signedIn } from "@/test/account";
import { emitTransfer, mockBackend, type Handlers } from "@/test/backend";

// The window's drag-and-drop listener, kept so a test can drop files on it.
let drop: (payload: unknown) => void = () => {};
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: async (handler: (event: { payload: unknown }) => void) => {
      drop = (payload) => handler({ payload });
      return () => {};
    },
  }),
}));

/** Starts the app on a ready Mac whose session ended, with extra commands answered by `handlers`. */
function launch(handlers: Handlers = {}, stage: Stage = "ready") {
  return mockBackend({
    stage: () => stage,
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => signedIn({ signInAgain: true }),
    account_cancel: () => null,
    ...handlers,
  });
}

/** Opens Sign in again over the library from Settings, once the library is there. */
async function cover() {
  await screen.findByRole("heading", { name: "Archives" });
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  const dialog = await screen.findByRole("dialog");
  await within(dialog).findByRole("button", { name: "Log out" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Sign in again" }));
  await screen.findByRole("heading", { name: "Sign in again" });
}

/** Leaves Sign in again, back to the library. */
async function uncover() {
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("heading", { name: "Sign in again" })).toBeNull());
}

beforeEach(() => {
  drop = () => {};
});
afterEach(() => {
  vi.useRealTimers();
  localStorage.clear();
});

test("files dropped while Sign in covers the library are ignored", async () => {
  const calls = launch({ inspect_drop: () => [] });
  render(<App />);
  await cover();

  await act(async () => drop({ type: "drop", paths: ["/Users/me/taxes"] }));

  expect(calls.some((call) => call.command === "inspect_drop")).toBe(false);
  await uncover();
  await act(async () => drop({ type: "drop", paths: ["/Users/me/taxes"] }));
  expect(calls.some((call) => call.command === "inspect_drop")).toBe(true);
});

test("the library's keyboard shortcuts do nothing under Sign in", async () => {
  launch();
  render(<App />);
  await cover();

  fireEvent.keyDown(window, { key: "f", metaKey: true });

  expect(document.activeElement).not.toBe(screen.getByPlaceholderText("Search"));
  await uncover();
  fireEvent.keyDown(window, { key: "f", metaKey: true });
  expect(document.activeElement).toBe(screen.getByPlaceholderText("Search"));
});

test("a dialog the library would open while covered waits and appears once Sign in is left, and the transfer it came from was followed meanwhile", async () => {
  launch();
  render(<App />);
  await cover();

  await act(async () => {
    await emitTransfer({
      id: "d1",
      kind: "download",
      name: "photos.zip",
      step: "done",
      savedTo: "/Users/me/Downloads/photos.zip",
    });
  });

  expect(screen.queryByRole("alertdialog")).toBeNull();
  await uncover();
  const offer = await screen.findByRole("alertdialog");
  expect(within(offer).getByText(/photos/)).toBeTruthy();
});

test("the library does not refresh itself under Sign in, and a refusal it would have met cannot change the stage", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  let wrong = false;
  launch({
    list_archives: () => {
      if (wrong) throw WRONG_WORDS;
      return [];
    },
  });
  render(<App />);
  await cover();
  wrong = true;

  await act(async () => {
    await vi.advanceTimersByTimeAsync(REFRESH_EVERY_MS * 2);
  });

  expect(screen.getByRole("heading", { name: "Sign in again" })).toBeTruthy();
  expect(screen.queryByLabelText("Recovery words")).toBeNull();
});

test("signing in again on a Mac with a storage keeps the library, and the transfers it follows, when the same storage stays open", async () => {
  let account = signedIn({ signInAgain: true });
  const calls = launch({
    account_state: () => account,
    account_sign_in: () => ({ step: "code", server: "https://api.rckeep.com", email: "ana@example.com", purpose: "login", canResend: true }),
    account_submit_code: () => {
      account = signedIn();
      return { step: "done", stage: "ready" };
    },
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Archives" });
  await act(async () => {
    await emitTransfer({ id: "u1", name: "taxes", step: "uploading" });
  });
  const listings = () => calls.filter((call) => call.command === "list_archives").length;
  const before = listings();
  await cover();
  fireEvent.change(screen.getByLabelText("Password"), { target: { value: "a long password here" } });
  fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
  await screen.findByRole("heading", { name: "Check your email" });
  fireEvent.change(screen.getByLabelText("Code"), { target: { value: "12345678" } });
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  await waitFor(() => expect(screen.queryByRole("heading", { name: "Check your email" })).toBeNull());

  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  const dialog = await screen.findByRole("dialog");
  await within(dialog).findByRole("button", { name: "Log out" });
  expect(listings()).toBe(before);
  // The upload is still running: the Log out button still waits for it.
  expect(within(dialog).getByRole("button", { name: "Log out" }).getAttribute("aria-disabled")).toBe("true");
});
