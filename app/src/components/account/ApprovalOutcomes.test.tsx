import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { afterEach, expect, test, vi } from "vitest";
import App from "@/App";
import { APPROVALS_EVENT, type ApprovalRequest } from "@/lib/accountApi";
import { signedIn, SIX_WORDS } from "@/test/account";
import { mockBackend, type Call, type Handlers } from "@/test/backend";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

const NAME = "Ana's MacBook Air";
const NOT_YOU = "If it was not you, use Log out other Macs in Settings.";
const UNCONFIRMED =
  "It could not be confirmed that it arrived. This window shows what the service says. You can press Approve or Deny again.";

/** A new Mac waiting for an answer, ending in ten minutes unless said otherwise. */
function request(overrides: Partial<ApprovalRequest> = {}): ApprovalRequest {
  return {
    id: "request-1",
    name: NAME,
    createdAt: new Date().toISOString(),
    expiresAt: new Date(Date.now() + 600_000).toISOString(),
    mismatch: false,
    failedTries: 0,
    state: "waiting",
    answeredHere: false,
    ...overrides,
  };
}

/** What the service lists, and the way to change it: the same list answers the polls and the immediate refreshes. */
class Service {
  listed: ApprovalRequest[];
  constructor(listed: ApprovalRequest[] = [request()]) {
    this.listed = listed;
  }
  /** Lists these requests from now on and tells the window by event, as the service does. */
  async serve(requests: ApprovalRequest[]) {
    this.listed = requests;
    await act(async () => {
      await emit(APPROVALS_EVENT, requests);
    });
  }
}

/** Starts the app on a signed-in Mac whose service lists what `service` says, with extra commands answered by `handlers`. */
function launch(service: Service, handlers: Handlers = {}) {
  return mockBackend({
    stage: () => "ready",
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => signedIn(),
    account_approvals: () => service.listed,
    ...handlers,
  });
}

/** How many times the Mac asked the service for the waiting requests. */
function polls(calls: Call[]) {
  return calls.filter((call) => call.command === "account_approvals").length;
}

/** What Rust does when an approval is taken: the request is listed as answered, the event may come before the command resolves. */
function answering(service: Service, state: ApprovalRequest["state"] = "answered") {
  return async () => {
    // The request keeps the tries it has when the service takes the answer.
    const { failedTries = 0, mismatch = false } = service.listed[0] ?? {};
    service.listed = [request({ state, failedTries, mismatch, answeredHere: true })];
    await emit(APPROVALS_EVENT, service.listed);
    return null;
  };
}

/** The approval dialog, once it is open. */
async function sheet() {
  return screen.findByRole("dialog", { name: "A new Mac wants to sign in" });
}

