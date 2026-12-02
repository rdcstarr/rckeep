import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, test, vi } from "vitest";
import EntryName from "@/components/EntryName";
import Library from "@/components/Library";
import type { Archive, ContentEntry } from "@/lib/api";
import { mockBackend, type Call } from "@/test/backend";
import { LIBRARY_PROPS } from "@/test/updater";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

const BACKWARDS = "invoice-\u202Efdp.terminal";
const LONG = `${"a".repeat(111)}.terminal`;

const ARCHIVES: Archive[] = [{ name: "photos", kind: "folder", size: 5_000, uploaded: "2026-11-03T00:00:00Z" }];

const TREE: ContentEntry[] = [
  { name: BACKWARDS, kind: "file", size: 12 },
  { name: LONG, kind: "file", size: 12 },
];

/** The commands of one name the app sent. */
function sent(calls: Call[], command: string) {
  return calls.filter((call) => call.command === command);
}

/** Opens the archive named photos and waits for its entries. */
async function browsePhotos() {
  const calls = mockBackend({
    list_archives: () => ARCHIVES,
    list_contents: () => TREE,
    prepare_preview: (args) => ({ ok: true, id: String(args.id), kind: "other", fileName: String(args.path), size: 12 }),
    close_preview: () => null,
  });
  render(<Library {...LIBRARY_PROPS} />);
  fireEvent.doubleClick(await screen.findByRole("option", { name: /photos/ }));
  await screen.findByRole("button", { name: "Back" });
  return calls;
}

beforeEach(() => localStorage.clear());

test("a short name is one element that reads left to right", () => {
  render(<EntryName name="notes.txt" />);

  const name = screen.getByText("notes.txt");
  expect(name.parentElement?.getAttribute("dir")).toBe("ltr");
  expect(name.parentElement?.getAttribute("title")).toBe("notes.txt");
});

test("a row shows the mark in place of a character that reverses the writing", async () => {
  await browsePhotos();

  expect(await screen.findByText("invoice-\uFFFDfdp.terminal")).toBeTruthy();
  expect(screen.queryByText(BACKWARDS)).toBeNull();
  expect(document.body.textContent).not.toContain("\u202E");
  expect(document.querySelector(`[title="invoice-\uFFFDfdp.terminal"]`)).not.toBeNull();
});

test("a very long name keeps its extension in an element of its own", async () => {
  await browsePhotos();

  const tail = await screen.findByText("aaaa.terminal");
  expect(tail.textContent).toBe("aaaa.terminal");
  const container = tail.parentElement as HTMLElement;
  expect(container.getAttribute("title")).toBe(LONG);
  expect(container.firstElementChild?.textContent).toBe("a".repeat(107));
  expect(container.firstElementChild).not.toBe(tail);
});

test("previewing a disguised or long name still asks the backend for the raw name", async () => {
  const calls = await browsePhotos();

  fireEvent.doubleClick(await screen.findByRole("option", { name: /invoice-\uFFFDfdp/ }));
  await waitFor(() => expect(sent(calls, "prepare_preview")).toHaveLength(1));
  expect(sent(calls, "prepare_preview")[0].args).toMatchObject({ name: "photos", path: BACKWARDS });
  expect(await screen.findByRole("dialog", { name: "invoice-\uFFFDfdp.terminal" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

  fireEvent.doubleClick(screen.getByRole("option", { name: new RegExp(`^a{111}`) }));
  await waitFor(() => expect(sent(calls, "prepare_preview")).toHaveLength(2));
  expect(sent(calls, "prepare_preview")[1].args).toMatchObject({ name: "photos", path: LONG });
});
