import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { expect, test } from "vitest";
import WordsScreen from "@/components/WordsScreen";
import { mockBackend } from "@/test/backend";

const WORDS = Array.from({ length: 24 }, (_, index) => `word${index + 1}`);

/** Renders the screen with the words above and wording of its own. */
function renderWords() {
  return render(<WordsScreen words={WORDS} title="Your words" warning="Keep them safe." hint="Write them on paper." onContinue={() => {}} />);
}

test("shows the warning and the 24 words numbered, blurred until shown", () => {
  mockBackend({});
  renderWords();

  expect(screen.getByText("Keep them safe.")).toBeTruthy();
  expect(screen.queryByRole("list", { name: "The 24 recovery words" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Show words" }));
  const list = screen.getByRole("list", { name: "The 24 recovery words" });
  const items = within(list).getAllByRole("listitem");
  expect(items).toHaveLength(24);
  expect(items[0].textContent).toBe("1word1");
  expect(items[23].textContent).toBe("24word24");
});

test("Continue waits until the words have been shown", () => {
  mockBackend({});
  renderWords();

  const next = screen.getByRole("button", { name: "Continue" }) as HTMLButtonElement;
  expect(next.disabled).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "Show words" }));
  expect(next.disabled).toBe(false);
});

/** Replaces the browser's clipboard with one that records what is written to it. */
function recordClipboard() {
  const written: string[] = [];
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText: async (text: string) => void written.push(text) },
    configurable: true,
  });
  return written;
}

test("Copy hands the words to the Mac as a secret, and the browser's clipboard never sees them", async () => {
  const written = recordClipboard();
  const calls = mockBackend({ copy_secret: () => true });
  renderWords();

  fireEvent.click(screen.getByRole("button", { name: "Copy the words" }));

  await screen.findByRole("button", { name: "Copied" });
  expect(calls.filter((call) => call.command === "copy_secret").map((call) => call.args)).toEqual([{ text: WORDS.join(" ") }]);
  expect(written).toEqual([]);
});

test("a copy that could not be made is said, and the next one that can be takes it back", async () => {
  recordClipboard();
  let fails = true;
  mockBackend({
    copy_secret: () => {
      if (fails) throw "the clipboard could not be written";
      return true;
    },
  });
  renderWords();

  fireEvent.click(screen.getByRole("button", { name: "Copy the words" }));
  expect(await screen.findByText("It could not be copied. Try again.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Copied" })).toBeNull();

  fails = false;
  fireEvent.click(screen.getByRole("button", { name: "Copy the words" }));
  await screen.findByRole("button", { name: "Copied" });
  expect(screen.queryByText("It could not be copied. Try again.")).toBeNull();
});

test("Copy falls back to the browser's clipboard on a Mac that has no pasteboard of its own", async () => {
  const written = recordClipboard();
  mockBackend({ copy_secret: () => false });
  renderWords();

  fireEvent.click(screen.getByRole("button", { name: "Copy the words" }));

  await waitFor(() => expect(written).toEqual([WORDS.join(" ")]));
});