/** Types the six words and presses Approve. */
function approve(dialog: HTMLElement, words = SIX_WORDS.join(" ")) {
  fireEvent.change(within(dialog).getByLabelText("The six words on the new Mac"), { target: { value: words } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Approve" }));
}

/** The names of the buttons the dialog offers. */
function buttons(dialog: HTMLElement) {
  return within(dialog)
    .getAllByRole("button")
    .map((button) => button.textContent);
}

afterEach(() => {
  vi.useRealTimers();
});

test("waiting: the words, Approve, Deny and Later, and the tries left once a try failed", async () => {
  launch(new Service([request({ mismatch: true, failedTries: 1 })]));
  render(<App />);

  const dialog = await sheet();

  expect(buttons(dialog)).toEqual(["Deny", "Later", "Approve"]);
  expect(within(dialog).getByText(/The words typed did not match the ones shown\. 4 tries left\./)).toBeTruthy();
  expect(within(dialog).getByText(`It calls itself “${NAME}”`)).toBeTruthy();
});

test("answered, with nothing sent from here: told so, with the Log out line, and only Close", async () => {
  const service = new Service();
  launch(service);
  render(<App />);
  const dialog = await sheet();

  await service.serve([request({ state: "answered" })]);

  expect(
    await within(dialog).findByText("This request was answered. Waiting for the new Mac to confirm it…"),
  ).toBeTruthy();
  expect(within(dialog).getByText(NOT_YOU)).toBeTruthy();
  expect(buttons(dialog)).toEqual(["Close"]);
  expect(within(dialog).queryByText(/Nothing changed/)).toBeNull();
});

test("a request that is only listed as answered never opens a dialog", async () => {
  launch(new Service([request({ state: "answered" })]));
  render(<App />);
  await screen.findByRole("heading", { name: "Archives" });
  await act(async () => {});

  expect(screen.queryByRole("dialog")).toBeNull();
});

test("taken, with nothing sent from here: the new Mac was let in, as a note and never as a success", async () => {
  const service = new Service();
  launch(service);
  render(<App />);
  const dialog = await sheet();

  await service.serve([request({ state: "taken", name: "" })]);

  const line = await within(dialog).findByText("The new Mac was let in.");
  expect(line.closest("p")?.getAttribute("role")).toBeNull();
  expect(within(dialog).getByText(NOT_YOU)).toBeTruthy();
  expect(within(dialog).queryByText(/Approved/)).toBeNull();
  expect(within(dialog).queryByText(/Nothing changed/)).toBeNull();
  expect(within(dialog).getByText(`It calls itself “${NAME}”`)).toBeTruthy();
  expect(buttons(dialog)).toEqual(["Close"]);
});

test("failed: the request ended after too many wrong words, with only Close", async () => {
  const service = new Service();
  launch(service);
  render(<App />);
  const dialog = await sheet();

  await service.serve([request({ state: "failed", mismatch: true, failedTries: 5 })]);

  expect(await within(dialog).findByText("This request ended after too many wrong tries.")).toBeTruthy();
  expect(buttons(dialog)).toEqual(["Close"]);
});

test("a request with no tries left is never opened by itself", async () => {
  launch(new Service([request({ state: "failed", mismatch: true, failedTries: 5 })]));
  render(<App />);
  await screen.findByRole("heading", { name: "Archives" });
  await act(async () => {});

  expect(screen.queryByRole("dialog")).toBeNull();
});

test("gone: it is no longer waiting, and nothing says which of the reasons it was, time up or not", async () => {
  const service = new Service([request({ expiresAt: new Date(Date.now() - 1_000).toISOString() })]);
  launch(service);
  render(<App />);
  const dialog = await sheet();

  await service.serve([]);

  const line = await within(dialog).findByText("This request is no longer waiting.");
  expect(line.textContent).not.toMatch(/denied|time|24 words/);
  expect(buttons(dialog)).toEqual(["Close"]);
});

test("the answer is listed as answered before approve resolves, the event first: Sent, with only Close, then Approved when taken", async () => {
  const service = new Service();
  launch(service, { account_approve: answering(service) });
  render(<App />);
  const dialog = await sheet();

  approve(dialog);

  expect(await within(dialog).findByText("Sent. Waiting for the new Mac to confirm the words…")).toBeTruthy();
  expect(buttons(dialog)).toEqual(["Close"]);
  expect(within(dialog).queryByText(/This request was answered/)).toBeNull();
  await service.serve([request({ state: "taken", name: "", answeredHere: true })]);
  const approved = await within(dialog).findByText("Approved. The new Mac is opening your account.");
  expect(approved.closest("[role=status]")).not.toBeNull();
  expect(within(dialog).queryByText(NOT_YOU)).toBeNull();
});

test("the list is older than the answer: still waiting after approve resolves counts as sent until a newer list comes", async () => {
  launch(new Service(), { account_approve: () => null });
  render(<App />);
  const dialog = await sheet();

  approve(dialog);

  expect(await within(dialog).findByText(/^Sent\./)).toBeTruthy();
  expect(buttons(dialog)).toEqual(["Close"]);
});

test("a newer list that says waiting ends the Sent that an older list left standing", async () => {
  const service = new Service();
  launch(service, { account_approve: () => null });
  render(<App />);
  const dialog = await sheet();
  approve(dialog);
  await within(dialog).findByText(/^Sent\./);

  await service.serve([request({ mismatch: true, failedTries: 1 })]);

  expect(await within(dialog).findByText(/4 tries left/)).toBeTruthy();
  expect(buttons(dialog)).toEqual(["Deny", "Later", "Approve"]);
});

test("a request that leaves the list after it was sent is called gone and never approved", async () => {
  const service = new Service();
  launch(service, { account_approve: answering(service) });
  render(<App />);
  const dialog = await sheet();
  approve(dialog);
  await within(dialog).findByText(/^Sent\./);

  await service.serve([]);

  expect(await within(dialog).findByText(/no longer waiting/)).toBeTruthy();
  expect(within(dialog).queryByText(/Approved/)).toBeNull();
});

test("a wrong typing after Sent returns the list to waiting with a try counted: the words come back with the tries left", async () => {
  const service = new Service();
  launch(service, { account_approve: answering(service) });
  render(<App />);
  const dialog = await sheet();
  approve(dialog, "ocean maple river candy forest forest");
  await within(dialog).findByText(/^Sent\./);

  await service.serve([request({ mismatch: true, failedTries: 1 })]);

  expect(await within(dialog).findByText(/4 tries left/)).toBeTruthy();
  expect(buttons(dialog)).toEqual(["Deny", "Later", "Approve"]);
  expect((within(dialog).getByLabelText("The six words on the new Mac") as HTMLTextAreaElement).value).toBe("");
  approve(dialog);
  expect(await within(dialog).findByText(/^Sent\./)).toBeTruthy();
});

test("an answer whose reply was lost but arrived: the list itself says it is this Mac's answer, and that is Sent", async () => {
  const service = new Service();
  const calls = launch(service, {
    account_approve: () => {
      service.listed = [request({ state: "answered", answeredHere: true })];
      throw { code: "no_answer" };
    },
  });
  render(<App />);
  const dialog = await sheet();
  const before = polls(calls);

  approve(dialog);

  // The list is read again at once and itself says answered by this Mac: that is Sent, and the notice goes with the change.
  expect(await within(dialog).findByText(/^Sent\./)).toBeTruthy();
  expect(polls(calls)).toBeGreaterThan(before);
  expect(within(dialog).queryByText(UNCONFIRMED)).toBeNull();
  expect(within(dialog).queryByText(NOT_YOU)).toBeNull();
  await service.serve([request({ state: "taken", name: "", answeredHere: true })]);
  expect(await within(dialog).findByText("Approved. The new Mac is opening your account.")).toBeTruthy();
});

test("an answer whose reply was lost and did not arrive: the notice, the words kept, and Approve can be pressed again", async () => {
  const service = new Service();
  let presses = 0;
  const calls = launch(service, {
    account_approve: () => {
      presses += 1;
      if (presses === 1) throw { code: "no_answer" };
      return answering(service)();
    },
  });
  render(<App />);
  const dialog = await sheet();
  const before = polls(calls);

  approve(dialog);

  expect(await within(dialog).findByText(UNCONFIRMED)).toBeTruthy();
  expect(polls(calls)).toBeGreaterThan(before);
  expect((within(dialog).getByLabelText("The six words on the new Mac") as HTMLTextAreaElement).value).toBe(
    SIX_WORDS.join(" "),
  );
  fireEvent.click(within(dialog).getByRole("button", { name: "Approve" }));
  expect(await within(dialog).findByText(/^Sent\./)).toBeTruthy();
  expect(within(dialog).queryByText(UNCONFIRMED)).toBeNull();
});

test("wrong 24 words on the new Mac cost a try and leave the answer this Mac's: still Sent, and later Approved", async () => {
  const service = new Service();
  launch(service, { account_approve: answering(service) });
  render(<App />);
  const dialog = await sheet();
  approve(dialog);
  await within(dialog).findByText(/^Sent\./);

  await service.serve([request({ state: "answered", failedTries: 1, mismatch: false, answeredHere: true })]);

  expect(within(dialog).getByText(/^Sent\./)).toBeTruthy();
  expect(within(dialog).queryByText(/did not match/)).toBeNull();
  await service.serve([request({ state: "taken", failedTries: 2, name: "", answeredHere: true })]);
  expect(await within(dialog).findByText("Approved. The new Mac is opening your account.")).toBeTruthy();
});

test("another Mac's answer at more tries stays neutral, and its taken is only that the new Mac was let in", async () => {
  const service = new Service();
  launch(service);
  render(<App />);
  const dialog = await sheet();

  await service.serve([request({ state: "answered", failedTries: 1 })]);
  expect(await within(dialog).findByText(/^This request was answered\./)).toBeTruthy();
  await service.serve([request({ state: "taken", failedTries: 2, name: "" })]);

  expect(await within(dialog).findByText("The new Mac was let in.")).toBeTruthy();
  expect(within(dialog).queryByText(/Approved/)).toBeNull();
});

test("a wrong six-word proof drops the answer: the list says waiting with answeredHere false, and the words are back", async () => {
  const service = new Service();
  launch(service, { account_approve: answering(service) });
  render(<App />);
  const dialog = await sheet();
  approve(dialog);
  await within(dialog).findByText(/^Sent\./);

  await service.serve([request({ failedTries: 1, mismatch: true, answeredHere: false })]);

  expect(await within(dialog).findByText(/4 tries left/)).toBeTruthy();
  expect(buttons(dialog)).toEqual(["Deny", "Later", "Approve"]);
});

test("failed says only what is true of both kinds of wrong try, and the words did not match appears only while waiting", async () => {
  const service = new Service([request({ mismatch: true, failedTries: 4 })]);
  launch(service);
  render(<App />);
  const dialog = await sheet();
  expect(within(dialog).getByText(/did not match/)).toBeTruthy();

  await service.serve([request({ state: "failed", failedTries: 5, mismatch: true })]);

  expect(await within(dialog).findByText("This request ended after too many wrong tries.")).toBeTruthy();
  expect(within(dialog).queryByText(/did not match/)).toBeNull();
});

test("a refusal whose reply was lost but arrived: the request is gone from the list, and the window says so", async () => {
  const service = new Service();
  launch(service, {
    account_deny: () => {
      service.listed = [];
      throw { code: "no_answer" };
    },
  });
  render(<App />);
  const dialog = await sheet();

  fireEvent.click(within(dialog).getByRole("button", { name: "Deny" }));

  expect(await within(dialog).findByText("This request is no longer waiting.")).toBeTruthy();
  expect(within(dialog).queryByText(/Sent|Approved/)).toBeNull();
});

test("a refusal whose reply was lost and did not arrive: the notice, and Deny can be pressed again", async () => {
  const service = new Service();
  let presses = 0;
  launch(service, {
    account_deny: () => {
      presses += 1;
      if (presses === 1) throw { code: "no_answer" };
      return null;
    },
  });
  render(<App />);
  const dialog = await sheet();

  fireEvent.click(within(dialog).getByRole("button", { name: "Deny" }));
  expect(await within(dialog).findByText(UNCONFIRMED)).toBeTruthy();
  expect(within(dialog).getByLabelText("The six words on the new Mac")).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Deny" }));

  await waitFor(() => expect(screen.queryByRole("dialog", { name: "A new Mac wants to sign in" })).toBeNull());
});

const UNREAD = "This request is no longer waiting. What became of it could not be read yet.";

test("a refusal as already answered concludes nothing: the neutral view, until a list read after it decides", async () => {
  const service = new Service();
  const calls = launch(service, {
    account_approve: () => {
      service.listed = [request({ state: "answered" })];
      throw { code: "already_answered" };
    },
  });
  render(<App />);
  const dialog = await sheet();
  const before = polls(calls);

  approve(dialog);

  // The reading that follows the refusal says answered, and then that decides.
  expect(
    await within(dialog).findByText("This request was answered. Waiting for the new Mac to confirm it…"),
  ).toBeTruthy();
  expect(polls(calls)).toBeGreaterThan(before);
  expect(within(dialog).queryByText(/Nothing changed|Sent/)).toBeNull();
  await service.serve([request({ state: "taken", name: "" })]);
  expect(await within(dialog).findByText("The new Mac was let in.")).toBeTruthy();
});

test("a reading that started before the refusal does not count: the neutral view stays until one read after it", async () => {
  const service = new Service();
  let release: (requests: ApprovalRequest[]) => void = () => {};
  let calls = 0;
  mockBackend({
    stage: () => "ready",
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => signedIn(),
    account_approvals: () => {
      calls += 1;
      // The second read is slow and carries what was listed before the refusal; the third is the one after it.
      if (calls === 2) return new Promise((resolve) => (release = resolve));
      return calls === 1 ? service.listed : [request({ state: "answered" })];
    },
    account_approve: () => {
      throw { code: "already_answered" };
    },
  });
  render(<App />);
  const dialog = await sheet();
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(calls).toBe(2);

  approve(dialog);
  await within(dialog)
    .findByText(UNREAD)
    .catch(() => undefined);
  await act(async () => release([request()]));

  // The late reading would have put the words back; it is dropped, and the one read after the refusal says answered.
  expect(await within(dialog).findByText(/^This request was answered\./)).toBeTruthy();
  expect(within(dialog).queryByRole("button", { name: "Approve" })).toBeNull();
});

test("a refusal as already answered shows the neutral sentence while nothing newer is read", async () => {
  const service = new Service();
  let reads = 0;
  launch(service, {
    account_approvals: () => {
      reads += 1;
      return reads === 1 ? service.listed : new Promise(() => {});
    },
    account_approve: () => {
      throw { code: "already_answered" };
    },
  });
  render(<App />);
  const dialog = await sheet();

  approve(dialog);

  expect(await within(dialog).findByText(UNREAD)).toBeTruthy();
  expect(buttons(dialog)).toEqual(["Close"]);
  expect(within(dialog).queryByText(/Nothing changed|Sent|Approved|answered\./)).toBeNull();
});

test("a refusal as ended is the same neutral view, and the list read after it decides", async () => {
  const service = new Service();
  let reads = 0;
  launch(service, {
    account_approvals: () => {
      reads += 1;
      return reads === 1 ? service.listed : [];
    },
    account_approve: () => {
      throw { code: "approval_ended" };
    },
  });
  render(<App />);
  const dialog = await sheet();

  approve(dialog);

  expect(await within(dialog).findByText("This request is no longer waiting.")).toBeTruthy();
});

test("a refusal as already answered that the list read after it does not bear out lets the words come back", async () => {
  const service = new Service();
  launch(service, {
    account_approve: () => {
      throw { code: "already_answered" };
    },
  });
  render(<App />);
  const dialog = await sheet();

  approve(dialog);

  await waitFor(() => expect(buttons(dialog)).toEqual(["Deny", "Later", "Approve"]));
});

test("any other refusal is only a notice, with its own sentence, and the words stay", async () => {
  launch(new Service(), {
    account_approve: () => {
      throw { code: "unreachable" };
    },
  });
  render(<App />);
  const dialog = await sheet();

  approve(dialog);

  expect(await within(dialog).findByText("The account service cannot be reached. Nothing was changed.")).toBeTruthy();
  expect(buttons(dialog)).toEqual(["Deny", "Later", "Approve"]);
  expect((within(dialog).getByLabelText("The six words on the new Mac") as HTMLTextAreaElement).value).toBe(
    SIX_WORDS.join(" "),
  );
});

test("the notice goes when the owner types, and when the listed state or the tries change", async () => {
  const service = new Service();
  launch(service, {
    account_deny: () => {
      throw { code: "unreachable" };
    },
  });
  render(<App />);
  const dialog = await sheet();
  const sentence = "The account service cannot be reached. Nothing was changed.";
  fireEvent.click(within(dialog).getByRole("button", { name: "Deny" }));
  await within(dialog).findByText(sentence);

  fireEvent.change(within(dialog).getByLabelText("The six words on the new Mac"), { target: { value: "ocean" } });
  expect(within(dialog).queryByText(sentence)).toBeNull();

  fireEvent.click(within(dialog).getByRole("button", { name: "Deny" }));
  await within(dialog).findByText(sentence);
  await service.serve([request({ mismatch: true, failedTries: 1 })]);
  expect(within(dialog).queryByText(sentence)).toBeNull();
});

test("a word that is not a recovery word is named before anything is sent", async () => {
  const service = new Service();
  const calls = launch(service, { account_approve: () => null });
  render(<App />);
  const dialog = await sheet();

  approve(dialog, "ocean maple rivar candy forest anchor");

  expect(
    await within(dialog).findByText("Word 3 is not one of the recovery words. Check how it is spelled."),
  ).toBeTruthy();
  expect(calls.some((call) => call.command === "account_approve")).toBe(false);
});

test("a denied request closes the dialog at once", async () => {
  launch(new Service(), { account_deny: () => null });
  render(<App />);
  const dialog = await sheet();

  fireEvent.click(within(dialog).getByRole("button", { name: "Deny" }));

  await waitFor(() => expect(screen.queryByRole("dialog", { name: "A new Mac wants to sign in" })).toBeNull());
});

test("Later puts the request off: it comes back only when another try is counted while it is waiting", async () => {
  const service = new Service();
  launch(service);
  render(<App />);
  const dialog = await sheet();
  fireEvent.click(within(dialog).getByRole("button", { name: "Later" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "A new Mac wants to sign in" })).toBeNull());

  await service.serve([request()]);
  expect(screen.queryByRole("dialog", { name: "A new Mac wants to sign in" })).toBeNull();
  await service.serve([request({ state: "answered" })]);
  expect(screen.queryByRole("dialog", { name: "A new Mac wants to sign in" })).toBeNull();
  await service.serve([request({ mismatch: true, failedTries: 1 })]);

  expect(await sheet()).toBeTruthy();
});

test("Close on an answered request is not undone by the list still saying so", async () => {
  const service = new Service();
  launch(service);
  render(<App />);
  const dialog = await sheet();
  await service.serve([request({ state: "answered" })]);
  fireEvent.click(await within(dialog).findByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "A new Mac wants to sign in" })).toBeNull());

  await service.serve([request({ state: "answered" })]);

  expect(screen.queryByRole("dialog", { name: "A new Mac wants to sign in" })).toBeNull();
});

