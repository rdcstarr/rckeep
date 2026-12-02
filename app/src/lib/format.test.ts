import i18n from "i18next";
import { expect, test, vi } from "vitest";
import { formatFinderDate } from "@/lib/format";

const NOW = new Date(2026, 10, 26, 23, 0);
/** An RFC 3339 timestamp for a local moment. */
const at = (year: number, month: number, day: number, hour: number, minute: number) => new Date(year, month, day, hour, minute).toISOString();

test("today and yesterday are named, with the time", () => {
  const ro = i18n.getFixedT("ro");
  expect(formatFinderDate(at(2026, 10, 26, 22, 11), ro, "ro", NOW)).toBe("Azi la 22:11");
  expect(formatFinderDate(at(2026, 10, 25, 9, 5), ro, "ro", NOW)).toBe("Ieri la 09:05");
  expect(formatFinderDate(at(2026, 10, 26, 22, 11), i18n.getFixedT("en"), "en", NOW)).toMatch(/^Today at 10:11\sPM$/);
});

test("a timestamp that is not a date shows nothing, instead of throwing", () => {
  const en = i18n.getFixedT("en");
  for (const text of ["", "yesterday", "2026-13-45T99:00:00Z", "Invalid Date"]) {
    expect(formatFinderDate(text, en, "en", NOW)).toBe("");
  }
});

test("older dates show the day, month and year, then the time", () => {
  expect(formatFinderDate(at(2026, 8, 7, 23, 29), i18n.getFixedT("ro"), "ro", NOW)).toBe("7 sept. 2026 la 23:29");
  expect(formatFinderDate(at(2026, 8, 7, 23, 29), i18n.getFixedT("en"), "en", NOW)).toMatch(/^Sep 7, 2026 at 11:29\sPM$/);
});

test("a date follows the Mac to another time zone without a relaunch", () => {
  const read = () => formatFinderDate("2026-09-07T20:29:00Z", i18n.getFixedT("en"), "en", new Date("2026-11-26T12:00:00Z"));

  vi.stubEnv("TZ", "Europe/Bucharest");
  expect(read()).toMatch(/^Sep 7, 2026 at 11:29\sPM$/);
  vi.stubEnv("TZ", "America/New_York");
  expect(read()).toMatch(/^Sep 7, 2026 at 4:29\sPM$/);
  vi.unstubAllEnvs();
});
