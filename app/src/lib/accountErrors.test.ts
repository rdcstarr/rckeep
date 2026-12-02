import i18n from "i18next";
import { afterEach, beforeEach, expect, test } from "vitest";
import { ACCOUNT_ERROR_CODES, accountErrorText, isAccountError, isFloorRefusal, toAccountError } from "@/lib/accountErrors";
import en from "@/locales/en.json";
import ro from "@/locales/ro.json";

const CODES = Object.keys(ACCOUNT_ERROR_CODES);

/** The key paths of a locale file, as "a.b.c". */
function paths(value: unknown, prefix = ""): string[] {
  if (typeof value !== "object" || value === null) return [prefix];
  return Object.entries(value).flatMap(([key, child]) => paths(child, prefix ? `${prefix}.${key}` : key));
}

test("a bare code, an error object and anything else become an AccountError", () => {
  expect(toAccountError("busy")).toEqual({ code: "busy" });
  expect(toAccountError({ code: "too_many_attempts", retryAfter: 90 })).toEqual({
    code: "too_many_attempts",
    retryAfter: 90,
  });
  expect(toAccountError({ code: "nonsense" })).toEqual({ code: "other" });
  expect(toAccountError(new Error("boom"))).toEqual({ code: "other" });
  expect(toAccountError(undefined)).toEqual({ code: "other" });
  expect(isAccountError({ code: "unreachable" })).toBe(true);
  expect(isAccountError({ step: "done" })).toBe(false);
});

test("only a too short or too guessable password is a refusal of the password itself", () => {
  expect(CODES.filter((code) => isFloorRefusal(code as keyof typeof ACCOUNT_ERROR_CODES))).toEqual([
    "password_too_short",
    "password_too_guessable",
  ]);
});

test.each(["en", "ro"] as const)("every error code has its own sentence in %s", (language) => {
  const strings = (language === "en" ? en : ro).account.errors as Record<string, string>;
  for (const code of CODES) {
    expect(strings[code], code).toBeTruthy();
    // A sentence that is only its own key means the translation is missing.
    expect(strings[code]).not.toBe(code);
  }
  const sentences = CODES.map((code) => strings[code]);
  expect(new Set(sentences).size).toBe(CODES.length);
});

test("English and Romanian have the same keys, apart from Romanian's extra plural form", () => {
  const english = new Set(paths(en));
  const romanian = new Set(paths(ro));
  const missingInRomanian = [...english].filter((key) => !romanian.has(key));
  const missingInEnglish = [...romanian].filter((key) => !english.has(key) && !key.endsWith("_few"));
  expect(missingInRomanian).toEqual([]);
  expect(missingInEnglish).toEqual([]);
});

beforeEach(async () => {
  await i18n.changeLanguage("en");
});
afterEach(async () => {
  await i18n.changeLanguage("en");
});

test.each([
  ["en", 60, "Too many attempts. Try again in 1 minute."],
  ["en", 61, "Too many attempts. Try again in 2 minutes."],
  ["en", 5, "Too many attempts. Try again in 1 minute."],
  ["ro", 60, "Prea multe încercări. Încearcă din nou peste 1 minut."],
  ["ro", 180, "Prea multe încercări. Încearcă din nou peste 3 minute."],
  ["ro", 1200, "Prea multe încercări. Încearcă din nou peste 20 de minute."],
] as const)(
  "too many attempts in %s with %i seconds says whole minutes, rounded up",
  async (language, seconds, sentence) => {
    await i18n.changeLanguage(language);
    expect(accountErrorText(i18n.t, { code: "too_many_attempts", retryAfter: seconds })).toBe(sentence);
  },
);

test("a screen's own wording wins over the general one, and the general one answers when there is none", () => {
  expect(accountErrorText(i18n.t, { code: "wrong_credentials" })).toBe("The email or the password is wrong.");
  expect(accountErrorText(i18n.t, { code: "wrong_credentials" }, "changePassword")).toBe(
    "The current password is wrong. Nothing changed.",
  );
  expect(accountErrorText(i18n.t, { code: "invalid_code" }, "changePassword")).toBe(
    accountErrorText(i18n.t, { code: "invalid_code" }),
  );
});