test("the open request is never swapped for another in place, and the next opens once it is closed", async () => {
  const service = new Service([request(), request({ id: "request-2", name: "Office iMac" })]);
  launch(service);
  render(<App />);
  const dialog = await sheet();

  await service.serve([request({ id: "request-2", name: "Office iMac" })]);

  expect(within(dialog).getByText(`It calls itself “${NAME}”`)).toBeTruthy();
  expect(within(dialog).queryByText("It calls itself “Office iMac”")).toBeNull();
  fireEvent.click(await within(dialog).findByRole("button", { name: "Close" }));
  expect(await screen.findByText("It calls itself “Office iMac”")).toBeTruthy();
});

test("a click outside the dialog never dismisses it, and Escape does", async () => {
  launch(new Service());
  render(<App />);
  const dialog = await sheet();

  fireEvent.pointerDown(document.body);
  fireEvent.click(document.body);
  expect(screen.getByRole("dialog", { name: "A new Mac wants to sign in" })).toBeTruthy();
  fireEvent.keyDown(dialog, { key: "Escape" });

  await waitFor(() => expect(screen.queryByRole("dialog", { name: "A new Mac wants to sign in" })).toBeNull());
});

test("words typed here are not wiped when a typing on another Mac is counted", async () => {
  const service = new Service([request({ mismatch: true, failedTries: 1 })]);
  launch(service);
  render(<App />);
  const dialog = await sheet();
  fireEvent.change(within(dialog).getByLabelText("The six words on the new Mac"), { target: { value: "ocean maple" } });

  await service.serve([request({ mismatch: true, failedTries: 2 })]);

  expect((within(dialog).getByLabelText("The six words on the new Mac") as HTMLTextAreaElement).value).toBe(
    "ocean maple",
  );
  expect(within(dialog).getByText(/3 tries left/)).toBeTruthy();
});

