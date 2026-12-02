import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import Library from "@/components/Library";
import { REFRESH_EVERY_MS, REFRESH_MIN_GAP_MS } from "@/hooks/useListRefresh";
import type { Archive } from "@/lib/api";
import { mockBackend, type Call } from "@/test/backend";
import { LIBRARY_PROPS } from "@/test/updater";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

const A: Archive = { name: "alpha", kind: "folder", size: 100, uploaded: "2026-11-03T00:00:00Z" };
const B: Archive = { name: "bravo", kind: "folder", size: 200, uploaded: "2026-11-02T00:00:00Z" };
const C: Archive = { name: "charlie", kind: "file", size: 300, uploaded: "2026-11-04T00:00:00Z" };

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  vi.useRealTimers();
  // Back to the page's own visibility.
  delete (document as unknown as Record<string, unknown>).visibilityState;
});

/** Lets pending promises and timers up to `ms` run. */
async function advance(ms = 0) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

/** How many listings reached the storage. */
function listings(calls: Call[]) {
  return calls.filter((call) => call.command === "list_archives").length;
}

/** Pretends the page is shown or hidden. */
function setVisibility(state: "visible" | "hidden") {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
}

/** Renders the library over a listing that tests can change. */
async function open(initial: Archive[] = [A, B], extra: Parameters<typeof mockBackend>[0] = {}) {
  const state = { archives: initial };
  const calls = mockBackend({ list_archives: () => state.archives, list_contents: () => [], check_name: () => ({ valid: true, exists: false, takenBy: null, replaceable: false }), ...extra });
  render(<Library {...LIBRARY_PROPS} />);
  await advance(10);
  return { state, calls };
}

/** The names of the rows, top to bottom. */
function names() {
  return screen.queryAllByRole("option").map((item) => item.querySelector("span[title]")?.textContent);
}

test("the list refreshes every 30 seconds and shows what another Mac added", async () => {
  const { state, calls } = await open();
  expect(listings(calls)).toBe(1);

  state.archives = [A, B, C];
  await advance(REFRESH_EVERY_MS - 100);
  expect(listings(calls)).toBe(1);
  await advance(200);

  expect(listings(calls)).toBe(2);
  expect(names()).toContain("charlie");
});

test("coming back to the window refreshes at once, and a tick right after does not double it", async () => {
  const { state, calls } = await open();
  await advance(REFRESH_EVERY_MS - 500);

  state.archives = [A];
  fireEvent.focus(window);
  await advance(10);
  expect(listings(calls)).toBe(2);
  expect(names()).toEqual(["alpha"]);

  await advance(600);
  expect(listings(calls)).toBe(2);
  await advance(REFRESH_EVERY_MS);
  expect(listings(calls)).toBe(3);
});

test("two focus events together make one refresh", async () => {
  const { calls } = await open();
  await advance(REFRESH_MIN_GAP_MS + 100);

  fireEvent.focus(window);
  document.dispatchEvent(new Event("visibilitychange"));
  await advance(10);

  expect(listings(calls)).toBe(2);
});

test("a hidden window is never refreshed, and showing it again refreshes at once", async () => {
  const { state, calls } = await open();
  setVisibility("hidden");

  await advance(REFRESH_EVERY_MS * 3);
  expect(listings(calls)).toBe(1);

  state.archives = [C];
  setVisibility("visible");
  document.dispatchEvent(new Event("visibilitychange"));
  await advance(10);
  expect(listings(calls)).toBe(2);
  expect(names()).toEqual(["charlie"]);
});

test("a refresh keeps the selection of an archive that is still there and drops the one that vanished", async () => {
  const { state } = await open([A, B, C]);
  const toolbarDelete = screen.getByRole("button", { name: "Delete" }) as HTMLButtonElement;
  fireEvent.click(screen.getByRole("option", { name: /bravo/ }));
  expect(toolbarDelete.disabled).toBe(false);

  state.archives = [A, B, { ...C, size: 999 }];
  await advance(REFRESH_EVERY_MS + 100);
  expect(screen.getByRole("option", { name: /bravo/ }).getAttribute("aria-selected")).toBe("true");
  expect(toolbarDelete.disabled).toBe(false);

  state.archives = [A, C];
  await advance(REFRESH_EVERY_MS);
  expect(names()).not.toContain("bravo");
  expect(toolbarDelete.disabled).toBe(true);
});

