import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import i18n from "i18next";
import { afterEach, expect, test } from "vitest";
import App from "@/App";
import { ACCOUNT_ERROR_CODES } from "@/lib/accountErrors";
import en from "@/locales/en.json";
import ro from "@/locales/ro.json";
import { accountState } from "@/test/account";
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
      account_state: () => accountState({ googleAvailable: true, githubAvailable: true }),
      account_sign_in: () => {
        throw refusal;
      },
      account_oauth_start: () => {
        throw refusal;
      },
    });
    render(<App />);
    await screen.findByRole("heading", { name: heading });
    /** Fills the form, which a browser sign-in that failed leaves empty. */
    const fill = () => {
      fireEvent.change(screen.getByLabelText("Email"), { target: { value: "ana@example.com" } });
      fireEvent.change(screen.getByLabelText(language === "en" ? "Password" : "Parolă"), {
        target: { value: "a long password here" },
      });
    };
    fill();

    const shown = new Set<string>();
    for (const code of Object.keys(ACCOUNT_ERROR_CODES)) {
      refusal = { code };
      const sentence = (strings.account.errors as Record<string, string>)[code];
      // A sentence about a provider is the one of the provider whose button was pressed, never a default.
      const presses = sentence.includes("{{provider}}")
        ? ["Google", "GitHub"].map((provider) => ({ name: strings.account.oauth.continue.replace("{{provider}}", provider), expected: sentence.split("{{provider}}").join(provider) }))
        : [{ name: signIn, expected: sentence }];
      for (const { name, expected } of presses) {
        fireEvent.click(screen.getByRole("button", { name }));
        // A notice left by a browser sign-in that failed may still be on screen beside the form's own line.
        await waitFor(() => expect(screen.getAllByRole("alert").map((alert) => alert.textContent)).toContain(expected));
        // Let the form settle before the next press.
        if (name !== signIn) fill();
        await waitFor(() =>
          expect((screen.getByRole("button", { name: signIn }) as HTMLButtonElement).disabled).toBe(false),
        );
      }
      shown.add(sentence);
    }
    expect(shown.size).toBe(Object.keys(ACCOUNT_ERROR_CODES).length);

    refusal = { code: "too_many_attempts", retryAfter: 180 };
    fireEvent.click(screen.getByRole("button", { name: signIn }));
    await waitFor(() =>
      expect(screen.getAllByRole("alert").map((alert) => alert.textContent)).toContain(
        language === "en"
          ? "Too many attempts. Try again in 3 minutes."
          : "Prea multe încercări. Încearcă din nou peste 3 minute.",
      ),
    );
    refusal = { code: "too_many_attempts", retryAfter: 60 };
    fireEvent.click(screen.getByRole("button", { name: signIn }));
    await waitFor(() =>
      expect(screen.getAllByRole("alert").map((alert) => alert.textContent)).toContain(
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
