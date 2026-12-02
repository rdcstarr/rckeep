import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import ConnectScreen from "@/components/ConnectScreen";
import Settings from "@/components/settings/Settings";
import { CONNECT_DEBOUNCE_MS } from "@/components/ConnectionForm";
import type { Stage, TestResult } from "@/lib/api";
import { mockBackend } from "@/test/backend";
import { readySave } from "@/test/save";
import { openPage } from "@/test/settings";
import { LEAVE_PROPS, ACCOUNT_PROPS, signedIn } from "@/test/account";
import { NO_UPDATER } from "@/test/updater";

const FIELDS = {
  "S3 address": "https://s3.example.com",
  Bucket: "archive",
  "Access Key ID": "GK123",
  "Secret Key": "secret",
};

/** Shows the screen that adds the storage of a signed-in Mac. */
function renderConnectScreen(onConnected: (stage: Stage) => void = () => {}) {
  return render(<ConnectScreen {...LEAVE_PROPS} account={signedIn()} onConnected={onConnected} />);
}

/** Presses Save once the typed values have been tested. */
async function save() {
  fireEvent.click(await readySave());
}

/** Types values into the labelled fields. */
function fill(values: Record<string, string>) {
  for (const [label, value] of Object.entries(values)) {
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  }
}

test("no request is sent until all four fields are filled", async () => {
  const calls = mockBackend({ test_connection: () => ({ ok: true }), save_connection: () => "create" });
  renderConnectScreen();

  fill({ "S3 address": FIELDS["S3 address"], Bucket: FIELDS.Bucket, "Access Key ID": FIELDS["Access Key ID"] });
  await new Promise((resolve) => setTimeout(resolve, CONNECT_DEBOUNCE_MS + 300));

  expect(calls.filter((call) => call.command === "test_connection" || call.command === "save_connection")).toHaveLength(0);
});

test("correct values show that the connection works and go to the returned stage", async () => {
  const onConnected = vi.fn();
  const calls = mockBackend({ test_connection: () => ({ ok: true }), save_connection: () => "create" });
  renderConnectScreen(onConnected);

  fill(FIELDS);
  expect(await screen.findByText("The connection works. Save to use it.", {}, { timeout: 3000 })).toBeTruthy();
  expect(calls.some((call) => call.command === "save_connection")).toBe(false);
  await save();

  expect(await screen.findByText("Connected", {}, { timeout: 3000 })).toBeTruthy();
  await waitFor(() => expect(onConnected).toHaveBeenCalledWith("create"), { timeout: 3000 });
  const input = { address: "https://s3.example.com", bucket: "archive", accessKeyId: "GK123", secretKey: "secret" };
  expect(calls.filter((call) => call.command !== "plugin:os|locale")).toEqual([
    { command: "test_connection", args: { input } },
    { command: "save_connection", args: { input, plainHttpAgreed: false } },
  ]);
});

const FAILURES: [string, TestResult, string, string[]][] = [
  [
    "unreachable address",
    { ok: false, field: "address", reason: "unreachable", detail: "" },
    "This address cannot be reached. Check the address and your internet connection.",
    ["S3 address"],
  ],
  [
    "refused key",
    { ok: false, field: "keys", reason: "refused", detail: "" },
    "The storage refused this key. Check the Access Key ID and the Secret Key.",
    ["Access Key ID", "Secret Key"],
  ],
  [
    "read-only key",
    { ok: false, field: "keys", reason: "readOnly", detail: "" },
    "This key can read but not write. Use a key that can do both.",
    ["Access Key ID", "Secret Key"],
  ],
  [
    "missing bucket",
    { ok: false, field: "bucket", reason: "notFound", detail: "" },
    "The bucket was not found. Check its name.",
    ["Bucket"],
  ],
];

test.each(FAILURES)("%s is explained in words and marks only its fields", async (_name, result, message, marked) => {
  const onConnected = vi.fn();
  const calls = mockBackend({ test_connection: () => result });
  renderConnectScreen(onConnected);

  fill(FIELDS);

  expect(await screen.findByText(message, {}, { timeout: 3000 })).toBeTruthy();
  for (const label of Object.keys(FIELDS)) {
    expect(screen.getByLabelText(label).getAttribute("aria-invalid") === "true").toBe(marked.includes(label));
  }
  expect(onConnected).not.toHaveBeenCalled();
  expect(calls.some((call) => call.command === "save_connection")).toBe(false);
});

