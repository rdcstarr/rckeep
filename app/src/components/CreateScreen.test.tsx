import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import CreateScreen from "@/components/CreateScreen";
import { LEAVE_PROPS } from "@/test/account";
import { mockBackend } from "@/test/backend";

test("the archive is made with the account's words: no words are shown or asked and the library opens", async () => {
  const onDone = vi.fn();
  const calls = mockBackend({ create_archive: () => null });
  render(<CreateScreen {...LEAVE_PROPS} onDone={onDone} />);

  await waitFor(() => expect(onDone).toHaveBeenCalledTimes(1));
  expect(calls.filter((call) => call.command === "create_archive")).toHaveLength(1);
  expect(screen.queryByRole("button", { name: "Show words" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Continue" })).toBeNull();
});

test("an unreachable storage is explained with a way to try again", async () => {
  const onDone = vi.fn();
  let attempts = 0;
  mockBackend({
    create_archive: () => {
      attempts += 1;
      if (attempts === 1) throw "unreachable";
      return null;
    },
  });
  render(<CreateScreen {...LEAVE_PROPS} onDone={onDone} />);

  expect(await screen.findByText(/The storage cannot be reached/)).toBeTruthy();
  expect(onDone).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));

  await waitFor(() => expect(onDone).toHaveBeenCalledTimes(1));
});

test("an account refusal is told in the account's words", async () => {
  mockBackend({
    create_archive: () => {
      throw { code: "session_ended" };
    },
  });
  render(<CreateScreen {...LEAVE_PROPS} onDone={() => {}} />);

  expect(await screen.findByText("Your session ended. Sign in again.")).toBeTruthy();
});

test("an archive that cannot be made leaves Log out beside Try again", async () => {
  mockBackend({
    create_archive: () => {
      throw "boom";
    },
  });
  render(<CreateScreen {...LEAVE_PROPS} onDone={() => {}} />);

  const again = await screen.findByRole("button", { name: "Try again" });
  expect(again.parentElement?.contains(screen.getByRole("button", { name: "Log out" }))).toBe(true);
});
