import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import ConfirmAlert from "@/components/ConfirmAlert";

/** Renders the alert open, with a `run` the test settles by hand. */
function renderAlert(props: Partial<React.ComponentProps<typeof ConfirmAlert>> = {}) {
  let settle: { resolve: () => void; reject: (failure: unknown) => void } = { resolve: () => {}, reject: () => {} };
  const run = vi.fn(() => new Promise<void>((resolve, reject) => (settle = { resolve, reject })));
  const onClose = vi.fn();
  render(
    <ConfirmAlert
      open
      icon={<span />}
      title="Sure?"
      description="This cannot be undone."
      confirm="Do it"
      run={run}
      errorText={(failure) => `failed: ${String(failure)}`}
      onClose={onClose}
      {...props}
    />,
  );
  return { run, onClose, settle: () => settle };
}

test("Cancel is the default button", async () => {
  renderAlert();

  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Cancel" })));
});

test("Escape and Cancel dismiss the alert when nothing is running", () => {
  const { onClose } = renderAlert();

  fireEvent.keyDown(screen.getByRole("alertdialog"), { key: "Escape" });
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));

  expect(onClose).toHaveBeenCalledTimes(2);
});

test("while the action runs nothing dismisses the alert, and the screen is told when it starts and ends", async () => {
  const onWorkingChange = vi.fn();
  const { onClose, settle } = renderAlert({ onWorkingChange });

  fireEvent.click(screen.getByRole("button", { name: "Do it" }));
  expect(onWorkingChange.mock.calls).toEqual([[true]]);
  fireEvent.keyDown(screen.getByRole("alertdialog"), { key: "Escape" });
  expect((screen.getByRole("button", { name: "Cancel" }) as HTMLButtonElement).disabled).toBe(true);
  expect(onClose).not.toHaveBeenCalled();

  settle().resolve();
  await waitFor(() => expect(onWorkingChange.mock.calls).toEqual([[true], [false]]));
});

test("a failed action keeps the alert open with its reason, and dismissing forgets it", async () => {
  const { onClose, settle } = renderAlert();

  fireEvent.click(screen.getByRole("button", { name: "Do it" }));
  settle().reject("busy");

  expect((await screen.findByRole("alert")).textContent).toBe("failed: busy");
  expect(onClose).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("alert")).toBeNull();
});
