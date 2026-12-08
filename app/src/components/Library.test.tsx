import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, expect, test, vi } from "vitest";
import Library from "@/components/Library";
import { UPDATING, type Archive } from "@/lib/api";
import { emitTransfer, mockBackend } from "@/test/backend";
import { progress } from "@/test/panel";
import { LIBRARY_PROPS } from "@/test/updater";

/** Drops the zero-width break hints archive names carry in alert titles. */
const withoutBreakHints = (text: string) => text.replace(/\u200B/g, "").trim();

let dropHandler: (event: { payload: { type: string; paths?: string[] } }) => void;

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: async (handler: typeof dropHandler) => {
      dropHandler = handler;
      return () => {};
    },
  }),
}));

/** The answer for a name nothing has. */
const FREE = { valid: true, exists: false, takenBy: null, replaceable: false };

const ARCHIVES: Archive[] = [
  { name: "taxes-2024", kind: "folder", size: 3_100_000_000, uploaded: "2026-11-20T09:14:00Z" },
  { name: "holiday.zip", kind: "file", size: 12_400_000_000, uploaded: "2026-10-02T18:40:00Z" },
];

/** The row of the named archive. */
function row(name: string) {
  return screen.getByRole("option", { name: new RegExp(name) });
}

beforeEach(() => {
  dropHandler = () => {};
  localStorage.clear();
});

test("lists every archive with name, size and date, in the order given", async () => {
  mockBackend({ list_archives: () => ARCHIVES });
  render(<Library {...LIBRARY_PROPS} />);

  const rows = await screen.findAllByRole("option");
  expect(rows.map((item) => item.querySelector("span[title]")?.textContent)).toEqual(["taxes-2024", "holiday.zip"]);
  expect(within(rows[0]).getByText("3.1 GB")).toBeTruthy();
  expect(within(rows[1]).getByText("12.4 GB")).toBeTruthy();
  expect(within(rows[0]).getByText(/2026/)).toBeTruthy();
});

test("the toolbar shows the title and the status bar the count with the total size", async () => {
  mockBackend({ list_archives: () => ARCHIVES });
  render(<Library {...LIBRARY_PROPS} />);

  expect(await screen.findByText("2 archives, 15.5 GB")).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Archives" })).toBeTruthy();
});

test("an empty archive invites the owner to drag something in", async () => {
  mockBackend({ list_archives: () => [] });
  render(<Library {...LIBRARY_PROPS} />);

  expect(await screen.findByText("Drag a file or folder here.")).toBeTruthy();
});

test("an unreachable storage says so and Try again reloads the list", async () => {
  let attempts = 0;
  mockBackend({
    list_archives: () => {
      attempts += 1;
      if (attempts === 1) throw "unreachable";
      return ARCHIVES;
    },
  });
  render(<Library {...LIBRARY_PROPS} />);

  expect(await screen.findByText("The storage cannot be reached")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));

  expect(await screen.findByText("taxes-2024")).toBeTruthy();
});

test("the toolbar acts only on the selected row", async () => {
  mockBackend({ list_archives: () => ARCHIVES });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("taxes-2024");
  const toolbarDelete = screen.getByRole("button", { name: "Delete" }) as HTMLButtonElement;
  expect(toolbarDelete.disabled).toBe(true);

  fireEvent.click(row("holiday.zip"));

  expect(toolbarDelete.disabled).toBe(false);
  fireEvent.click(toolbarDelete);
  expect(await screen.findByText("Delete “holiday.zip”?", { normalizer: withoutBreakHints })).toBeTruthy();
});

test("the right-click menu offers Open, Download, Rename, Convert, then Delete after a separator", async () => {
  mockBackend({ list_archives: () => ARCHIVES });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("taxes-2024");

  fireEvent.contextMenu(row("taxes-2024"));

  const items = await screen.findAllByRole("menuitem");
  expect(items.map((item) => item.textContent)).toEqual(["Open", "Download", "Rename…", "Convert to zip", "Delete"]);
  expect(screen.getByRole("separator")).toBeTruthy();
  expect(screen.getByRole("option", { name: /taxes-2024/, hidden: true }).getAttribute("aria-selected")).toBe("true");
});

