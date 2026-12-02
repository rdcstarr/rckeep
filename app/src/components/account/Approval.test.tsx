import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { afterEach, expect, test, vi } from "vitest";
import App from "@/App";
import { APPROVALS_EVENT, type ApprovalRequest } from "@/lib/accountApi";
import { APPROVALS_EVERY_MS } from "@/hooks/useApprovals";
import { signedIn, SIX_WORDS } from "@/test/account";
import { mockBackend, type Handlers } from "@/test/backend";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

/** A new Mac waiting for an answer. */
function request(overrides: Partial<ApprovalRequest> = {}): ApprovalRequest {
  return {
    id: "request-1",
    name: "Ana's MacBook Air",
    createdAt: new Date().toISOString(),
    expiresAt: new Date(Date.now() + 600_000).toISOString(),
    mismatch: false,
    failedTries: 0,
    state: "waiting",
    answeredHere: false,
    ...overrides,
  };
}

/** Starts the app on a signed-in Mac that has `waiting` requests, with extra commands answered by `handlers`. */
function launch(waiting: ApprovalRequest[], handlers: Handlers = {}, account = signedIn()) {
  return mockBackend({
    stage: () => "ready",
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => account,
    account_approvals: () => waiting,
    ...handlers,
  });
}

/** The approval dialog, once it is open. */
async function sheet() {
  return screen.findByRole("dialog", { name: "A new Mac wants to sign in" });
}

/** Types the words into the dialog's one field. */
function typeWords(dialog: HTMLElement, words: string) {
  fireEvent.change(within(dialog).getByLabelText("The six words on the new Mac"), { target: { value: words } });
}

afterEach(() => {
  vi.useRealTimers();
});

test("a new Mac waiting: the dialog names it, says when it asked, and tells to type only words shown on a Mac in front of you", async () => {
  launch([request()]);
  render(<App />);

  const dialog = await sheet();

  expect(within(dialog).getByText("It calls itself “Ana's MacBook Air”")).toBeTruthy();
  expect(within(dialog).getByText(/^Today at /)).toBeTruthy();
  expect(
    within(dialog).getByText("Type only words shown on a Mac in front of you, never words somebody sent you."),
  ).toBeTruthy();
  expect(within(dialog).getByRole("button", { name: "Deny" })).toBeTruthy();
  expect((within(dialog).getByRole("button", { name: "Approve" }) as HTMLButtonElement).disabled).toBe(true);
});

test("a name the app left out is said not to be shown, instead of an empty line", async () => {
  launch([request({ name: "" })]);
  render(<App />);

  const dialog = await sheet();

  expect(
    within(dialog).getByText("It gives no name that can be shown."),
  ).toBeTruthy();
  expect(within(dialog).queryByText(/It calls itself/)).toBeNull();
});

test("a time that is not a date leaves the date out and the window standing", async () => {
  launch([request({ createdAt: "not a date" })]);
  render(<App />);

  const dialog = await sheet();

  expect(within(dialog).getByText("It calls itself “Ana's MacBook Air”")).toBeTruthy();
  expect(within(dialog).queryByText(/^Today at /)).toBeNull();
});

test("approved: the six words are accepted with spaces, commas, line breaks and any case, and the key is handed over", async () => {
  const calls = launch([request()], { account_approve: () => null });
  render(<App />);
  const dialog = await sheet();

  typeWords(dialog, "OCEAN, Maple\nriver  candy,forest\n\nanchor");
  fireEvent.click(within(dialog).getByRole("button", { name: "Approve" }));

  expect(await within(dialog).findByText("Sent. Waiting for the new Mac to confirm the words…")).toBeTruthy();
  expect(calls.find((call) => call.command === "account_approve")?.args).toEqual({
    id: "request-1",
    words: "OCEAN, Maple\nriver  candy,forest\n\nanchor",
  });
  // The typed words are not kept once they are sent.
  expect(screen.queryByDisplayValue(/ocean/i)).toBeNull();
});

test("once the new Mac has the key the request is listed as answered and then as taken, and the dialog says the new Mac is in", async () => {
  launch([request()], {
    account_approve: async () => {
      await emit(APPROVALS_EVENT, [request({ state: "answered", answeredHere: true })]);
      return null;
    },
  });
  render(<App />);
  const dialog = await sheet();
  typeWords(dialog, SIX_WORDS.join(" "));
  fireEvent.click(within(dialog).getByRole("button", { name: "Approve" }));
  await within(dialog).findByText(/^Sent\./);

  await act(async () => {
    await emit(APPROVALS_EVENT, [request({ state: "taken", name: "", answeredHere: true })]);
  });

  expect(await within(dialog).findByText("Approved. The new Mac is opening your account.")).toBeTruthy();
});

