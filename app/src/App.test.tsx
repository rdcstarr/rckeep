import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, test } from "vitest";
import App from "./App";
import { WRONG_WORDS, type Stage } from "@/lib/api";
import { ACCOUNT_EVENT } from "@/lib/accountApi";
import { accountState, signedIn } from "@/test/account";
import { mockBackend } from "@/test/backend";

/** Starts the app on a signed-in Mac that stands at the given stage. */
function launch(stage: Stage) {
  return mockBackend({
    stage: () => stage,
    account_state: () => signedIn(),
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "my-bucket", accessKeyId: "GK1" }),
    create_archive: () => null,
    list_archives: () => [],
  });
}

test("a signed-out Mac at connect shows Sign in and nothing of a library or a connection form", async () => {
  mockBackend({ stage: () => "connect", account_state: () => accountState() });
  render(<App />);

  expect(await screen.findByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
  expect(screen.queryByRole("heading", { name: "Archives" })).toBeNull();
  expect(screen.queryByText("Drag a file or folder here.")).toBeNull();
  expect(screen.queryByLabelText("S3 address")).toBeNull();
});

test("a Mac that must create its archive makes it with the account's words and opens the library", async () => {
  const calls = launch("create");
  render(<App />);

  expect(await screen.findByText("Drag a file or folder here.")).toBeTruthy();
  expect(calls.some((call) => call.command === "create_archive")).toBe(true);
  expect(screen.queryByText("Your recovery words")).toBeNull();
});

test("a Mac that must join asks for the recovery text", async () => {
  launch("join");
  render(<App />);

  expect(await screen.findByLabelText("Recovery words")).toBeTruthy();
});

test("a ready Mac opens the library with its toolbar and the settings button", async () => {
  launch("ready");
  render(<App />);

  expect(await screen.findByText("Drag a file or folder here.")).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Archives" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Settings" })).toBeTruthy();
});

test("a failing launch offers to try again", async () => {
  mockBackend({
    stage: () => {
      throw "boom";
    },
  });
  render(<App />);

  expect(await screen.findByText("Rckeep could not start.")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Try again" })).toBeTruthy();
});

test("saved words that no longer open the archive send the Mac to the join screen with an explanation, and the right words open the library", async () => {
  let words = "old";
  let asked = 0;
  const calls = mockBackend({
    // The backend knows the words no longer open the bucket once the listing has found out.
    stage: () => (words === "old" && asked++ > 0 ? "join" : "ready"),
    account_state: () => signedIn(),
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "my-bucket", accessKeyId: "GK1" }),
    list_archives: () => {
      if (words === "old") throw WRONG_WORDS;
      return [];
    },
    join_archive: () => {
      words = "new";
      return { ok: true };
    },
  });
  render(<App />);

  expect(
    await screen.findByText("The recovery words saved on this Mac do not open the archive in this bucket. Paste the archive's recovery words."),
  ).toBeTruthy();
  fireEvent.change(await screen.findByLabelText("Recovery words"), { target: { value: Array.from({ length: 24 }, (_, i) => `w${i}`).join(" ") } });
  fireEvent.click(screen.getByRole("button", { name: "Open archive" }));

  await waitFor(() => expect(calls.some((call) => call.command === "join_archive")).toBe(true));
  expect(await screen.findByText("No archives")).toBeTruthy();
  expect(screen.queryByLabelText("Recovery words")).toBeNull();
});

test("what the account says while the bucket is still being asked at launch is not overwritten by the state read before it", async () => {
  let answer: (stage: Stage) => void = () => {};
  mockBackend({
    stage: () => new Promise<Stage>((resolve) => (answer = resolve)),
    account_state: () => signedIn(),
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "my-bucket", accessKeyId: "GK1" }),
    list_archives: () => [],
  });
  render(<App />);
  // The state has been answered; the stage has not.
  await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
  await act(async () => {
    await emit(ACCOUNT_EVENT, signedIn({ signInAgain: true }));
  });

  await act(async () => answer("join"));

  expect(await screen.findByLabelText("Recovery words")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Sign in again" })).toBeTruthy();
});