test("Delete asks for confirmation naming the archive and removes it only when confirmed", async () => {
  let archives = ARCHIVES;
  const calls = mockBackend({
    list_archives: () => archives,
    delete_archive: (args) => {
      archives = archives.filter((archive) => archive.name !== args.name);
      return null;
    },
  });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("taxes-2024");

  fireEvent.contextMenu(row("taxes-2024"));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Delete" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).getByText("Delete “taxes-2024”?", { normalizer: withoutBreakHints })).toBeTruthy();
  expect(calls.some((call) => call.command === "delete_archive")).toBe(false);

  fireEvent.click(within(dialog).getByRole("button", { name: "Delete" }));

  await waitFor(() => expect(screen.queryByText("taxes-2024")).toBeNull());
  expect(calls.find((call) => call.command === "delete_archive")?.args).toEqual({ name: "taxes-2024" });
  expect(screen.getByText("holiday.zip")).toBeTruthy();
});

test("cancelling the confirmation removes nothing", async () => {
  const calls = mockBackend({ list_archives: () => ARCHIVES, delete_archive: () => null });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("taxes-2024");

  fireEvent.click(row("taxes-2024"));
  fireEvent.click(screen.getByRole("button", { name: "Delete" }));
  fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Cancel" }));

  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  expect(calls.some((call) => call.command === "delete_archive")).toBe(false);
  expect(screen.getByText("taxes-2024")).toBeTruthy();
});

test("Download asks for a folder and starts the download there", async () => {
  const calls = mockBackend({
    list_archives: () => ARCHIVES,
    "plugin:dialog|open": () => "/Users/me/Downloads",
    start_download: () => "t1",
  });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("taxes-2024");

  fireEvent.contextMenu(row("taxes-2024"));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Download" }));

  await waitFor(() =>
    expect(calls.find((call) => call.command === "start_download")?.args).toEqual({
      name: "taxes-2024",
      destination: "/Users/me/Downloads",
    }),
  );
});

test("a download refused during an update says so instead of the generic failure", async () => {
  mockBackend({
    list_archives: () => ARCHIVES,
    "plugin:dialog|open": () => "/Users/me/Downloads",
    start_download: () => {
      throw UPDATING;
    },
  });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("taxes-2024");

  fireEvent.contextMenu(row("taxes-2024"));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Download" }));

  expect(await screen.findByText("An update is being installed; try again after Rckeep restarts.")).toBeTruthy();
  expect(screen.queryByText(/could not be downloaded/)).toBeNull();
});

test("a rename or conversion that fails or is cancelled reloads the list, because it may have rolled back or left a copy", async () => {
  const calls = mockBackend({ list_archives: () => ARCHIVES });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("taxes-2024");
  const loads = () => calls.filter((call) => call.command === "list_archives").length;

  for (const [index, [kind, step]] of (
    [
      ["rename", "failed"],
      ["rename", "cancelled"],
      ["convert", "failed"],
      ["convert", "cancelled"],
    ] as const
  ).entries()) {
    const before = loads();
    await act(async () => {
      await emitTransfer({ id: `x${index}`, kind, name: "taxes-2024", step });
    });
    await waitFor(() => expect(loads()).toBe(before + 1));
  }

  // A failed upload changed nothing that is listed.
  const before = loads();
  await act(async () => {
    await emitTransfer({ id: "u9", kind: "upload", name: "new-one", step: "failed" });
  });
  expect(loads()).toBe(before);
});

test("a finished upload refreshes the list", async () => {
  let archives = ARCHIVES;
  mockBackend({ list_archives: () => archives });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("taxes-2024");

  archives = [{ name: "new-one", kind: "file", size: 10, uploaded: "2026-11-25T00:00:00Z" }, ...ARCHIVES];
  await act(async () => {
    await emitTransfer({ id: "u1", name: "new-one", step: "done" });
  });

  const list = await screen.findByRole("listbox");
  await waitFor(() => expect(within(list).getByText("new-one")).toBeTruthy());
});

