import type { TFunction } from "i18next";
import { numberFormat } from "@/lib/intl";

/** Formats a byte count in the macOS style (powers of 1000), in the given language. */
export function formatSize(bytes: number, language: string): string {
  const units = ["byte", "kilobyte", "megabyte", "gigabyte", "terabyte"];
  let value = bytes;
  let unit = 0;
  while (value >= 1000 && unit < units.length - 1) {
    value /= 1000;
    unit += 1;
  }
  return numberFormat(language, {
    style: "unit",
    unit: units[unit],
    unitDisplay: "short",
    maximumFractionDigits: unit === 0 || value >= 100 ? 0 : 1,
  }).format(value);
}

/** Whether two moments fall on the same calendar day in the local time zone. */
function sameDay(a: Date, b: Date): boolean {
  return a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
}

/** Formats an RFC 3339 timestamp the way Finder's "Date Added" does: "Today at 22:11", "Yesterday at 22:11", otherwise "7 Sep 2026 at 23:29". */
export function formatFinderDate(timestamp: string, t: TFunction, language: string, now: Date = new Date()): string {
  const moment = new Date(timestamp);
  // A text that is not a date would make Intl throw inside a render.
  if (Number.isNaN(moment.getTime())) return "";
  const time = new Intl.DateTimeFormat(language, { timeStyle: "short" }).format(moment);
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);

  if (sameDay(moment, now)) return t("date.today", { time });
  if (sameDay(moment, yesterday)) return t("date.yesterday", { time });
  return t("date.other", { date: new Intl.DateTimeFormat(language, { dateStyle: "medium" }).format(moment), time });
}

/** Formats a number of seconds as "40 s", "5 min" or "1 h 20 min"; these units read the same in English and Romanian. */
export function formatDuration(seconds: number): string {
  const total = Math.max(1, Math.round(seconds));
  if (total < 60) return `${total} s`;
  const minutes = Math.round(total / 60);
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest === 0 ? `${hours} h` : `${hours} h ${rest} min`;
}

/** Returns the whole percent a transfer has reached, or null while its total is unknown. */
export function percentOf(bytes: number, totalBytes: number): number | null {
  if (totalBytes <= 0) return null;
  return Math.min(100, Math.floor((bytes / totalBytes) * 100));
}

/** Lets a long archive name wrap after its hyphens, underscores and dots instead of mid-word. */
export function breakableName(name: string): string {
  // U+200B is a zero-width space: an invisible line-break opportunity.
  return name.replace(/([-_.])/g, "$1​");
}