test("a word that is not a recovery word is named before anything is sent", async () => {
  const calls = launch([request()]);
  render(<App />);
  const dialog = await sheet();

  typeWords(dialog, "ocean maple rivar candy forest anchor");
  fireEvent.click(within(dialog).getByRole("button", { name: "Approve" }));

  expect(
    await within(dialog).findByText("Word 3 is not one of the recovery words. Check how it is spelled."),
  ).toBeTruthy();
  expect(calls.some((call) => call.command === "account_approve")).toBe(false);
});

test("too few words are refused with the count", async () => {
  launch([request()]);
  render(<App />);
  const dialog = await sheet();

  typeWords(dialog, "ocean maple river candy forest");
  fireEvent.click(within(dialog).getByRole("button", { name: "Approve" }));

  expect(await within(dialog).findByText("5 of 6 words typed. Type all 6.")).toBeTruthy();
});

test("wrong words: the request comes back marked, the dialog says the words did not match, and they can be typed again", async () => {
  launch([request()], { account_approve: () => null });
  render(<App />);
  const dialog = await sheet();
  typeWords(dialog, "ocean maple river candy forest forest");
  fireEvent.click(within(dialog).getByRole("button", { name: "Approve" }));
  await within(dialog).findByText(/^Sent\./);

  await act(async () => {
    await emit(APPROVALS_EVENT, [request({ mismatch: true, failedTries: 1 })]);
  });

  expect(await within(dialog).findByText("The words typed did not match the ones shown. 4 tries left.")).toBeTruthy();
  const field = within(dialog).getByLabelText("The six words on the new Mac") as HTMLTextAreaElement;
  expect(field.value).toBe("");
  typeWords(dialog, SIX_WORDS.join(" "));
  expect((within(dialog).getByRole("button", { name: "Approve" }) as HTMLButtonElement).disabled).toBe(false);
});

test("a second wrong typing is told as well as the first, with the tries left, instead of waiting for ever", async () => {
  launch([request()], { account_approve: () => null });
  render(<App />);
  const dialog = await sheet();
  /** Types wrong words, sends them, and checks the dialog says so with the tries left. */
  const wrongTry = async (failedTries: number, sentence: string) => {
    typeWords(dialog, "ocean maple river candy forest forest");
    fireEvent.click(within(dialog).getByRole("button", { name: "Approve" }));
    await within(dialog).findByText(/^Sent\./);
    await act(async () => {
      await emit(APPROVALS_EVENT, [request({ mismatch: true, failedTries })]);
    });
    expect(await within(dialog).findByText(sentence)).toBeTruthy();
    expect(within(dialog).queryByText(/^Sent\./)).toBeNull();
    expect((within(dialog).getByLabelText("The six words on the new Mac") as HTMLTextAreaElement).value).toBe("");
  };

  await wrongTry(1, "The words typed did not match the ones shown. 4 tries left.");
  await wrongTry(2, "The words typed did not match the ones shown. 3 tries left.");
  await wrongTry(4, "The words typed did not match the ones shown. One try left.");
});

test("a poll that brings the same request back while the answer is being checked does not end the wait", async () => {
  launch([request({ mismatch: true, failedTries: 1 })], { account_approve: () => null });
  render(<App />);
  const dialog = await sheet();
  typeWords(dialog, SIX_WORDS.join(" "));
  fireEvent.click(within(dialog).getByRole("button", { name: "Approve" }));
  await within(dialog).findByText(/^Sent\./);

  await act(async () => {
    await emit(APPROVALS_EVENT, [request({ mismatch: true, failedTries: 1, state: "answered", answeredHere: true })]);
  });

  expect(within(dialog).getByText(/^Sent\./)).toBeTruthy();
  expect(within(dialog).queryByText(/tries left/)).toBeNull();
});

test("answered on another Mac: approve is refused, the window says the request was answered and offers only Close, and it does not come back", async () => {
  let listed = [request()];
  launch([], {
    account_approvals: () => listed,
    account_approve: () => {
      listed = [request({ state: "answered" })];
      throw { code: "already_answered" };
    },
  });
  render(<App />);
  const dialog = await sheet();
  typeWords(dialog, SIX_WORDS.join(" "));

  fireEvent.click(within(dialog).getByRole("button", { name: "Approve" }));

  expect(await within(dialog).findByText(/^This request was answered\./)).toBeTruthy();
  expect(within(dialog).queryByRole("button", { name: "Approve" })).toBeNull();
  fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "A new Mac wants to sign in" })).toBeNull());
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(screen.queryByRole("dialog", { name: "A new Mac wants to sign in" })).toBeNull();
});

