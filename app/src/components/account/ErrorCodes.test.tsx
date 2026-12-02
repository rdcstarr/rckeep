import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import i18n from "i18next";
import { afterEach, expect, test } from "vitest";
import App from "@/App";
import { ACCOUNT_ERROR_CODES } from "@/lib/accountErrors";
import en from "@/locales/en.json";
import ro from "@/locales/ro.json";
import { mockBackend } from "@/test/backend";

afterEach(async () => {
  await i18n.changeLanguage("en");
});

test.each([
  ["en", en, "Sign in to Rckeep", "Sign in"],
  ["ro", ro, "Autentifică-te în Rckeep", "Autentifică-te"],
] as const)(
  "every error code has its own sentence on screen in %s, with the wait in minutes for too many attempts",
  async (language, strings, heading, signIn) => {
    await i18n.changeLanguage(language);
    let refusal: { code: string; retryAfter?: number } = { code: "other" };
    mockBackend({
      stage: () => "connect",
      account_sign_in: () => {
        throw refusal;
      },
    });
    render(<App />);
    await screen.findByRole("heading", { name: heading });
    fireEvent.change(screen.getByLabelText("Email"), { target: { value: "ana@example.com" } });
    fireEvent.change(screen.getByLabelText(language === "en" ? "Password" : "Parolă"), {
      target: { value: "a long password here" },
    });

    const shown = new Set<string>();
    for (const code of Object.keys(ACCOUNT_ERROR_CODES)) {
      refusal = { code };
      fireEvent.click(screen.getByRole("button", { name: signIn }));
      const expected = (strings.account.errors as Record<string, string>)[code];
      await waitFor(() => expect(screen.getByRole("alert").textContent).toBe(expected));
      shown.add(expected);
      // Let the form settle before the next press.
      await waitFor(() =>
        expect((screen.getByRole("button", { name: signIn }) as HTMLButtonElement).disabled).toBe(false),
      );
    }
    expect(shown.size).toBe(Object.keys(ACCOUNT_ERROR_CODES).length);

    refusal = { code: "too_many_attempts", retryAfter: 180 };
    fireEvent.click(screen.getByRole("button", { name: signIn }));
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toBe(
        language === "en"
          ? "Too many attempts. Try again in 3 minutes."
          : "Prea multe încercări. Încearcă din nou peste 3 minute.",
      ),
    );
    refusal = { code: "too_many_attempts", retryAfter: 60 };
    fireEvent.click(screen.getByRole("button", { name: signIn }));
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toBe(
        language === "en"
          ? "Too many attempts. Try again in 1 minute."
          : "Prea multe încercări. Încearcă din nou peste 1 minut.",
      ),
    );
  },
  30_000,
);

test("the account screens speak Romanian when the Mac does", async () => {
  await i18n.changeLanguage("ro");
  mockBackend({ stage: () => "connect" });
  render(<App />);

  expect(await screen.findByRole("heading", { name: "Autentifică-te în Rckeep" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Creează cont" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Ai uitat parola?" })).toBeTruthy();
});
