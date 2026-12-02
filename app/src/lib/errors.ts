import type { TFunction } from "i18next";
import { UNREACHABLE } from "@/lib/api";
import { accountErrorText, toAccountError } from "@/lib/accountErrors";

/** Tells whether a rejected command means the storage could not be reached. */
export function isUnreachable(error: unknown): boolean {
  return String(error) === UNREACHABLE;
}

/** The sentence for a storage command that failed: an account failure arrives as `{code}` and has its own sentence (worded by `scope` where that screen says it differently), a storage one as a string. */
export function failureText(t: TFunction, error: unknown, scope?: string): string {
  if (typeof error === "object" && error !== null && "code" in error) return accountErrorText(t, toAccountError(error), scope);
  return t(isUnreachable(error) ? "errors.unreachable" : "errors.generic");
}
