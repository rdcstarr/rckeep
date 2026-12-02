import { fireEvent, screen, waitFor } from "@testing-library/react";
import { expect } from "vitest";

/** Chooses a page in the Settings sidebar the way a press does: its tabs answer the mouse going down. */
export async function openPage(name: "Account" | "Storage" | "App") {
  fireEvent.mouseDown(await screen.findByRole("tab", { name }), { button: 0 });
}

/** The dialog opened over Settings, once it is there: an open dialog hides Settings from the page's accessibility tree. */
export async function innerDialog() {
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Settings" })).toBeNull());
  return screen.getByRole("dialog");
}

/** Waits until Settings is the one dialog the page shows, that is until nothing is open over it. */
export async function onlySettings() {
  await waitFor(() => expect(screen.getByRole("dialog", { name: "Settings" })).toBeTruthy());
  expect(screen.getAllByRole("dialog")).toHaveLength(1);
}
