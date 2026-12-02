import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import JoinScreen from "@/components/JoinScreen";
import type { JoinResult } from "@/lib/api";
import { LEAVE_PROPS } from "@/test/account";
import { mockBackend } from "@/test/backend";

/** Renders the screen on a signed-in Mac with the callbacks a test is about. */
function renderJoin(props: Partial<React.ComponentProps<typeof JoinScreen>> = {}) {
  return render(
    <JoinScreen {...LEAVE_PROPS} onDone={() => {}} onSignInAgain={() => {}} onStage={() => {}} {...props} />,
  );
}

/** Pastes a text into the screen and presses the open button. */
function submit(text: string) {
  fireEvent.change(screen.getByLabelText("Recovery words"), { target: { value: text } });
  fireEvent.click(screen.getByRole("button", { name: "Open archive" }));
}

test("the button waits for a pasted text", () => {
  mockBackend({});
  renderJoin();

  expect((screen.getByRole("button", { name: "Open archive" }) as HTMLButtonElement).disabled).toBe(true);
});

test.each<[string, JoinResult, string]>([
  ["invalid words", { ok: false, reason: "invalid" }, "This is not a valid recovery text. It should be the 24 words, separated by spaces."],
  ["words of another archive", { ok: false, reason: "mismatch" }, "These words do not open this archive: it keeps the words it was made with. To use another bucket, log out and add an empty one."],
])("%s are refused with a message and nothing opens", async (_name, result, message) => {
  const onDone = vi.fn();
  mockBackend({ join_archive: () => result });
  renderJoin({ onDone });

  submit("some words");

  expect(await screen.findByText(message)).toBeTruthy();
  expect(onDone).not.toHaveBeenCalled();
});

test("the right words open the library", async () => {
  const onDone = vi.fn();
  const calls = mockBackend({ join_archive: () => ({ ok: true }) });
  renderJoin({ onDone });

  submit("alpha beta gamma");

  await waitFor(() => expect(onDone).toHaveBeenCalled());
  expect(calls.find((call) => call.command === "join_archive")?.args).toEqual({ text: "alpha beta gamma" });
});