test("a save refused while a transfer runs says so, and Try again tests and saves once the transfers have ended", async () => {
  const onConnected = vi.fn();
  let busy = true;
  const calls = mockBackend({
    test_connection: () => ({ ok: true }),
    save_connection: () => {
      if (busy) throw "busy";
      return "create";
    },
  });
  renderConnectScreen(onConnected);

  fill(FIELDS);
  await save();

  expect(await screen.findByText(/Not saved yet: finish the running transfers first/, {}, { timeout: 3000 })).toBeTruthy();
  expect(onConnected).not.toHaveBeenCalled();

  busy = false;
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));
  await save();

  await waitFor(() => expect(onConnected).toHaveBeenCalledWith("create"), { timeout: 4000 });
  expect(calls.filter((call) => call.command === "test_connection")).toHaveLength(2);
  expect(calls.filter((call) => call.command === "save_connection")).toHaveLength(2);
});

test("a refused save is tried again by itself when the settings learn that the transfers ended", async () => {
  let busy = true;
  mockBackend({
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "archive", accessKeyId: "GK123" }),
    test_connection: () => ({ ok: true }),
    save_connection: () => {
      if (busy) throw "busy";
      return "ready";
    },
  });
  const onConnected = vi.fn();
  const dialog = (transfersBusy: boolean) => (
    <Settings updater={NO_UPDATER} transfersBusy={transfersBusy} open onClose={() => {}} onConnected={onConnected} {...ACCOUNT_PROPS} />
  );
  const { rerender } = render(dialog(true));

  await openPage("Storage");
  await screen.findByLabelText("Bucket");
  fireEvent.change(screen.getByLabelText("Secret Key"), { target: { value: "new-secret" } });
  await save();
  expect(await screen.findByText(/Not saved yet/, {}, { timeout: 3000 })).toBeTruthy();

  busy = false;
  rerender(dialog(false));
  await save();

  await waitFor(() => expect(onConnected).toHaveBeenCalledWith("ready"), { timeout: 4000 });
});

test("a refusal that arrives after the queue emptied is tried again once, and never in a loop", async () => {
  let busy = 1;
  const calls = mockBackend({
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "archive", accessKeyId: "GK123" }),
    test_connection: () => ({ ok: true }),
    save_connection: () => {
      if (busy-- > 0) throw "busy";
      return "ready";
    },
  });
  const onConnected = vi.fn();
  render(<Settings updater={NO_UPDATER} transfersBusy={false} open onClose={() => {}} onConnected={onConnected} {...ACCOUNT_PROPS} />);

  await openPage("Storage");
  await screen.findByLabelText("Bucket");
  fireEvent.change(screen.getByLabelText("Secret Key"), { target: { value: "new-secret" } });
  await save();
  // The refusal is tested again by itself, and the owner presses Save once more.
  await waitFor(() => expect(calls.filter((call) => call.command === "test_connection")).toHaveLength(2), { timeout: 5000 });
  await save();

  await waitFor(() => expect(onConnected).toHaveBeenCalledWith("ready"), { timeout: 5000 });
  expect(calls.filter((call) => call.command === "save_connection")).toHaveLength(2);
});

test("a refusal that goes on is tested again by itself only once", async () => {
  const calls = mockBackend({
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "archive", accessKeyId: "GK123" }),
    test_connection: () => ({ ok: true }),
    save_connection: () => {
      throw "busy";
    },
  });
  render(<Settings updater={NO_UPDATER} transfersBusy={false} open onClose={() => {}} onConnected={() => {}} {...ACCOUNT_PROPS} />);

  await openPage("Storage");
  await screen.findByLabelText("Bucket");
  fireEvent.change(screen.getByLabelText("Secret Key"), { target: { value: "new-secret" } });
  await save();
  await waitFor(() => expect(calls.filter((call) => call.command === "test_connection")).toHaveLength(2), { timeout: 5000 });
  await save();

  await screen.findByRole("button", { name: "Try again" });
  await new Promise((resolve) => setTimeout(resolve, CONNECT_DEBOUNCE_MS * 3));
  expect(calls.filter((call) => call.command === "test_connection")).toHaveLength(2);
  expect(calls.filter((call) => call.command === "save_connection")).toHaveLength(2);
});