test("taken is final: a later reading that lists the request as waiting or not at all changes nothing, and so is approved", async () => {
  const service = new Service();
  launch(service, { account_approve: answering(service) });
  render(<App />);
  const dialog = await sheet();
  approve(dialog);
  await within(dialog).findByText(/^Sent\./);
  await service.serve([request({ state: "taken", name: "", answeredHere: true })]);
  await within(dialog).findByText("Approved. The new Mac is opening your account.");

  await service.serve([]);
  expect(within(dialog).getByText("Approved. The new Mac is opening your account.")).toBeTruthy();
  await service.serve([request()]);
  expect(within(dialog).getByText("Approved. The new Mac is opening your account.")).toBeTruthy();
  expect(buttons(dialog)).toEqual(["Close"]);
});

test("taken by another Mac is final too, with its own sentence", async () => {
  const service = new Service();
  launch(service);
  render(<App />);
  const dialog = await sheet();
  await service.serve([request({ state: "taken", name: "" })]);
  await within(dialog).findByText("The new Mac was let in.");

  await service.serve([request({ state: "answered" })]);

  expect(within(dialog).getByText("The new Mac was let in.")).toBeTruthy();
});

test("gone and failed are final: a stale reading that lists the request again does not undo them", async () => {
  const service = new Service();
  launch(service);
  render(<App />);
  const dialog = await sheet();
  await service.serve([]);
  await within(dialog).findByText("This request is no longer waiting.");

  await service.serve([request()]);

  expect(within(dialog).getByText("This request is no longer waiting.")).toBeTruthy();
  expect(buttons(dialog)).toEqual(["Close"]);
});