test("a request that ended while it was open says it is no longer waiting", async () => {
  let listed = [request()];
  launch([], {
    account_approvals: () => listed,
    account_approve: () => {
      listed = [];
      throw { code: "approval_ended" };
    },
  });
  render(<App />);
  const dialog = await sheet();
  typeWords(dialog, SIX_WORDS.join(" "));

  fireEvent.click(within(dialog).getByRole("button", { name: "Approve" }));

  expect(await within(dialog).findByText(/This request is no longer waiting/)).toBeTruthy();
});

test("denied: the new Mac is refused and the dialog closes", async () => {
  const calls = launch([request()], { account_deny: () => null });
  render(<App />);
  const dialog = await sheet();

  fireEvent.click(within(dialog).getByRole("button", { name: "Deny" }));

  await waitFor(() => expect(screen.queryByRole("dialog", { name: "A new Mac wants to sign in" })).toBeNull());
  expect(calls.find((call) => call.command === "account_deny")?.args).toEqual({ id: "request-1" });
});

test("Later and Escape put the request off without answering it, and the next request is shown", async () => {
  const calls = launch([request(), request({ id: "request-2", name: "Office iMac" })]);
  render(<App />);
  const dialog = await sheet();
  expect(within(dialog).getByText("It calls itself “Ana's MacBook Air”")).toBeTruthy();

  fireEvent.click(within(dialog).getByRole("button", { name: "Later" }));

  const next = await screen.findByText("It calls itself “Office iMac”");
  expect(next).toBeTruthy();
  fireEvent.keyDown(await sheet(), { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "A new Mac wants to sign in" })).toBeNull());
  expect(calls.some((call) => call.command === "account_deny" || call.command === "account_approve")).toBe(false);
});

test("a long name wraps in the dialog instead of widening it", async () => {
  const name =
    "Anastasia's very long named MacBook Pro in the office on the second floor with no spaces: AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
  launch([request({ name })]);
  render(<App />);

  const dialog = await sheet();

  expect(within(dialog).getByText(`It calls itself “${name}”`).className).toContain("break-words");
});

test("the field and the Approve button are reachable by keyboard: the field has the focus when the dialog opens", async () => {
  launch([request()]);
  render(<App />);

  const dialog = await sheet();

  expect(document.activeElement).toBe(within(dialog).getByLabelText("The six words on the new Mac"));
  const approve = within(dialog).getByRole("button", { name: "Approve" }) as HTMLButtonElement;
  expect(approve.type).toBe("submit");
});

test("a Mac that is not signed in never asks for requests", async () => {
  const calls = launch([request()], {}, { ...signedIn(), signedIn: false });
  render(<App />);
  await screen.findByRole("heading", { name: "Archives" });

  expect(calls.some((call) => call.command === "account_approvals")).toBe(false);
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("a Mac whose session ended does not ask either", async () => {
  const calls = launch([request()], {}, signedIn({ signInAgain: true }));
  render(<App />);
  await screen.findByRole("heading", { name: "Archives" });

  expect(calls.some((call) => call.command === "account_approvals")).toBe(false);
});

test("a visible window asks when it opens and every five seconds, and asks at once when it comes to the front", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const calls = launch([]);
  render(<App />);
  /** How many times the Mac has asked for the waiting requests. */
  const asked = () => calls.filter((call) => call.command === "account_approvals").length;
  await waitFor(() => expect(asked()).toBe(1));

  await act(async () => {
    await vi.advanceTimersByTimeAsync(APPROVALS_EVERY_MS + 100);
  });
  expect(asked()).toBe(2);

  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(asked()).toBe(3);
});

test("a hidden window does not ask", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const calls = launch([]);
  render(<App />);
  await waitFor(() => expect(calls.filter((call) => call.command === "account_approvals")).toHaveLength(1));
  const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");

  await act(async () => {
    await vi.advanceTimersByTimeAsync(APPROVALS_EVERY_MS * 3);
  });

  expect(calls.filter((call) => call.command === "account_approvals")).toHaveLength(1);
  visibility.mockRestore();
});

test("a request that arrives by itself opens the dialog", async () => {
  launch([]);
  render(<App />);
  await screen.findByRole("heading", { name: "Archives" });

  await act(async () => {
    await emit(APPROVALS_EVENT, [request()]);
  });

  expect(await sheet()).toBeTruthy();
});
