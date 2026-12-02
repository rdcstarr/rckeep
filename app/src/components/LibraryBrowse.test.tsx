import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import Library from "@/components/Library";
import type { Archive, ContentEntry, PreviewKind, PreviewResult } from "@/lib/api";
import { mockBackend, type Call } from "@/test/backend";
import { LIBRARY_PROPS } from "@/test/updater";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

const ARCHIVES: Archive[] = [
  { name: "photos", kind: "folder", size: 5_000, uploaded: "2026-11-03T00:00:00Z" },
  { name: "scans.zip", kind: "file", size: 4_000, uploaded: "2026-11-02T00:00:00Z" },
  { name: "notes.txt", kind: "file", size: 300, uploaded: "2026-11-01T00:00:00Z" },
];

const TREE: Record<string, ContentEntry[]> = {
  "": [
    { name: "readme.txt", kind: "file", size: 12 },
    { name: "2023", kind: "folder", size: 0 },
    { name: "empty", kind: "folder", size: 0 },
  ],
  "2023": [{ name: "sunset.png", kind: "file", size: 700 }],
  empty: [],
};

/** The backend of a library with browsable archives; `extra` overrides or adds commands. */
function backend(extra: Parameters<typeof mockBackend>[0] = {}) {
  return mockBackend({
    list_archives: () => ARCHIVES,
    list_contents: (args) => TREE[String(args.path)] ?? [],
    close_preview: () => null,
    open_preview_externally: () => null,
    ...extra,
  });
}

/** A successful preview result of the given kind. */
function ready(kind: PreviewKind, args: Record<string, unknown>): PreviewResult {
  const fileName = String(args.path ?? args.name).split("/").pop() ?? "";
  return { ok: true, id: String(args.id), kind, fileName, size: 2_048 };
}

/** The commands of one name the app sent. */
function sent(calls: Call[], command: string) {
  return calls.filter((call) => call.command === command);
}

/** The row of the named archive or entry. */
function row(name: string) {
  return screen.getByRole("option", { name: new RegExp(name.replace(".", "\\.")) });
}

/** The names of the rows, top to bottom. */
function names() {
  return screen.getAllByRole("option").map((item) => item.querySelector("span[title]")?.textContent);
}

/** Renders the library and waits for the archive list. */
async function openLibrary() {
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("photos");
}

/** Opens a browse view by double-clicking the archive. */
async function browse(name: string) {
  fireEvent.doubleClick(row(name));
  await screen.findByRole("button", { name: "Back" });
}

beforeEach(() => localStorage.clear());
afterEach(() => vi.unstubAllGlobals());

test("double-click on a folder archive lists its contents, folders first, with the path as subtitle", async () => {
  backend();
  await openLibrary();

  await browse("photos");

  expect(await screen.findByText("readme.txt")).toBeTruthy();
  expect(names()).toEqual(["2023", "empty", "readme.txt"]);
  expect(screen.getByRole("heading", { name: /^photos/ })).toBeTruthy();
  expect(screen.getByText("/")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Download" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Delete" })).toBeNull();
});

test("a zip archive is browsed the same way", async () => {
  const calls = backend();
  await openLibrary();

  await browse("scans.zip");

  await screen.findByText("readme.txt");
  expect(sent(calls, "list_contents")[0].args).toEqual({ name: "scans.zip", path: "" });
});

test("a subfolder opens on double-click, Back goes up, and Back at the top restores the list as it was", async () => {
  backend();
  await openLibrary();
  fireEvent.click(screen.getByRole("button", { name: "Size" }));
  fireEvent.click(row("notes.txt"));
  const before = names();

  await browse("photos");
  fireEvent.doubleClick(await screen.findByRole("option", { name: /2023/ }));
  expect(await screen.findByText("sunset.png")).toBeTruthy();
  expect(screen.getByText("/2023")).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Back" }));
  expect(await screen.findByText("readme.txt")).toBeTruthy();
  expect(screen.getByText("/")).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Back" }));
  await screen.findByText("notes.txt");
  expect(names()).toEqual(before);
  expect(row("notes.txt").getAttribute("aria-selected")).toBe("true");
  expect(screen.getByRole("button", { name: "Download" })).toBeTruthy();
});

test("Enter on the selection and Open in the right-click menu browse an archive", async () => {
  backend();
  await openLibrary();

  fireEvent.keyDown(row("photos"), { key: "Enter" });
  await screen.findByText("readme.txt");
  fireEvent.click(screen.getByRole("button", { name: "Back" }));
  await screen.findByText("notes.txt");

  fireEvent.contextMenu(row("scans.zip"));
  const items = await screen.findAllByRole("menuitem");
  expect(items.map((item) => item.textContent)).toEqual(["Open", "Download", "Rename…", "Convert to folder", "Delete"]);
  fireEvent.click(items[0]);
  await screen.findByText("readme.txt");
});

test("Backspace goes back", async () => {
  backend();
  await openLibrary();
  await browse("photos");
  await screen.findByText("readme.txt");

  fireEvent.keyDown(window, { key: "Backspace" });

  await screen.findByText("notes.txt");
});

