import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import UploadDialog from "@/components/UploadDialog";
import { UPDATING, type DropItem } from "@/lib/api";
import { mockBackend } from "@/test/backend";

const FOLDER: DropItem = {
  path: "/Users/me/Proiecte Vechi 2019",
  kind: "folder",
  proposedName: "proiecte-vechi-2019",
  size: 41_000_000_000,
  canZip: true,
};

const FILE: DropItem = { path: "/Users/me/raport.pdf", kind: "file", proposedName: "raport", size: 2_000_000, canZip: false };

const ONE = { current: 1, total: 1 };

const FREE = { valid: true, exists: false, takenBy: null, replaceable: false };

/** A fake backend that follows the name rule and treats "taken" as an archive listed under exactly that name, and "poze" as taken by its twin "poze.zip" only. */
function backend() {
  return mockBackend({
    check_name: (args) => {
      const name = String(args.name);
      const valid = /^[a-z0-9]+(-[a-z0-9]+)*(\.[a-z0-9]+)?$/.test(name);
      if (name === "taken") return { valid, exists: true, takenBy: args.zip ? "taken.zip" : "taken", replaceable: true };
      if (name === "poze") return { valid, exists: true, takenBy: "poze.zip", replaceable: false };
      return { ...FREE, valid };
    },
    start_upload: () => "t1",
  });
}

/** The name checks the app sent, as the name and mode pairs. */
function checks(calls: ReturnType<typeof backend>) {
  return calls.filter((call) => call.command === "check_name").map((call) => [call.args.name, call.args.zip]);
}

/** Returns the upload request the app sent, if any. */
function sentRequest(calls: ReturnType<typeof backend>) {
  return calls.find((call) => call.command === "start_upload")?.args.request;
}

test("proposes the name and uploads under it", async () => {
  const calls = backend();
  const onDone = vi.fn();
  render(<UploadDialog item={FILE} position={ONE} onDone={onDone} />);

  expect(((await screen.findByLabelText("Name")) as HTMLInputElement).value).toBe("raport");
  const upload = screen.getByRole("button", { name: "Upload" }) as HTMLButtonElement;
  await waitFor(() => expect(upload.disabled).toBe(false));
  fireEvent.click(upload);

  await waitFor(() => expect(onDone).toHaveBeenCalled());
  expect(sentRequest(calls)).toEqual({ path: "/Users/me/raport.pdf", name: "raport", zip: false, replace: false });
});

test("an upload refused during an update says so instead of the generic failure", async () => {
  mockBackend({
    check_name: () => FREE,
    start_upload: () => {
      throw UPDATING;
    },
  });
  const onDone = vi.fn();
  render(<UploadDialog item={FILE} position={ONE} onDone={onDone} />);
  const upload = screen.getByRole("button", { name: "Upload" }) as HTMLButtonElement;
  await waitFor(() => expect(upload.disabled).toBe(false));
  fireEvent.click(upload);

  expect(await screen.findByText("An update is being installed; try again after Rckeep restarts.")).toBeTruthy();
  expect(screen.queryByText("The upload could not be started.")).toBeNull();
  expect(onDone).not.toHaveBeenCalled();
});

test("a name with a capital or a space shows the rule and cannot be uploaded", async () => {
  backend();
  render(<UploadDialog item={FILE} position={ONE} onDone={() => {}} />);

  fireEvent.change(await screen.findByLabelText("Name"), { target: { value: "Raport Final" } });

  expect(await screen.findByText(/Use lowercase letters, digits and hyphens/)).toBeTruthy();
  expect((screen.getByRole("button", { name: "Upload" }) as HTMLButtonElement).disabled).toBe(true);
});

test("a folder asks zip or as it is, and uploads as a zip when chosen", async () => {
  const calls = backend();
  render(<UploadDialog item={FOLDER} position={ONE} onDone={() => {}} />);

  expect(await screen.findByText("How should this folder be archived?")).toBeTruthy();
  expect(screen.getByRole("radio", { name: /As a zip/ }).getAttribute("aria-checked")).toBe("true");
  expect(screen.getByRole("radio", { name: /As it is/ })).toBeTruthy();
  const upload = screen.getByRole("button", { name: "Upload" }) as HTMLButtonElement;
  await waitFor(() => expect(upload.disabled).toBe(false));
  fireEvent.click(upload);

  await waitFor(() => expect(sentRequest(calls)).toMatchObject({ name: "proiecte-vechi-2019", zip: true, replace: false }));
});

test("without free space the zip is not offered and the folder goes up as it is", async () => {
  const calls = backend();
  render(<UploadDialog item={{ ...FOLDER, canZip: false }} position={ONE} onDone={() => {}} />);

  expect(await screen.findByText(/not enough free space on this Mac/)).toBeTruthy();
  expect(screen.queryByRole("radio")).toBeNull();
  const upload = screen.getByRole("button", { name: "Upload" }) as HTMLButtonElement;
  await waitFor(() => expect(upload.disabled).toBe(false));
  fireEvent.click(upload);

  await waitFor(() => expect(sentRequest(calls)).toMatchObject({ zip: false }));
});