test("reopening starts over: a request closed as gone comes back only when it is waiting with another try", async () => {
  const service = new Service();
  launch(service);
  render(<App />);
  const dialog = await sheet();
  await service.serve([]);
  fireEvent.click(await within(dialog).findByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "A new Mac wants to sign in" })).toBeNull());

  // An older listing of the same request, as a late poll or an event can bring.
  await service.serve([request()]);
  expect(screen.queryByRole("dialog", { name: "A new Mac wants to sign in" })).toBeNull();
  await service.serve([request({ mismatch: true, failedTries: 1 })]);

  const again = await sheet();
  expect(buttons(again)).toEqual(["Deny", "Later", "Approve"]);
});

test("a reading of the list that started before an Approve was sent is never applied, even when it arrives while the Approve is in flight", async () => {
  const service = new Service();
  let release: (requests: ApprovalRequest[]) => void = () => {};
  let accept: (value: null) => void = () => {};
  let calls = 0;
  mockBackend({
    stage: () => "ready",
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => signedIn(),
    account_approvals: () => {
      calls += 1;
      if (calls === 2) return new Promise((resolve) => (release = resolve));
      return service.listed;
    },
    account_approve: () => new Promise((resolve) => (accept = resolve)),
  });
  render(<App />);
  const dialog = await sheet();
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  approve(dialog);

  // The slow reading started before the Approve was sent and says the request is not listed at all.
  await act(async () => release([]));
  await act(async () => accept(null));

  expect(await within(dialog).findByText(/^Sent\./)).toBeTruthy();
  expect(within(dialog).queryByText("This request is no longer waiting.")).toBeNull();
});