test("closing the dialog loses what was typed while a save was refused, and reopening saves nothing", async () => {
  const calls = mockBackend({
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "archive", accessKeyId: "GK123" }),
    test_connection: () => ({ ok: true }),
    save_connection: () => {
      throw "busy";
    },
  });
  const dialog = (open: boolean) => (
    <Settings updater={NO_UPDATER} transfersBusy open={open} onClose={() => {}} onConnected={() => {}} {...ACCOUNT_PROPS} />
  );
  const { rerender } = render(dialog(true));
  await openPage("Storage");
  await screen.findByLabelText("Bucket");
  fireEvent.change(screen.getByLabelText("Secret Key"), { target: { value: "new-secret" } });
  await save();
  await screen.findByText(/finish the running transfers first, then press Save/, {}, { timeout: 3000 });
  fireEvent.change(screen.getByLabelText("Secret Key"), { target: { value: "" } });
  const saves = () => calls.filter((call) => call.command === "save_connection").length;
  const before = saves();

  rerender(dialog(false));
  await waitFor(() => expect(screen.queryByLabelText("Bucket")).toBeNull());
  rerender(dialog(true));
  await openPage("Storage");

  expect(((await screen.findByLabelText("Bucket")) as HTMLInputElement).value).toBe("archive");
  expect((screen.getByLabelText("Secret Key") as HTMLInputElement).value).toBe("");
  await new Promise((resolve) => setTimeout(resolve, CONNECT_DEBOUNCE_MS * 2));
  expect(saves()).toBe(before);
});

test("a save refused during an update says so and offers to try again", async () => {
  const onConnected = vi.fn();
  mockBackend({
    test_connection: () => ({ ok: true }),
    save_connection: () => {
      throw "updating";
    },
  });
  renderConnectScreen(onConnected);

  fill(FIELDS);
  await save();

  expect(await screen.findByText(/an update is being installed/, {}, { timeout: 3000 })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Try again" })).toBeTruthy();
  expect(onConnected).not.toHaveBeenCalled();
});

test("an account that already keeps its storage is explained and cannot be retried", async () => {
  mockBackend({
    test_connection: () => ({ ok: true }),
    save_connection: () => {
      throw { code: "conflict" };
    },
  });
  renderConnectScreen();

  fill(FIELDS);
  await save();

  expect(await screen.findByText("An account keeps one storage, so its address and bucket cannot change.", {}, { timeout: 3000 })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Try again" })).toBeNull();
});

test.each<[string, { code: string; retryAfter?: number }, string]>([
  ["a session that ended", { code: "session_ended" }, "Your session ended. Sign in again."],
  ["no answer from the service", { code: "no_answer" }, "The request was sent but no answer came back, so it is not known whether it worked. Check, then try again."],
  ["too many attempts", { code: "too_many_attempts", retryAfter: 120 }, "Too many attempts. Try again in 2 minutes."],
  ["an app too old for the service", { code: "upgrade_required" }, "This version of Rckeep is too old for the account service. Update Rckeep, then try again."],
])("a save refused for %s is told in the account's words and moves nowhere", async (_name, refusal, message) => {
  const onConnected = vi.fn();
  mockBackend({
    test_connection: () => ({ ok: true }),
    save_connection: () => {
      throw refusal;
    },
  });
  renderConnectScreen(onConnected);

  fill(FIELDS);
  await save();

  expect(await screen.findByText(message, {}, { timeout: 3000 })).toBeTruthy();
  expect(onConnected).not.toHaveBeenCalled();
});

test("settings are pre-filled without the secret and test only once a new secret is typed", async () => {
  const calls = mockBackend({
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "archive", accessKeyId: "GK123" }),
    test_connection: () => ({ ok: true }),
    save_connection: () => "ready",
  });
  const onConnected = vi.fn();
  render(<Settings updater={NO_UPDATER} transfersBusy={false} open onClose={() => {}} onConnected={onConnected} {...ACCOUNT_PROPS} />);

  await openPage("Storage");
  expect(((await screen.findByLabelText("Bucket")) as HTMLInputElement).value).toBe("archive");
  expect((screen.getByLabelText("Secret Key") as HTMLInputElement).value).toBe("");
  await new Promise((resolve) => setTimeout(resolve, CONNECT_DEBOUNCE_MS + 300));
  expect(calls.some((call) => call.command === "test_connection")).toBe(false);

  fireEvent.change(screen.getByLabelText("Secret Key"), { target: { value: "new-secret" } });
  await save();
  await waitFor(() => expect(onConnected).toHaveBeenCalledWith("ready"), { timeout: 3000 });
});

test("every row is one label around its field, so a click anywhere on it reaches the field", () => {
  mockBackend({});
  renderConnectScreen();

  for (const text of ["S3 address", "Bucket", "Access Key ID", "Secret Key"]) {
    const label = screen.getByText(text).closest("label");
    expect(label?.contains(screen.getByLabelText(text))).toBe(true);
  }
});

