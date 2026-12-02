import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, expect, test, vi } from "vitest";
import Library from "@/components/Library";
import type { Archive } from "@/lib/api";
import { mockBackend } from "@/test/backend";
import { LIBRARY_PROPS } from "@/test/updater";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

const ARCHIVES: Archive[] = [
  { name: "poze-grecia-2023.zip", kind: "file", size: 4_000, uploaded: "2026-11-02T00:00:00Z" },
  { name: "facturi-2022", kind: "folder", size: 5_000, uploaded: "2026-11-03T00:00:00Z" },
  { name: "Școala-2019", kind: "folder", size: 1_000, uploaded: "2026-11-01T00:00:00Z" },
];

/** The names of the rows, top to bottom. */
function names() {
  return screen.queryAllByRole("option").map((item) => item.querySelector("span[title]")?.textContent);
}

/** Renders the library with its archives and returns the search field. */
async function openLibrary() {
  mockBackend({ list_archives: () => ARCHIVES, list_contents: () => [{ name: "grecia-plaja.png", kind: "file", size: 1 }, { name: "alte", kind: "folder", size: 0 }] });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("facturi-2022");
  return screen.getByRole("searchbox");
}

beforeEach(() => localStorage.clear());

test("typing narrows the list by name, ignoring case and diacritics, and clearing shows everything again", async () => {
  const search = await openLibrary();

  fireEvent.change(search, { target: { value: "GRECIA" } });
  expect(names()).toEqual(["poze-grecia-2023.zip"]);

  fireEvent.change(search, { target: { value: "scoala" } });
  expect(names()).toEqual(["Școala-2019"]);

  fireEvent.click(screen.getByRole("button", { name: "Clear the search" }));
  expect(names()).toHaveLength(3);
  expect((search as HTMLInputElement).value).toBe("");
});

test("the status bar counts the matches against the whole", async () => {
  const search = await openLibrary();
  expect(screen.getByText("3 archives, 10 kB")).toBeTruthy();

  fireEvent.change(search, { target: { value: "2022" } });

  expect(screen.getByText("1 of 3 archives")).toBeTruthy();
});

test("no match says so, and the status bar still counts", async () => {
  const search = await openLibrary();

  fireEvent.change(search, { target: { value: "zzz" } });

  expect(await screen.findByText("No results for “zzz”")).toBeTruthy();
  expect(screen.getByText("0 of 3 archives")).toBeTruthy();
  expect(names()).toEqual([]);
});

test("Cmd+F focuses the field and Escape clears it", async () => {
  const search = await openLibrary();

  fireEvent.keyDown(window, { key: "f", metaKey: true });
  expect(document.activeElement).toBe(search);

  fireEvent.change(search, { target: { value: "grecia" } });
  fireEvent.keyDown(search, { key: "Escape" });
  expect((search as HTMLInputElement).value).toBe("");
  expect(names()).toHaveLength(3);
});

test("inside an archive the search filters the current level, and entering or leaving resets it", async () => {
  const search = await openLibrary();
  fireEvent.change(search, { target: { value: "facturi" } });
  fireEvent.doubleClick(screen.getByRole("option", { name: /facturi-2022/ }));
  await screen.findByRole("button", { name: "Back" });

  expect((screen.getByRole("searchbox") as HTMLInputElement).value).toBe("");
  await screen.findByText("grecia-plaja.png");
  expect(screen.getByText("2 items")).toBeTruthy();

  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "plaja" } });
  expect(names()).toEqual(["grecia-plaja.png"]);
  expect(screen.getByText("1 of 2 items")).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Back" }));
  await screen.findByText("Școala-2019");
  expect((screen.getByRole("searchbox") as HTMLInputElement).value).toBe("");
});

test("the list header is Finder's: three sorting buttons, a plain Kind column and aria-sort on the sorted one", async () => {
  await openLibrary();
  const header = screen.getAllByRole("columnheader");

  expect(header.map((cell) => cell.textContent)).toEqual(["Name", "Added", "Size", "Kind"]);
  expect(within(header[1]).getByRole("button", { name: "Added" })).toBeTruthy();
  expect(within(header[3]).queryByRole("button")).toBeNull();
  expect(header.map((cell) => cell.getAttribute("aria-sort"))).toEqual(["none", "descending", "none", "none"]);
});

test("each row shows its Finder date and kind", async () => {
  await openLibrary();
  const row = screen.getByRole("option", { name: /poze-grecia-2023\.zip/ });

  expect(within(row).getByText("ZIP archive")).toBeTruthy();
  expect(within(row).getByText(/Nov 2, 2026 at/)).toBeTruthy();
  expect(within(screen.getByRole("option", { name: /facturi-2022/ })).getByText("Folder")).toBeTruthy();
});

test("an empty library still shows its status bar", async () => {
  mockBackend({ list_archives: () => [] });
  render(<Library {...LIBRARY_PROPS} />);

  await waitFor(() => expect(screen.getByText(/^0 archives, 0 /)).toBeTruthy());
});
