import { expect, test } from "vitest";
import { pickLanguage } from "./i18n";

test("picks Romanian for Romanian locales and English for everything else", () => {
  expect(pickLanguage("ro-RO")).toBe("ro");
  expect(pickLanguage("RO")).toBe("ro");
  expect(pickLanguage("en-US")).toBe("en");
  expect(pickLanguage("de-DE")).toBe("en");
  expect(pickLanguage(null)).toBe("en");
});