test("a downloaded zip offers to unpack and unpacks on acceptance", async () => {
  const calls = mockBackend({ list_archives: () => ARCHIVES, start_unzip: () => "t2" });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("taxes-2024");

  await act(async () => {
    await emitTransfer({ id: "d1", kind: "download", name: "holiday.zip", step: "done", savedTo: "/Users/me/Downloads/holiday.zip" });
  });
  fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Unpack" }));

  await waitFor(() =>
    expect(calls.find((call) => call.command === "start_unzip")?.args).toEqual({ path: "/Users/me/Downloads/holiday.zip" }),
  );
});

test("dropping an item from Finder opens its upload dialog", async () => {
  mockBackend({
    list_archives: () => [],
    inspect_drop: () => [
      { path: "/Users/me/Raport final.pdf", kind: "file", proposedName: "raport-final", size: 2_000_000, canZip: false },
    ],
    check_name: () => FREE,
  });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("Drag a file or folder here.");
  await waitFor(() => expect(dropHandler).toBeTypeOf("function"));

  act(() => dropHandler({ payload: { type: "enter", paths: ["/Users/me/Raport final.pdf"] } }));
  expect(screen.getByRole("status", { name: "Drop to archive" })).toBeTruthy();
  act(() => dropHandler({ payload: { type: "drop", paths: ["/Users/me/Raport final.pdf"] } }));

  expect(await screen.findByDisplayValue("raport-final")).toBeTruthy();
  expect(screen.queryByRole("status", { name: "Drop to archive" })).toBeNull();
});

/** Drops the Finder paths on the window. */
function drop(paths: string[]) {
  act(() => dropHandler({ payload: { type: "drop", paths } }));
}

/** The file the double-drop tests drag in. */
const REPORT = { path: "/Users/me/Raport final.pdf", kind: "file", proposedName: "raport-final", size: 2_000_000, canZip: false };

test("the same item dropped twice is asked about once, and the window is usable after its upload starts", async () => {
  const calls = mockBackend({ list_archives: () => [], inspect_drop: () => [REPORT], check_name: () => FREE, start_upload: () => "t1" });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("Drag a file or folder here.");
  await waitFor(() => expect(dropHandler).toBeTypeOf("function"));

  drop([REPORT.path]);
  await screen.findByDisplayValue("raport-final");
  drop([REPORT.path]);
  await waitFor(() => expect(calls.filter((call) => call.command === "inspect_drop")).toHaveLength(2));
  await act(async () => {});
  const upload = screen.getByRole("button", { name: "Upload" }) as HTMLButtonElement;
  await waitFor(() => expect(upload.disabled).toBe(false));
  fireEvent.click(upload);

  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(calls.filter((call) => call.command === "start_upload")).toHaveLength(1);
  expect(screen.queryByText(/ of /)).toBeNull();
});

