import { screen, waitFor } from "@testing-library/react";

/** The Save button of the connection form once the typed values were tested and work. */
export async function readySave() {
  const button = (await screen.findByRole("button", { name: "Save" }, { timeout: 3000 })) as HTMLButtonElement;
  await waitFor(() => {
    if (button.disabled) throw new Error("Save still waits for values that work");
  }, { timeout: 3000 });
  return button;
}