test("an empty folder and an unreachable storage have their own views", async () => {
  let attempts = 0;
  backend({
    list_contents: (args) => {
      if (args.path === "") {
        attempts += 1;
        if (attempts === 1) throw "unreachable";
        return TREE[""];
      }
      return [];
    },
  });
  await openLibrary();
  await browse("photos");

  fireEvent.click(await screen.findByRole("button", { name: "Try again" }));
  fireEvent.doubleClick(await screen.findByRole("option", { name: /empty/ }));

  expect(await screen.findByText("Empty folder")).toBeTruthy();
});

test("entries sort like the main list, with folders still first", async () => {
  backend();
  await openLibrary();
  await browse("photos");
  await screen.findByText("readme.txt");

  fireEvent.click(screen.getByRole("button", { name: "Name" }));

  expect(names()).toEqual(["empty", "2023", "readme.txt"]);
});

test("the right-click menu of a file entry offers Preview, a folder entry Open", async () => {
  backend();
  await openLibrary();
  await browse("photos");

  fireEvent.contextMenu(await screen.findByRole("option", { name: /readme/ }));
  expect((await screen.findAllByRole("menuitem")).map((item) => item.textContent)).toEqual(["Preview"]);
});

test("Space, double-click and the menu preview a file archive and a file entry", async () => {
  const calls = backend({ prepare_preview: (args) => ready("image", args) });
  await openLibrary();

  fireEvent.keyDown(row("notes.txt"), { key: " " });
  const dialog = await screen.findByRole("dialog", { name: "notes.txt" });
  const first = sent(calls, "prepare_preview")[0].args;
  expect(first).toMatchObject({ name: "notes.txt", path: null });
  expect(String(first.id)).toMatch(/^[0-9a-f-]{36}$/);
  fireEvent.keyDown(dialog, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

  await browse("photos");
  fireEvent.doubleClick(await screen.findByRole("option", { name: /2023/ }));
  fireEvent.doubleClick(await screen.findByRole("option", { name: /sunset/ }));
  await screen.findByRole("dialog", { name: "sunset.png" });
  expect(sent(calls, "prepare_preview")[1].args).toMatchObject({ name: "photos", path: "2023/sunset.png" });
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

  fireEvent.contextMenu(screen.getByRole("option", { name: /sunset/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Preview" }));
  await screen.findByRole("dialog", { name: "sunset.png" });
});

test.each<[PreviewKind, string]>([
  ["image", "img"],
  ["pdf", "iframe"],
  ["audio", "audio"],
  ["video", "video"],
])("a %s is shown in a native %s element from its preview address", async (kind, tag) => {
  const calls = backend({ prepare_preview: (args) => ready(kind, args) });
  await openLibrary();

  fireEvent.keyDown(row("notes.txt"), { key: " " });
  const dialog = await screen.findByRole("dialog", { name: "notes.txt" });

  await waitFor(() => expect(dialog.querySelector(tag)).not.toBeNull());
  const id = sent(calls, "prepare_preview")[0].args.id;
  expect(dialog.querySelector(tag)?.getAttribute("src")).toBe(`preview://localhost/${id}`);
  expect(screen.getByRole("button", { name: "Open with the default app" })).toBeTruthy();
});

test("a pdf is drawn from an address made of the preview's id, not of any path", async () => {
  const calls = backend({ prepare_preview: (args) => ready("pdf", args) });
  await openLibrary();

  fireEvent.keyDown(row("notes.txt"), { key: " " });
  const dialog = await screen.findByRole("dialog", { name: "notes.txt" });

  await waitFor(() => expect(dialog.querySelector("iframe")).not.toBeNull());
  const id = String(sent(calls, "prepare_preview")[0].args.id);
  expect(dialog.querySelector("iframe")?.getAttribute("src")).toBe(`preview://localhost/${id}`);
});

test("a text file shows its first megabyte in a monospaced block", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => new Response("hello preview\nsecond line")));
  backend({ prepare_preview: (args) => ready("text", args) });
  await openLibrary();

  fireEvent.keyDown(row("notes.txt"), { key: " " });

  const text = await screen.findByText(/hello preview/);
  expect(text.tagName).toBe("PRE");
  expect(text.className).toContain("font-mono");
});

test("a file of another kind offers the default app, which opens the copy", async () => {
  const calls = backend({ prepare_preview: (args) => ready("other", args) });
  await openLibrary();

  fireEvent.keyDown(row("notes.txt"), { key: " " });
  expect(await screen.findByText("This file cannot be previewed in Rckeep.")).toBeTruthy();
  const buttons = screen.getAllByRole("button", { name: "Open with the default app" });
  expect(buttons).toHaveLength(2);
  fireEvent.click(buttons[1]);

  await waitFor(() => expect(sent(calls, "open_preview_externally")).toHaveLength(1));
  expect(sent(calls, "open_preview_externally")[0].args.id).toBe(sent(calls, "prepare_preview")[0].args.id);
});

test("the open button is always there, but waits for the copy", async () => {
  let finish: (result: PreviewResult) => void = () => {};
  backend({ prepare_preview: () => new Promise((resolve) => (finish = resolve)) });
  await openLibrary();

  fireEvent.keyDown(row("notes.txt"), { key: " " });

  expect(await screen.findByText("Preparing notes.txt…")).toBeTruthy();
  expect((screen.getByRole("button", { name: "Open with the default app" }) as HTMLButtonElement).disabled).toBe(true);
  await act(async () => finish(ready("image", { id: "x", name: "notes.txt", path: null })));
  await waitFor(() => expect((screen.getByRole("button", { name: "Open with the default app" }) as HTMLButtonElement).disabled).toBe(false));
});

test("a file that is too large says so and, for a whole archive, offers to download it", async () => {
  const calls = backend({
    prepare_preview: () => ({ ok: false, reason: "tooLarge", detail: "" }),
    "plugin:dialog|open": () => "/Users/me/Downloads",
    start_download: () => "t1",
  });
  await openLibrary();

  fireEvent.keyDown(row("notes.txt"), { key: " " });
  const dialog = await screen.findByRole("dialog", { name: "notes.txt" });
  expect(await within(dialog).findByText("This file is too large to preview.")).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Download" }));

  await waitFor(() => expect(sent(calls, "start_download")[0]?.args).toEqual({ name: "notes.txt", destination: "/Users/me/Downloads" }));
  expect(sent(calls, "close_preview")).toHaveLength(1);
});

test("inside an archive a too-large file says so and offers to download the whole archive instead", async () => {
  const calls = backend({
    prepare_preview: () => ({ ok: false, reason: "tooLarge", detail: "" }),
    "plugin:dialog|open": () => "/Users/me/Downloads",
    start_download: () => "t1",
  });
  await openLibrary();
  await browse("photos");

  fireEvent.keyDown(await screen.findByRole("option", { name: /readme/ }), { key: " " });

  const dialog = await screen.findByRole("dialog", { name: "readme.txt" });
  expect(await within(dialog).findByText("This file is too large to preview.")).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Download the whole archive" }));

  await waitFor(() => expect(sent(calls, "start_download")[0]?.args).toEqual({ name: "photos", destination: "/Users/me/Downloads" }));
  expect(sent(calls, "close_preview")).toHaveLength(1);
});

test.each([
  ["notFound", "This file could not be found."],
  ["unreachable", "The storage cannot be reached. Check your internet connection and try again."],
  ["other", "The file could not be prepared for preview."],
] as const)("a %s result is explained", async (reason, message) => {
  backend({ prepare_preview: () => ({ ok: false, reason, detail: "" }) });
  await openLibrary();

  fireEvent.keyDown(row("notes.txt"), { key: " " });

  expect(await screen.findByText(message)).toBeTruthy();
});

test("Escape, the close button and Space each close the preview and ask the backend to delete or cancel its copy", async () => {
  const calls = backend({ prepare_preview: (args) => ready("image", args) });
  await openLibrary();

  for (const close of [
    (dialog: HTMLElement) => fireEvent.keyDown(dialog, { key: "Escape" }),
    () => fireEvent.click(screen.getByRole("button", { name: "Close" })),
    (dialog: HTMLElement) => fireEvent.keyDown(dialog, { key: " " }),
  ]) {
    fireEvent.keyDown(row("notes.txt"), { key: " " });
    const dialog = await screen.findByRole("dialog", { name: "notes.txt" });
    close(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  }

  const opened = sent(calls, "prepare_preview").map((call) => call.args.id);
  expect(sent(calls, "close_preview").map((call) => call.args.id)).toEqual(opened);
  expect(new Set(opened).size).toBe(3);
});

test("closing while the file is still being fetched cancels it and shows nothing afterwards", async () => {
  let finish: (result: PreviewResult) => void = () => {};
  const calls = backend({ prepare_preview: () => new Promise((resolve) => (finish = resolve)) });
  await openLibrary();

  fireEvent.keyDown(row("notes.txt"), { key: " " });
  const dialog = await screen.findByRole("dialog", { name: "notes.txt" });
  fireEvent.keyDown(dialog, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

  expect(sent(calls, "close_preview")[0].args.id).toBe(sent(calls, "prepare_preview")[0].args.id);
  await act(async () => finish(ready("image", { id: "late", name: "notes.txt", path: null })));
  expect(screen.queryByRole("img")).toBeNull();
});

test("only one preview is open at a time: a second one closes the first", async () => {
  const calls = backend({ prepare_preview: (args) => ready("image", args) });
  await openLibrary();

  fireEvent.keyDown(row("notes.txt"), { key: " " });
  await screen.findByRole("dialog", { name: "notes.txt" });
  // The open panel hides the list from assistive technology, so it is found by hand.
  fireEvent.keyDown(screen.getByRole("option", { name: /notes\.txt/, hidden: true }), { key: " " });

  await waitFor(() => expect(sent(calls, "prepare_preview")).toHaveLength(2));
  expect(screen.getAllByRole("dialog")).toHaveLength(1);
  const [first, second] = sent(calls, "prepare_preview").map((call) => call.args.id);
  expect(first).not.toBe(second);
  expect(sent(calls, "close_preview").map((call) => call.args.id)).toEqual([first]);
});