test("an item dropped again after its dialog closed is asked about again", async () => {
  mockBackend({ list_archives: () => [], inspect_drop: () => [REPORT], check_name: () => FREE });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("Drag a file or folder here.");
  await waitFor(() => expect(dropHandler).toBeTypeOf("function"));

  drop([REPORT.path]);
  fireEvent.click(await screen.findByRole("button", { name: "Skip" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  drop([REPORT.path]);

  expect(await screen.findByDisplayValue("raport-final")).toBeTruthy();
});

test("the same item dropped twice while another waits keeps the count of what is waiting", async () => {
  const other = { ...REPORT, path: "/Users/me/Alt.pdf", proposedName: "alt" };
  mockBackend({ list_archives: () => [], inspect_drop: (args) => (args.paths as string[]).map((path) => (path === other.path ? other : REPORT)), check_name: () => FREE });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("Drag a file or folder here.");
  await waitFor(() => expect(dropHandler).toBeTypeOf("function"));

  drop([REPORT.path, other.path, REPORT.path]);

  expect(await screen.findByText("1 of 2")).toBeTruthy();
});

test("each queued item gets a dialog of its own, with its own name", async () => {
  const other = { ...REPORT, path: "/Users/me/Alt.pdf", proposedName: "alt" };
  mockBackend({ list_archives: () => [], inspect_drop: () => [REPORT, other], check_name: () => FREE });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("Drag a file or folder here.");
  await waitFor(() => expect(dropHandler).toBeTypeOf("function"));

  drop([REPORT.path, other.path]);
  expect(await screen.findByDisplayValue("raport-final")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Skip" }));

  expect(await screen.findByDisplayValue("alt")).toBeTruthy();
});

test("a queued transfer shows the toolbar button and opens the popover under it", async () => {
  mockBackend({ list_archives: () => ARCHIVES });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("taxes-2024");
  expect(screen.queryByRole("button", { name: "Transfers" })).toBeNull();

  await act(async () => {
    await emitTransfer({ id: "u2", name: "new-upload", step: "queued" });
  });

  expect(await screen.findByRole("button", { name: "Transfers" })).toBeTruthy();
  expect(await screen.findByText("new-upload")).toBeTruthy();
});

test("the transfers popover closes when the window loses focus or is closed", async () => {
  mockBackend({ list_archives: () => ARCHIVES });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("taxes-2024");
  await act(async () => {
    await emitTransfer({ id: "u2", name: "new-upload", step: "queued" });
  });
  expect(await screen.findByText("new-upload")).toBeTruthy();

  fireEvent.blur(window);

  await waitFor(() => expect(screen.queryByText("new-upload")).toBeNull());
  expect(screen.getByRole("button", { name: "Transfers" })).toBeTruthy();
});

test("transfers already listed when the library opens leave the popover closed", async () => {
  mockBackend({
    list_archives: () => ARCHIVES,
    transfers: () => [progress({ id: "u1", name: "old-upload", step: "done", seq: 4, finishedAt: 1_700_000_000 })],
  });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findByText("taxes-2024");

  expect(await screen.findByRole("button", { name: "Transfers" })).toBeTruthy();
  expect(screen.queryByText("old-upload")).toBeNull();
});

/** The names of the rows, top to bottom. */
function names() {
  return screen.getAllByRole("option").map((item) => item.querySelector("span[title]")?.textContent);
}

test("the list starts ordered by upload date, newest first", async () => {
  mockBackend({ list_archives: () => [ARCHIVES[1], ARCHIVES[0]] });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findAllByRole("option");

  expect(names()).toEqual(["taxes-2024", "holiday.zip"]);
});

test("a header sorts ascending, a second click descending, and the choice is kept", async () => {
  mockBackend({ list_archives: () => ARCHIVES });
  const { unmount } = render(<Library {...LIBRARY_PROPS} />);
  await screen.findAllByRole("option");

  fireEvent.click(screen.getByRole("button", { name: "Size" }));
  expect(names()).toEqual(["taxes-2024", "holiday.zip"]);
  expect(screen.getByRole("columnheader", { name: "Size" }).getAttribute("aria-sort")).toBe("ascending");

  fireEvent.click(screen.getByRole("button", { name: "Size" }));
  expect(names()).toEqual(["holiday.zip", "taxes-2024"]);
  expect(screen.getByRole("columnheader", { name: "Size" }).getAttribute("aria-sort")).toBe("descending");

  unmount();
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findAllByRole("option");
  expect(names()).toEqual(["holiday.zip", "taxes-2024"]);
});

test("sorting by name puts the first letter first and flips on a second click", async () => {
  mockBackend({ list_archives: () => ARCHIVES });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findAllByRole("option");

  fireEvent.click(screen.getByRole("button", { name: "Name" }));
  expect(names()).toEqual(["holiday.zip", "taxes-2024"]);
  fireEvent.click(screen.getByRole("button", { name: "Name" }));
  expect(names()).toEqual(["taxes-2024", "holiday.zip"]);
});

test("a click on the empty space below the rows, or Escape, clears the selection", async () => {
  mockBackend({ list_archives: () => ARCHIVES });
  render(<Library {...LIBRARY_PROPS} />);
  await screen.findAllByRole("option");
  const list = screen.getByRole("listbox");
  const delete_ = screen.getByRole("button", { name: "Delete" }) as HTMLButtonElement;

  fireEvent.click(row("taxes-2024"));
  expect(delete_.disabled).toBe(false);
  fireEvent.click(list.parentElement as HTMLElement);
  expect(delete_.disabled).toBe(true);

  fireEvent.click(row("holiday.zip"));
  expect(delete_.disabled).toBe(false);
  fireEvent.keyDown(row("holiday.zip"), { key: "Escape" });
  expect(delete_.disabled).toBe(true);
});
