import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, expect, test, vi } from "vitest";
import Library from "@/components/Library";
import { RENAME_DEBOUNCE_MS } from "@/components/RenameField";
import type { Archive } from "@/lib/api";
import { emitTransfer, mockBackend, type Call } from "@/test/backend";
import { LIBRARY_PROPS } from "@/test/updater";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

const FOLDER: Archive = { name: "facturi-2022", kind: "folder", size: 5_000, uploaded: "2026-11-03T00:00:00Z" };
const ZIP: Archive = { name: "poze-2019.zip", kind: "file", size: 4_000, uploaded: "2026-11-02T00:00:00Z" };
const FILE: Archive = { name: "notite.txt", kind: "file", size: 300, uploaded: "2026-11-01T00:00:00Z" };

/** A library of the three kinds with a name check that follows the rule and treats "taken" as existing. */
function backend(extra: Parameters<typeof mockBackend>[0] = {}) {
  return mockBackend({
    list_archives: () => [FOLDER, ZIP, FILE],
    check_name: (args) => ({ valid: /^[a-z0-9]+(-[a-z0-9]+)*(\.zip)?$/.test(String(args.name)), exists: args.name === "taken", takenBy: args.name === "taken" ? "taken" : null, replaceable: args.name === "taken" }),
    start_rename: () => "r1",
    start_convert: () => "c1",
    ...extra,
  });
}

/** The commands of one name the app sent. */
function sent(calls: Call[], command: string) {
  return calls.filter((call) => call.command === command);
}

/** Opens the right-click menu of an archive and returns its items' texts. */
async function menuOf(name: string) {
  fireEvent.contextMenu(screen.getByRole("option", { name: new RegExp(name.replace(".", "\\.")) }));
  return (await screen.findAllByRole("menuitem")).map((item) => item.textContent);
}

/** Starts the inline rename of an archive through its menu and returns the field. */
async function startRename(name: string) {
  await menuOf(name);
  fireEvent.click(screen.getByRole("menuitem", { name: "Rename…" }));
  return (await screen.findByRole("textbox", { name: "Rename…" })) as HTMLInputElement;
}

/** Waits for the name check of a typed value to settle. */
const settle = () => new Promise((resolve) => setTimeout(resolve, RENAME_DEBOUNCE_MS + 150));

beforeEach(() => localStorage.clear());

async function openLibrary() {
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("facturi-2022");
}

test("the menu offers only what applies to each kind of archive", async () => {
  backend();
  await openLibrary();

  expect(await menuOf("facturi-2022")).toEqual(["Open", "Download", "Rename…", "Convert to zip", "Delete"]);
  fireEvent.keyDown(document.body, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  expect(await menuOf("poze-2019.zip")).toEqual(["Open", "Download", "Rename…", "Convert to folder", "Delete"]);
  fireEvent.keyDown(document.body, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  expect(await menuOf("notite.txt")).toEqual(["Preview", "Download", "Rename…", "Convert to zip", "Delete"]);
});

test("Rename turns the name into a field with the name selected, a file's extension fixed outside it", async () => {
  backend();
  await openLibrary();

  const folderField = await startRename("facturi-2022");
  expect([folderField.selectionStart, folderField.selectionEnd]).toEqual([0, "facturi-2022".length]);
  fireEvent.keyDown(folderField, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("textbox")).toBeNull());

  const fileField = await startRename("notite.txt");
  expect(fileField.value).toBe("notite");
  expect([fileField.selectionStart, fileField.selectionEnd]).toEqual([0, "notite".length]);
  expect(fileField.closest("span")?.parentElement?.textContent).toContain(".txt");
});

test("a file keeps its extension when renamed", async () => {
  const calls = backend();
  await openLibrary();
  const field = await startRename("poze-2019.zip");

  fireEvent.change(field, { target: { value: "poze-vechi" } });
  fireEvent.keyDown(field, { key: "Enter" });

  await waitFor(() => expect(sent(calls, "start_rename")).toHaveLength(1));
  expect(sent(calls, "start_rename")[0].args).toEqual({ name: "poze-2019.zip", newName: "poze-vechi.zip" });
});

test("pressing the extension beside the field keeps the field and what was typed", async () => {
  backend();
  await openLibrary();
  const field = await startRename("poze-2019.zip");
  fireEvent.change(field, { target: { value: "poze-vechi" } });

  // A press whose default is prevented does not take focus from the field.
  expect(fireEvent.mouseDown(screen.getByText(".zip"))).toBe(false);
  expect(fireEvent.mouseDown(field)).toBe(true);
  expect((screen.getByRole("textbox") as HTMLInputElement).value).toBe("poze-vechi");
});

test("Return confirms a valid free name and queues the rename", async () => {
  const calls = backend();
  await openLibrary();
  const field = await startRename("facturi-2022");

  fireEvent.change(field, { target: { value: "facturi-2022-firma" } });
  fireEvent.keyDown(field, { key: "Enter" });

  await waitFor(() => expect(sent(calls, "start_rename")).toHaveLength(1));
  expect(sent(calls, "start_rename")[0].args).toEqual({ name: "facturi-2022", newName: "facturi-2022-firma" });
  expect(screen.queryByRole("textbox")).toBeNull();
});

test("Escape and losing focus cancel without renaming", async () => {
  const calls = backend();
  await openLibrary();

  const first = await startRename("facturi-2022");
  fireEvent.change(first, { target: { value: "altceva" } });
  fireEvent.keyDown(first, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("textbox")).toBeNull());

  const second = await startRename("facturi-2022");
  fireEvent.change(second, { target: { value: "altceva" } });
  fireEvent.blur(second);
  await waitFor(() => expect(screen.queryByRole("textbox")).toBeNull());

  expect(sent(calls, "start_rename")).toHaveLength(0);
});

