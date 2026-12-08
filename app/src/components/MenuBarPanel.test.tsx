import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { expect, test } from "vitest";
import MenuBarPanel from "@/components/MenuBarPanel";
import { TRANSFERS_CLEARED_EVENT, UNREACHABLE, type Archive, type TransferProgress } from "@/lib/api";
import { mockBackend, type Handlers } from "@/test/backend";
import { approvalRequest, progress } from "@/test/panel";

const ARCHIVES: Archive[] = [
  { name: "taxes-2024", kind: "folder", size: 3_100_000_000, uploaded: "2026-11-20T09:14:00Z" },
  { name: "holiday.zip", kind: "file", size: 12_400_000_000, uploaded: "2026-12-02T18:40:00Z" },
];

/** Opens the panel on a Mac whose backend answers `handlers`, with an empty list and the two archives unless a test says otherwise. */
function openPanel(handlers: Handlers = {}) {
  return mockBackend({
    transfers: () => [],
    list_archives: () => ARCHIVES,
    account_approvals: () => [],
    quitting: () => null,
    open_main_window: () => null,
    hide_panel: () => null,
    ...handlers,
  });
}

/** A running upload, 1.2 GB of 4.8 GB sent, with 56 minutes left. */
const running = (overrides: Partial<TransferProgress> = {}) => progress({ id: "u1", bytes: 1_200_000_000, totalBytes: 4_800_000_000, etaSeconds: 3360, seq: 1, ...overrides });

test("opened during an upload: the headline names its step and time left, and its row is listed at once", async () => {
  openPanel({ transfers: () => [running(), progress({ id: "u2", name: "poze", step: "queued", seq: 2 }), progress({ id: "u3", name: "facturi", step: "queued", seq: 3 })] });
  render(<MenuBarPanel />);

  expect(await screen.findByRole("heading", { name: "Uploading — 56 min left" })).toBeTruthy();
  expect(screen.getByText("2 more waiting")).toBeTruthy();
  expect(screen.getByText("1.2 GB of 4.8 GB — 56 min left")).toBeTruthy();
  expect(screen.getAllByRole("listitem")).toHaveLength(3);
});

test("opened while a transfer is being cancelled: the headline says Cancelling with no time left", async () => {
  openPanel({ transfers: () => [running({ cancelling: true })] });
  render(<MenuBarPanel />);

  expect(await screen.findByRole("heading", { name: "Cancelling…" })).toBeTruthy();
});

test("running transfers come first, then waiting ones, then finished ones, the latest first", async () => {
  openPanel({
    transfers: () => [
      progress({ id: "old", name: "old-done", step: "done", finishedAt: 100, seq: 1 }),
      progress({ id: "wait", name: "waiting", step: "queued", seq: 2 }),
      progress({ id: "new", name: "new-done", step: "done", finishedAt: 200, seq: 3 }),
      running({ name: "running", seq: 4 }),
    ],
  });
  render(<MenuBarPanel />);

  await screen.findAllByRole("listitem");
  const names = screen.getAllByRole("listitem").map((item) => item.querySelector("span[title]")?.textContent);
  expect(names).toEqual(["running", "waiting", "new-done", "old-done"]);
});

test("a transfer that finished while nobody looked says so, with when", async () => {
  openPanel({ transfers: () => [progress({ id: "u1", step: "done", finishedAt: Math.floor(Date.now() / 1000) - 5, seq: 4 })] });
  render(<MenuBarPanel />);

  expect(await screen.findByRole("heading", { name: "Uploaded and verified" })).toBeTruthy();
  expect(screen.getByText(/^Today at/)).toBeTruthy();
  expect(within(screen.getByRole("list")).getByText("Uploaded and verified")).toBeTruthy();
});

test("a failed upload leads, says the original is untouched, and its row shows why", async () => {
  openPanel({ transfers: () => [progress({ id: "u1", step: "failed", error: "Storage answered 503.", finishedAt: 10, seq: 2 })] });
  render(<MenuBarPanel />);

  expect(await screen.findByRole("heading", { name: "An upload failed" })).toBeTruthy();
  expect(screen.getByText("The original on this Mac is untouched.")).toBeTruthy();
  expect(screen.getByText("Failed: Storage answered 503.")).toBeTruthy();
});

test("clearing the list removes the finished transfers and keeps the running ones", async () => {
  const calls = openPanel({
    transfers: () => [running({ name: "running", seq: 3 }), progress({ id: "done", name: "finished", step: "done", finishedAt: 10, seq: 2 })],
    clear_finished_transfers: () => {
      void emit(TRANSFERS_CLEARED_EVENT, { seq: 3 });
      return null;
    },
  });
  render(<MenuBarPanel />);
  await screen.findByText("finished");

  fireEvent.click(screen.getByRole("button", { name: "Clear list" }));

  await waitFor(() => expect(screen.queryByText("finished")).toBeNull());
  expect(screen.getByText("running")).toBeTruthy();
  expect(calls.some((call) => call.command === "clear_finished_transfers")).toBe(true);
  expect(screen.queryByRole("button", { name: "Clear list" })).toBeNull();
});

test("the stop button cancels the running transfer as the window does", async () => {
  const calls = openPanel({ transfers: () => [running({ id: "abc" })], cancel_transfer: () => null });
  render(<MenuBarPanel />);

  fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));

  expect(calls.find((call) => call.command === "cancel_transfer")?.args).toEqual({ id: "abc" });
});

test("many transfers keep the panel at its height and scroll inside it", async () => {
  openPanel({ transfers: () => Array.from({ length: 30 }, (_, index) => running({ id: `t${index}`, name: `archive-${index}`, seq: index + 1 })) });
  render(<MenuBarPanel />);

  const list = await screen.findByRole("list");
  expect(list.className).toContain("overflow-y-auto");
  expect(screen.getByRole("main").style.maxHeight).toBe("480px");
});