test("the words are cleared whenever the dialog shows anything but the field", async () => {
  const service = new Service();
  launch(service);
  render(<App />);
  const dialog = await sheet();
  fireEvent.change(within(dialog).getByLabelText("The six words on the new Mac"), {
    target: { value: "ocean maple river" },
  });

  await service.serve([request({ state: "answered" })]);
  await within(dialog).findByText(/^This request was answered\./);
  expect(within(dialog).queryByLabelText("The six words on the new Mac")).toBeNull();
  await service.serve([request({ state: "waiting", mismatch: true, failedTries: 1 })]);

  // The view is final once it was answered; a request that comes back waiting is a new dialog, with empty words.
  expect(screen.queryByDisplayValue("ocean maple river")).toBeNull();
});

test("a word that is not a recovery word is marked on the field, with its message linked, and not as a command notice", async () => {
  launch(new Service());
  render(<App />);
  const dialog = await sheet();

  approve(dialog, "ocean maple rivar candy forest anchor");

  const field = within(dialog).getByLabelText("The six words on the new Mac");
  await waitFor(() => expect(field.getAttribute("aria-invalid")).toBe("true"));
  const message = document.getElementById(field.getAttribute("aria-describedby") ?? "");
  expect(message?.textContent).toBe("Word 3 is not one of the recovery words. Check how it is spelled.");
});