test("an unchanged name is a no-op", async () => {
  const calls = backend();
  await openLibrary();
  const field = await startRename("facturi-2022");

  fireEvent.keyDown(field, { key: "Enter" });

  await waitFor(() => expect(screen.queryByRole("textbox")).toBeNull());
  expect(sent(calls, "start_rename")).toHaveLength(0);
});

test("a name that breaks the rule gets a red field and the rule, and Return does nothing", async () => {
  const calls = backend();
  await openLibrary();
  const field = await startRename("facturi-2022");

  fireEvent.change(field, { target: { value: "Facturi 2022" } });
  await settle();

  expect(field.getAttribute("aria-invalid")).toBe("true");
  expect(await screen.findByText(/Use lowercase letters, digits and hyphens/)).toBeTruthy();
  fireEvent.keyDown(field, { key: "Enter" });
  await settle();
  expect(sent(calls, "start_rename")).toHaveLength(0);
  expect(screen.getByRole("textbox")).toBeTruthy();
});

test("a name that is already taken says so and is refused", async () => {
  const calls = backend();
  await openLibrary();
  const field = await startRename("facturi-2022");

  fireEvent.change(field, { target: { value: "taken" } });
  await settle();

  expect(await screen.findByText("This name already exists.")).toBeTruthy();
  fireEvent.keyDown(field, { key: "Enter" });
  await settle();
  expect(sent(calls, "start_rename")).toHaveLength(0);
});

test("typing and pressing Return at once still checks the name before renaming", async () => {
  const calls = backend();
  await openLibrary();
  const field = await startRename("facturi-2022");

  fireEvent.change(field, { target: { value: "facturi-noi" } });
  fireEvent.keyDown(field, { key: "Enter" });

  await waitFor(() => expect(sent(calls, "start_rename")).toHaveLength(1));
  expect(sent(calls, "check_name").length).toBeGreaterThan(0);
});

test("a rename the storage refuses at the last moment becomes a notice", async () => {
  backend({
    start_rename: () => {
      throw "name exists";
    },
  });
  await openLibrary();
  const field = await startRename("facturi-2022");

  fireEvent.change(field, { target: { value: "facturi-noi" } });
  fireEvent.keyDown(field, { key: "Enter" });

  expect(await screen.findByText("An archive named “facturi-noi” already exists.")).toBeTruthy();
});

test("Convert explains what happens, with Cancel as the default, and starts it only on Convert", async () => {
  const calls = backend();
  await openLibrary();

  await menuOf("poze-2019.zip");
  fireEvent.click(screen.getByRole("menuitem", { name: "Convert to folder" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).getByText("Convert “poze-2019.zip” to a folder?")).toBeTruthy();
  expect(within(dialog).getByText(/The old archive stays until the new one is verified\. It needs about 8 kB of free space\./)).toBeTruthy();
  expect(within(dialog).getByRole("button", { name: "Cancel" }).getAttribute("data-variant")).toBe("default");
  expect(within(dialog).getByRole("button", { name: "Convert" }).getAttribute("data-variant")).toBe("outline");

  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  expect(sent(calls, "start_convert")).toHaveLength(0);

  await menuOf("poze-2019.zip");
  fireEvent.click(screen.getByRole("menuitem", { name: "Convert to folder" }));
  fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Convert" }));

  await waitFor(() => expect(sent(calls, "start_convert")).toHaveLength(1));
  expect(sent(calls, "start_convert")[0].args).toEqual({ name: "poze-2019.zip" });
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
});

test("a folder converts to a zip", async () => {
  const calls = backend();
  await openLibrary();

  await menuOf("facturi-2022");
  fireEvent.click(screen.getByRole("menuitem", { name: "Convert to zip" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).getByText("Convert “facturi-2022” to a zip?")).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Convert" }));

  await waitFor(() => expect(sent(calls, "start_convert")[0]?.args).toEqual({ name: "facturi-2022" }));
});

test("not enough space is shown in the alert, which stays open", async () => {
  backend({
    start_convert: () => {
      throw "no space";
    },
  });
  await openLibrary();

  await menuOf("poze-2019.zip");
  fireEvent.click(screen.getByRole("menuitem", { name: "Convert to folder" }));
  fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Convert" }));

  expect(await screen.findByText("There is not enough free space on this Mac.")).toBeTruthy();
  expect(screen.getByRole("alertdialog")).toBeTruthy();
});

test("a name that already exists is shown in the alert with the name it clashes with", async () => {
  backend({
    start_convert: () => {
      throw "name exists";
    },
  });
  await openLibrary();

  await menuOf("poze-2019.zip");
  fireEvent.click(screen.getByRole("menuitem", { name: "Convert to folder" }));
  fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Convert" }));

  expect(await screen.findByText("An archive named “poze-2019” already exists.")).toBeTruthy();
});

test("the list refreshes when a rename or a conversion finishes", async () => {
  let listed = [FOLDER];
  const calls = backend({ list_archives: () => listed });
  await openLibrary();
  expect(sent(calls, "list_archives")).toHaveLength(1);

  listed = [{ ...FOLDER, name: "facturi-firma" }];
  await act(async () => {
    await emitTransfer({ id: "r1", kind: "rename", name: "facturi-firma", step: "done" });
  });
  await within(screen.getByRole("listbox")).findByText("facturi-firma");

  listed = [{ ...FOLDER, name: "facturi-firma.zip", kind: "file" }];
  await act(async () => {
    await emitTransfer({ id: "c1", kind: "convert", name: "facturi-firma", step: "done" });
  });
  await within(screen.getByRole("listbox")).findByText("facturi-firma.zip");
  expect(sent(calls, "list_archives")).toHaveLength(3);
});