test("the screen says the words may not be the account's, and wrong ones say what else can be done", async () => {
  mockBackend({ join_archive: () => ({ ok: false, reason: "mismatch" }) });
  renderJoin();

  expect(screen.getByText(/made with recovery words of its own, which may not be your account's/)).toBeTruthy();
  submit("some words");

  expect(await screen.findByText(/keeps the words it was made with\. To use another bucket, log out and add an empty one\./)).toBeTruthy();
});

test("Log out is there without the words, beside Open archive, and leads out", async () => {
  const onLoggedOut = vi.fn();
  mockBackend({ account_log_out: () => ({ stage: "connect", sessionEnded: true }) });
  renderJoin({ onLoggedOut });

  const out = screen.getByRole("button", { name: "Log out" });
  expect(out.parentElement?.contains(screen.getByRole("button", { name: "Open archive" }))).toBe(true);
  expect(screen.queryByRole("button", { name: "Sign in again" })).toBeNull();
  fireEvent.click(out);
  fireEvent.click(await screen.findByRole("button", { name: "Log out" }));

  await waitFor(() => expect(onLoggedOut).toHaveBeenCalledWith({ stage: "connect", sessionEnded: true }));
});

test("words that are no recovery text are called that, and nobody is sent away from the bucket", async () => {
  mockBackend({ join_archive: () => ({ ok: false, reason: "invalid" }) });
  renderJoin();

  submit("only three words");

  expect(await screen.findByText("This is not a valid recovery text. It should be the 24 words, separated by spaces.")).toBeTruthy();
  expect(screen.queryByText(/log out and add an empty one/)).toBeNull();
});

test.each<[string, () => unknown]>([
  ["succeeds", () => ({ ok: true })],
  [
    "meets a conflict",
    () => {
      throw { code: "conflict" };
    },
  ],
])("a join that %s after the screen was left moves the app nowhere", async (_name, outcome) => {
  let answer: () => void = () => {};
  const onDone = vi.fn();
  const onStage = vi.fn();
  const calls = mockBackend({
    join_archive: () => new Promise((resolve, reject) => (answer = () => {
      try {
        resolve(outcome());
      } catch (failure) {
        reject(failure);
      }
    })),
    stage: () => "ready",
  });
  const { unmount } = renderJoin({ onDone, onStage });
  submit("alpha beta gamma");
  await waitFor(() => expect(calls.some((call) => call.command === "join_archive")).toBe(true));
  unmount();

  await act(async () => {
    answer();
    await new Promise((resolve) => setTimeout(resolve, 20));
  });

  expect(onDone).not.toHaveBeenCalled();
  expect(onStage).not.toHaveBeenCalled();
});

test("a screen left while a conflict's stage is being read moves the app nowhere", async () => {
  let answer: (stage: string) => void = () => {};
  const onStage = vi.fn();
  mockBackend({
    join_archive: () => {
      throw { code: "conflict" };
    },
    stage: () => new Promise((resolve) => (answer = resolve)),
  });
  const { unmount } = renderJoin({ onStage });
  submit("alpha beta gamma");
  await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
  unmount();

  await act(async () => {
    answer("ready");
    await new Promise((resolve) => setTimeout(resolve, 20));
  });

  expect(onStage).not.toHaveBeenCalled();
});

/** A saved connection of a Mac that keeps former words, or does not. */
const savedWith = (formerWords: boolean) => ({
  address: "https://s3.example.com",
  bucket: "my-bucket",
  accessKeyId: "GK1",
  plainHttp: false,
  formerWords,
});

test("the words this Mac had before are offered when the ones it has do not open the archive, and open it when pressed", async () => {
  const onDone = vi.fn();
  const calls = mockBackend({ saved_connection: () => savedWith(true), join_former_words: () => ({ ok: true }) });
  renderJoin({ wrongWords: true, onDone });

  const offer = await screen.findByRole("button", { name: "Open with the words this Mac had before" });
  // Nothing is tried before the owner asks for it.
  expect(calls.some((call) => call.command === "join_former_words")).toBe(false);
  fireEvent.click(offer);

  await waitFor(() => expect(onDone).toHaveBeenCalled());
});

test("former words that do not open the archive say so and open nothing", async () => {
  const onDone = vi.fn();
  mockBackend({
    saved_connection: () => savedWith(true),
    join_former_words: () => ({ ok: false, reason: "mismatch" }),
  });
  renderJoin({ wrongWords: true, onDone });

  fireEvent.click(await screen.findByRole("button", { name: "Open with the words this Mac had before" }));

  const line = "The words this Mac had before do not open this archive either. Nothing was changed.";
  expect(await screen.findByText(line)).toBeTruthy();
  // Nothing of it is about the text field, which was not read.
  expect(screen.getByLabelText("Recovery words").getAttribute("aria-invalid")).not.toBe("true");
  fireEvent.change(screen.getByLabelText("Recovery words"), { target: { value: "alpha" } });
  expect(screen.queryByText(line)).toBeNull();
  expect(onDone).not.toHaveBeenCalled();
});

test("former words that cannot be saved in the account say the account service is needed and nothing was opened", async () => {
  const onDone = vi.fn();
  mockBackend({
    saved_connection: () => savedWith(true),
    join_former_words: () => {
      throw { code: "unreachable" };
    },
  });
  renderJoin({ wrongWords: true, onDone });

  fireEvent.click(await screen.findByRole("button", { name: "Open with the words this Mac had before" }));

  expect(await screen.findByText("This needs the account service, and it cannot be reached now. Nothing was opened.")).toBeTruthy();
  expect(onDone).not.toHaveBeenCalled();
});

test.each([
  ["a Mac that keeps none", true, false],
  ["a first join", false, true],
])("no former words are offered on %s", async (_name, wrongWords, formerWords) => {
  mockBackend({ saved_connection: () => savedWith(formerWords) });
  renderJoin({ wrongWords });
  await act(async () => {});

  expect(screen.queryByRole("button", { name: "Open with the words this Mac had before" })).toBeNull();
});