test("the message region is one element, there before its text changes, and the outcome appears inside it", async () => {
  const service = new Service();
  launch(service);
  render(<App />);
  const dialog = await sheet();
  const region = dialog.querySelector("[role=status]") as HTMLElement;
  expect(region).not.toBeNull();
  expect(region.textContent).toBe("");

  await service.serve([request({ state: "taken", name: "" })]);

  await within(region).findByText("The new Mac was let in.");
  expect(dialog.querySelector("[role=status]")).toBe(region);
  expect(dialog.querySelectorAll("[role=status], [role=alert]")).toHaveLength(1);
});

test("a list that lands between the press and the refusal does not end the neutral view when the reading after the refusal fails", async () => {
  let reads = 0;
  let refuse: (failure: unknown) => void = () => {};
  mockBackend({
    stage: () => "ready",
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => signedIn(),
    account_approvals: () => {
      reads += 1;
      // The reading after the refusal fails: nothing newer is ever listed.
      if (reads >= 3) throw "unreachable";
      return [request()];
    },
    account_approve: () => new Promise((_, reject) => (refuse = reject)),
  });
  render(<App />);
  const dialog = await sheet();
  approve(dialog);

  // A reading that began after the press lands before the refusal does.
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  await waitFor(() => expect(reads).toBe(2));
  await act(async () => refuse({ code: "already_answered" }));

  expect(await within(dialog).findByText(UNREAD)).toBeTruthy();
  expect(buttons(dialog)).toEqual(["Close"]);
});