test("Log out and Save share one row, and Save waits there for values that work", async () => {
  mockBackend({ test_connection: () => ({ ok: true }), save_connection: () => "create" });
  renderConnectScreen();

  const button = screen.getByRole("button", { name: "Save" }) as HTMLButtonElement;
  expect(button.parentElement?.contains(screen.getByRole("button", { name: "Log out" }))).toBe(true);
  expect(button.disabled).toBe(true);
  fill(FIELDS);
  await waitFor(() => expect(button.disabled).toBe(false), { timeout: 3000 });

  fill({ Bucket: "another" });
  expect(button.disabled).toBe(true);
});

test("a form closed after a field was emptied during the save never moves on", async () => {
  const onConnected = vi.fn();
  let finish: (stage: Stage) => void = () => {};
  mockBackend({
    test_connection: () => ({ ok: true }),
    save_connection: () => new Promise<Stage>((resolve) => (finish = resolve)),
  });
  const { unmount } = renderConnectScreen(onConnected);

  fill(FIELDS);
  await save();
  fill({ Bucket: "" });
  await act(async () => finish("create"));
  expect(await screen.findByText("Connected")).toBeTruthy();
  unmount();
  await new Promise((resolve) => setTimeout(resolve, 1200));

  expect(onConnected).not.toHaveBeenCalled();
});

/** Whether each save the fake backend took carried the owner's agreement to an address that is not encrypted. */
function saveAnswers(calls: { command: string; args: Record<string, unknown> }[]) {
  return calls.filter((call) => call.command === "save_connection").map((call) => call.args.plainHttpAgreed);
}

test("an address the backend refuses as not encrypted asks first, and Cancel keeps the values and saves nothing", async () => {
  const onConnected = vi.fn();
  const calls = mockBackend({
    test_connection: () => ({ ok: true }),
    save_connection: () => {
      throw "plain http";
    },
  });
  renderConnectScreen(onConnected);

  fill({ ...FIELDS, "S3 address": "http://192.168.1.20:9000" });
  await save();

  expect(await screen.findByText("This address is not encrypted")).toBeTruthy();
  expect(screen.getByText(/Anyone on the network between this Mac and the storage can see what is asked for and answer in its place/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByText("This address is not encrypted")).toBeNull());

  expect((screen.getByLabelText("S3 address") as HTMLInputElement).value).toBe("http://192.168.1.20:9000");
  expect((screen.getByLabelText("Secret Key") as HTMLInputElement).value).toBe("secret");
  expect(screen.getByRole("button", { name: "Save" })).toBeTruthy();
  expect(saveAnswers(calls)).toEqual([false]);
  expect(onConnected).not.toHaveBeenCalled();
});

test("Use it anyway saves again with the owner's agreement, and editing a value forgets it", async () => {
  const onConnected = vi.fn();
  let busy = true;
  const calls = mockBackend({
    test_connection: () => ({ ok: true }),
    save_connection: (args) => {
      if (!args.plainHttpAgreed) throw "plain http";
      if (busy) throw "busy";
      return "create";
    },
  });
  renderConnectScreen(onConnected);

  fill({ ...FIELDS, "S3 address": "http://192.168.1.20:9000" });
  await save();
  fireEvent.click(await screen.findByRole("button", { name: "Use it anyway" }));
  await screen.findByText(/Not saved yet: finish the running transfers first/, {}, { timeout: 3000 });
  expect(saveAnswers(calls)).toEqual([false, true]);

  busy = false;
  fill({ "Secret Key": "new-secret" });
  await save();
  expect(await screen.findByText("This address is not encrypted")).toBeTruthy();
  expect(saveAnswers(calls)).toEqual([false, true, false]);
  fireEvent.click(screen.getByRole("button", { name: "Use it anyway" }));

  await waitFor(() => expect(onConnected).toHaveBeenCalledWith("create"), { timeout: 3000 });
  expect(saveAnswers(calls)).toEqual([false, true, false, true]);
});

test("settings say the saved storage is not reached over an encrypted connection only while that is so", async () => {
  const saved = { address: "http://192.168.1.20:9000", bucket: "archive", accessKeyId: "GK123", plainHttp: true };
  const dialog = () => (
    <Settings updater={NO_UPDATER} transfersBusy={false} open onClose={() => {}} onConnected={() => {}} {...ACCOUNT_PROPS} />
  );
  mockBackend({ saved_connection: () => saved });
  const { unmount } = render(dialog());
  await openPage("Storage");
  expect(await screen.findByText("This storage is not reached over an encrypted connection.")).toBeTruthy();
  unmount();

  mockBackend({ saved_connection: () => ({ ...saved, address: "https://s3.example.com", plainHttp: false }) });
  render(dialog());
  await openPage("Storage");
  await screen.findByLabelText("Bucket");
  expect(screen.queryByText("This storage is not reached over an encrypted connection.")).toBeNull();
});