test("a long archive name stays on one line and carries its full name", async () => {
  const name = "contracte-si-acte-scanate-pentru-contabilitate-exercitiul-financiar-2024-versiunea-finala";
  openPanel({ transfers: () => [running({ name })] });
  render(<MenuBarPanel />);

  const shown = await screen.findByTitle(name);
  expect(shown.className).toContain("truncate");
});

test("a quiet day sums up the archive with the newest one and its date", async () => {
  openPanel();
  render(<MenuBarPanel />);

  expect(await screen.findByRole("heading", { name: "Nothing running" })).toBeTruthy();
  expect(await screen.findByText("2 archives, 15.5 GB")).toBeTruthy();
  expect(screen.getByText("Newest: holiday.zip,")).toBeTruthy();
  expect(screen.getByText(/Dec 2, 2026/)).toBeTruthy();
});

test("the summary is not shown while a transfer is listed", async () => {
  openPanel({ transfers: () => [running()] });
  render(<MenuBarPanel />);

  await screen.findByRole("list");
  expect(screen.queryByText("2 archives, 15.5 GB")).toBeNull();
});

test("an empty archive says there are none yet and never a zero", async () => {
  openPanel({ list_archives: () => [] });
  render(<MenuBarPanel />);

  expect(await screen.findByRole("heading", { name: "No archives yet" })).toBeTruthy();
  expect(screen.getByText("Open Rckeep and drag a file or folder in.")).toBeTruthy();
  expect(screen.queryByText(/0 archives/)).toBeNull();
});

test("while the storage has not answered, the summary keeps its place, marked as reading", async () => {
  openPanel({ list_archives: () => new Promise(() => {}) });
  render(<MenuBarPanel />);

  expect(await screen.findByText("Reading the archive…")).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Nothing running" })).toBeTruthy();
});

test("the storage out of reach is the headline, and Try again reads it once more", async () => {
  let reads = 0;
  openPanel({
    list_archives: () => {
      reads += 1;
      throw UNREACHABLE;
    },
  });
  render(<MenuBarPanel />);

  expect(await screen.findByRole("heading", { name: "The storage cannot be reached" })).toBeTruthy();
  expect(reads).toBe(1);
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));

  await waitFor(() => expect(reads).toBe(2));
  expect(screen.queryByText("Reading the archive…")).toBeNull();
});

test("the listing is read once when the panel opens, never on a timer", async () => {
  const calls = openPanel();
  render(<MenuBarPanel />);
  await screen.findByText("2 archives, 15.5 GB");

  await act(() => new Promise((resolve) => setTimeout(resolve, 50)));

  expect(calls.filter((call) => call.command === "list_archives")).toHaveLength(1);
});

test("verifying says the stored copy is being checked and shows no percent", async () => {
  openPanel({ transfers: () => [running({ step: "verifying", etaSeconds: null })] });
  render(<MenuBarPanel />);

  expect(await screen.findByRole("heading", { name: "Verifying the stored copy" })).toBeTruthy();
  expect(screen.getByText("Not finished until this check ends.")).toBeTruthy();
  expect(screen.queryByText(/%/)).toBeNull();
});

test("a new Mac that waits leads over a running upload, which stays listed, and its button opens the window", async () => {
  const calls = openPanel({ transfers: () => [running({ name: "taxes-upload" })], account_approvals: () => [approvalRequest()] });
  render(<MenuBarPanel />);

  expect(await screen.findByRole("heading", { name: "A new Mac wants to sign in" })).toBeTruthy();
  expect(screen.getByText("It calls itself “Ana's MacBook Air”")).toBeTruthy();
  expect(screen.getByText(/^Today at/)).toBeTruthy();
  expect(screen.getByText("taxes-upload")).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Review…" }));

  expect(calls.some((call) => call.command === "open_main_window")).toBe(true);
});

test("a new Mac that gives no name is described as the approval dialog does", async () => {
  openPanel({ account_approvals: () => [approvalRequest({ name: "" })] });
  render(<MenuBarPanel />);

  expect(await screen.findByText("It gives no name that can be shown.")).toBeTruthy();
});

test("quitting shows only that Rckeep is closing: no rows, no summary, no buttons", async () => {
  openPanel({ quitting: () => "cleaning", transfers: () => [running()] });
  render(<MenuBarPanel />);

  expect(await screen.findByRole("heading", { name: "Rckeep is closing" })).toBeTruthy();
  expect(screen.getByText("Removing what the stopped transfers stored. Rckeep closes by itself.")).toBeTruthy();
  expect(screen.queryByRole("list")).toBeNull();
  expect(screen.queryByRole("button")).toBeNull();
  expect(screen.queryByText(/archives/)).toBeNull();
});

test("quitting during a rename says not to shut the Mac down", async () => {
  openPanel({ quitting: () => "finishingRename" });
  render(<MenuBarPanel />);

  expect(await screen.findByText("Finishing a rename safely. Don't shut down the Mac until Rckeep closes.")).toBeTruthy();
  expect(screen.queryByRole("button")).toBeNull();
});

test("Open Rckeep opens the window, and Esc hides the panel", async () => {
  const calls = openPanel();
  render(<MenuBarPanel />);

  fireEvent.click(await screen.findByRole("button", { name: "Open Rckeep" }));
  fireEvent.keyDown(window, { key: "Escape" });

  expect(calls.some((call) => call.command === "open_main_window")).toBe(true);
  expect(calls.some((call) => call.command === "hide_panel")).toBe(true);
});