test("while a command is in flight a final listing is not taken for the outcome: the log out line is never shown after the owner's own approval", async () => {
  const service = new Service();
  let accept: (value: null) => void = () => {};
  launch(service, { account_approve: () => new Promise((resolve) => (accept = resolve)) });
  render(<App />);
  const dialog = await sheet();
  approve(dialog);

  // The new Mac took the key between the service's answer and the reply: the list says taken before approve resolves.
  await service.serve([request({ state: "taken", name: "", answeredHere: true })]);

  expect(within(dialog).queryByText(/Log out other Macs/)).toBeNull();
  expect(within(dialog).queryByText("The new Mac was let in.")).toBeNull();
  await act(async () => accept(null));
  expect(await within(dialog).findByText("Approved. The new Mac is opening your account.")).toBeTruthy();
  expect(within(dialog).queryByText(/Log out other Macs/)).toBeNull();
});

test("a final listing seen while a command is in flight is decided when it settles, also for a refusal", async () => {
  const service = new Service();
  let refuse: (failure: unknown) => void = () => {};
  launch(service, { account_approve: () => new Promise((_, reject) => (refuse = reject)) });
  render(<App />);
  const dialog = await sheet();
  approve(dialog);
  await service.serve([request({ state: "taken", name: "" })]);

  await act(async () => refuse({ code: "unreachable" }));

  expect(await within(dialog).findByText("The new Mac was let in.")).toBeTruthy();
});

test("a wrong six-word proof counted before approve resolved shows the words again with the tries left, not Sent", async () => {
  const service = new Service();
  let accept: (value: null) => void = () => {};
  launch(service, { account_approve: () => new Promise((resolve) => (accept = resolve)) });
  render(<App />);
  const dialog = await sheet();
  approve(dialog, "ocean maple river candy forest forest");

  // The new Mac's proof failed and the list says so, then the answer reaches this Mac.
  await service.serve([request({ mismatch: true, failedTries: 1, answeredHere: false })]);
  await act(async () => accept(null));

  expect(await within(dialog).findByText(/4 tries left/)).toBeTruthy();
  expect(buttons(dialog)).toEqual(["Deny", "Later", "Approve"]);
  expect(within(dialog).queryByText(/^Sent\./)).toBeNull();
});

test("the words are cleared when Approve is accepted, even when the view stays on the field", async () => {
  const service = new Service();
  let accept: (value: null) => void = () => {};
  launch(service, { account_approve: () => new Promise((resolve) => (accept = resolve)) });
  render(<App />);
  const dialog = await sheet();
  approve(dialog, "ocean maple river candy forest forest");
  await service.serve([request({ mismatch: true, failedTries: 1 })]);

  await act(async () => accept(null));

  await within(dialog).findByText(/4 tries left/);
  expect((within(dialog).getByLabelText("The six words on the new Mac") as HTMLTextAreaElement).value).toBe("");
});