test("an existing name asks to replace or rename, and replaces only on the explicit button", async () => {
  const calls = backend();
  render(<UploadDialog item={FILE} position={ONE} onDone={() => {}} />);
  fireEvent.change(await screen.findByLabelText("Name"), { target: { value: "taken" } });

  expect(await screen.findByText(/already exists\. Choose another name, or replace it\./)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Upload" })).toBeNull();
  expect(sentRequest(calls)).toBeUndefined();

  fireEvent.click(screen.getByRole("button", { name: "Replace and upload" }));

  await waitFor(() => expect(sentRequest(calls)).toMatchObject({ name: "taken", replace: true }));
});

test("a name only its twin has says which archive has it, offers no replace and never sends one", async () => {
  const calls = backend();
  render(<UploadDialog item={FILE} position={ONE} onDone={() => {}} />);
  const input = await screen.findByLabelText("Name");
  fireEvent.change(input, { target: { value: "poze" } });

  expect(await screen.findByText("The name is taken by “poze.zip”: a name and its .zip count as one. Choose another one.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Replace and upload" })).toBeNull();
  const upload = screen.getByRole("button", { name: "Upload" }) as HTMLButtonElement;
  expect(upload.disabled).toBe(true);
  fireEvent.click(upload);
  expect(sentRequest(calls)).toBeUndefined();

  fireEvent.change(input, { target: { value: "poze-2" } });
  await waitFor(() => expect((screen.getByRole("button", { name: "Upload" }) as HTMLButtonElement).disabled).toBe(false));
  expect(screen.queryByText(/The name is taken by/)).toBeNull();
});

test("choosing the other way to archive a folder asks about the name again with that mode", async () => {
  const calls = backend();
  render(<UploadDialog item={{ ...FOLDER, proposedName: "taken" }} position={ONE} onDone={() => {}} />);

  expect(await screen.findByText(/“taken\.zip” already exists/)).toBeTruthy();
  fireEvent.click(screen.getByRole("radio", { name: /As it is/ }));

  expect(await screen.findByText(/“taken” already exists/)).toBeTruthy();
  expect(checks(calls)).toEqual([
    ["taken", true],
    ["taken", false],
  ]);
});

test("while the new mode is being asked about, the old answer cannot start an upload", async () => {
  backend();
  render(<UploadDialog item={{ ...FOLDER, proposedName: "taken" }} position={ONE} onDone={() => {}} />);
  await screen.findByRole("button", { name: "Replace and upload" });

  fireEvent.click(screen.getByRole("radio", { name: /As it is/ }));

  expect((screen.getByRole("button", { name: /Upload|Replace and upload/ }) as HTMLButtonElement).disabled).toBe(true);
});

test("editing an existing name to a free one goes back to a plain upload", async () => {
  const calls = backend();
  render(<UploadDialog item={FILE} position={ONE} onDone={() => {}} />);
  const input = await screen.findByLabelText("Name");
  fireEvent.change(input, { target: { value: "taken" } });
  await screen.findByRole("button", { name: "Replace and upload" });

  fireEvent.change(input, { target: { value: "taken-2" } });
  const upload = await screen.findByRole("button", { name: "Upload" });
  await waitFor(() => expect((upload as HTMLButtonElement).disabled).toBe(false));
  fireEvent.click(upload);

  await waitFor(() => expect(sentRequest(calls)).toMatchObject({ name: "taken-2", replace: false }));
});

test("Skip leaves without uploading", async () => {
  const calls = backend();
  const onDone = vi.fn();
  render(<UploadDialog item={FILE} position={{ current: 1, total: 2 }} onDone={onDone} />);

  expect(await screen.findByText("1 of 2")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Skip" }));

  expect(onDone).toHaveBeenCalled();
  expect(sentRequest(calls)).toBeUndefined();
});

test("a file keeps its extension beside the field, out of reach, and uploads under the edited name with it", async () => {
  const calls = backend();
  const onDone = vi.fn();
  render(<UploadDialog item={{ ...FILE, proposedName: "raport.pdf" }} position={ONE} onDone={onDone} />);

  const input = (await screen.findByLabelText("Name")) as HTMLInputElement;
  expect(input.value).toBe("raport");
  expect((input.closest("label") as HTMLElement).parentElement?.textContent).toContain(".pdf");

  fireEvent.change(input, { target: { value: "raport-final" } });
  const upload = screen.getByRole("button", { name: "Upload" }) as HTMLButtonElement;
  await waitFor(() => expect(upload.disabled).toBe(false));
  fireEvent.click(upload);

  await waitFor(() => expect(onDone).toHaveBeenCalled());
  expect(checks(calls)).toContainEqual(["raport-final.pdf", false]);
  expect(sentRequest(calls)).toEqual({ path: "/Users/me/raport.pdf", name: "raport-final.pdf", zip: false, replace: false });
});

test("the name row puts the name right beside the zip suffix, which is no part of its label", async () => {
  backend();
  render(<UploadDialog item={FOLDER} position={ONE} onDone={() => {}} />);

  const input = (await screen.findByLabelText("Name")) as HTMLInputElement;
  const label = input.closest("label") as HTMLElement;

  expect(input.className).toContain("text-right");
  expect(label.parentElement?.textContent).toContain(".zip");
  expect(label.contains(screen.getByText(".zip"))).toBe(false);
});
