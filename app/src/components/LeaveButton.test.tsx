import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import App from "@/App";
import LeaveButton from "@/components/LeaveButton";
import type { Stage } from "@/lib/api";
import { accountState, LEAVE_PROPS, signedIn } from "@/test/account";
import { mockBackend, type Handlers } from "@/test/backend";

/** Presses Log out and then the named button of the question it asks. */
async function leave(answer: string) {
  fireEvent.click(await screen.findByRole("button", { name: "Log out" }));
  fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: answer }));
}

test("Cancel on the question of Log out leaves nothing: the button is still there and nobody is told", async () => {
  const told = vi.fn();
  const calls = mockBackend({});
  render(<LeaveButton {...LEAVE_PROPS} onLoggedOut={told} />);

  await leave("Cancel");

  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  expect(screen.getByRole("button", { name: "Log out" })).toBeTruthy();
  expect(calls.some((call) => call.command === "account_log_out")).toBe(false);
  expect(told).not.toHaveBeenCalled();
});

/** Opens the app at a stage it cannot leave by itself, on a signed-in Mac, with what leaving answers; `wrongWords` makes the listing find the saved words do not open the bucket. */
function launch(stage: Stage, more: Handlers = {}, wrongWords = false) {
  let at = stage;
  let state = signedIn();
  const calls = mockBackend({
    stage: () => at,
    account_state: () => state,
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    create_archive: () => {
      throw "boom";
    },
    account_log_out: () => {
      at = "connect";
      state = accountState();
      return { stage: "connect", sessionEnded: true };
    },
    list_archives: () => {
      if (!wrongWords) return [];
      at = "join";
      throw "wrong words";
    },
    ...more,
  });
  render(<App />);
  return calls;
}

test.each<Stage>(["join", "create"])("leaving the %s screen ends on Sign in", async (stage) => {
  launch(stage);

  await leave("Log out");

  expect(await screen.findByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Log out" })).toBeNull();
});

test("what was said of the old storage's words is not said of the next one's after logging out", async () => {
  launch("ready", { account_sign_in: () => ({ step: "done", stage: "join" }) }, true);
  expect(await screen.findByText(/The recovery words saved on this Mac do not open/)).toBeTruthy();

  await leave("Log out");
  fireEvent.change(await screen.findByLabelText("Email"), { target: { value: "ana@example.com" } });
  fireEvent.change(screen.getByLabelText("Password"), { target: { value: "correct-horse-battery-9047" } });
  fireEvent.click(screen.getByRole("button", { name: "Sign in" }));

  expect(await screen.findByLabelText("Recovery words")).toBeTruthy();
  expect(screen.queryByText(/The recovery words saved on this Mac do not open/)).toBeNull();
});