test("the search text and the sort survive a refresh, and nothing flashes", async () => {
  const { state } = await open([A, B, C]);
  fireEvent.click(screen.getByRole("button", { name: "Size" }));
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "r" } });
  expect(names()).toEqual(["bravo", "charlie"]);

  state.archives = [A, B, C, { name: "delta-r", kind: "folder", size: 50, uploaded: "2026-11-05T00:00:00Z" }];
  await advance(REFRESH_EVERY_MS + 100);

  expect((screen.getByRole("searchbox") as HTMLInputElement).value).toBe("r");
  expect(names()).toEqual(["delta-r", "bravo", "charlie"]);
  expect(screen.queryByRole("status", { name: /./ })).toBeNull();
  expect(screen.getByRole("columnheader", { name: "Size" }).getAttribute("aria-sort")).toBe("ascending");
});

test("an unreachable storage during a background refresh changes nothing on screen", async () => {
  let fail = false;
  const { calls } = await open([A, B], {
    list_archives: () => {
      if (fail) throw "unreachable";
      return [A, B];
    },
  });
  fail = true;

  await advance(REFRESH_EVERY_MS + 100);

  expect(listings(calls)).toBe(2);
  expect(names()).toEqual(["alpha", "bravo"]);
  expect(screen.queryByText("The storage cannot be reached")).toBeNull();
});

test("a foreground load that cannot reach the storage still shows the unavailable view", async () => {
  mockBackend({
    list_archives: () => {
      throw "unreachable";
    },
  });
  render(<Library {...LIBRARY_PROPS} />);
  await advance(10);

  expect(screen.getByText("The storage cannot be reached")).toBeTruthy();
});

test("a listing still in flight is never overlapped by another", async () => {
  let release: (archives: Archive[]) => void = () => {};
  let count = 0;
  const { calls } = await open([A], {
    list_archives: () => {
      count += 1;
      if (count === 1) return [A];
      return new Promise((resolve) => (release = resolve));
    },
  });

  await advance(REFRESH_EVERY_MS + 100);
  expect(listings(calls)).toBe(2);
  await advance(REFRESH_EVERY_MS * 3);
  expect(listings(calls)).toBe(2);

  await act(async () => release([A, B]));
  await advance(10);
  expect(names()).toEqual(["alpha", "bravo"]);
  await advance(REFRESH_EVERY_MS);
  expect(listings(calls)).toBe(3);
});

test("no refresh while an inline rename field is open", async () => {
  const { calls } = await open();
  fireEvent.contextMenu(screen.getByRole("option", { name: /alpha/ }));
  await advance(50);
  fireEvent.click(screen.getByRole("menuitem", { name: "Rename…" }));
  await advance(50);
  expect(screen.getByRole("textbox", { name: "Rename…" })).toBeTruthy();

  await advance(REFRESH_EVERY_MS * 2);

  expect(listings(calls)).toBe(1);
  fireEvent.keyDown(screen.getByRole("textbox", { name: "Rename…" }), { key: "Escape" });
  await advance(REFRESH_EVERY_MS);
  expect(listings(calls)).toBe(2);
});

test("no refresh while a dialog or alert is open, and refreshing resumes once it closes", async () => {
  const { calls } = await open();
  fireEvent.click(screen.getByRole("option", { name: /alpha/ }));
  fireEvent.click(screen.getByRole("button", { name: "Delete" }));
  await advance(50);
  const alert = screen.getByRole("alertdialog");

  await advance(REFRESH_EVERY_MS * 2);
  expect(listings(calls)).toBe(1);

  fireEvent.click(within(alert).getByRole("button", { name: "Cancel" }));
  await advance(REFRESH_EVERY_MS);
  expect(listings(calls)).toBe(2);
});

test("inside an archive the list is not polled", async () => {
  const { calls } = await open();
  fireEvent.doubleClick(screen.getByRole("option", { name: /alpha/ }));
  await advance(50);
  expect(screen.getByRole("button", { name: "Back" })).toBeTruthy();

  await advance(REFRESH_EVERY_MS * 3);
  fireEvent.focus(window);
  await advance(10);

  expect(listings(calls)).toBe(1);
  expect(calls.filter((call) => call.command === "list_contents")).toHaveLength(1);
});
