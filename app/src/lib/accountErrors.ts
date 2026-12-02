import i18n, { type TFunction } from "i18next";
import type { AccountError, AccountErrorCode } from "@/lib/accountApi";

/** Every code the contract names, as a record so the compiler proves none is forgotten. */
export const ACCOUNT_ERROR_CODES: Record<AccountErrorCode, true> = {
  wrong_credentials: true,
  invalid_code: true,
  code_expired: true,
  wrong_words: true,
  invalid_words: true,
  words_mismatch: true,
  password_too_short: true,
  password_too_guessable: true,
  registration_closed: true,
  address_has_account: true,
  google_not_configured: true,
  google_cancelled: true,
  google_failed: true,
  google_in_use: true,
  approval_ended: true,
  already_answered: true,
  session_ended: true,
  upgrade_required: true,
  too_many_attempts: true,
  incompatible_server: true,
  other_address: true,
  invalid_address: true,
  not_https: true,
  invalid_certificate: true,
  redirect_refused: true,
  unreachable: true,
  no_answer: true,
  server_error: true,
  conflict: true,
  busy: true,
  updating: true,
  password_needed: true,
  keychain: true,
  other: true,
};

/** Turns whatever a command rejected with into an `AccountError`: an error object, a bare code, or `other`. */
export function toAccountError(failure: unknown): AccountError {
  if (typeof failure === "string" && failure in ACCOUNT_ERROR_CODES) return { code: failure as AccountErrorCode };
  if (typeof failure === "object" && failure !== null) {
    const { code, retryAfter } = failure as { code?: unknown; retryAfter?: unknown };
    if (typeof code === "string" && code in ACCOUNT_ERROR_CODES) {
      return { code: code as AccountErrorCode, retryAfter: typeof retryAfter === "number" ? retryAfter : undefined };
    }
  }
  return { code: "other" };
}

/** Whether a value that arrived on `GOOGLE_EVENT` is an error rather than the next step. */
export function isAccountError(value: unknown): value is AccountError {
  return typeof value === "object" && value !== null && "code" in value;
}

/** Whether a refusal says the password itself is too weak, which is told beside the password and not as the form's failure. */
export function isFloorRefusal(code: AccountErrorCode): boolean {
  return code === "password_too_short" || code === "password_too_guessable";
}

/**
 * The sentence for an error. `scope` names a screen whose wording differs from the general one (for example the
 * change-password dialog, where a wrong password means the current one); `too_many_attempts` says how long to wait.
 */
export function accountErrorText(t: TFunction, error: AccountError, scope?: string): string {
  if (error.code === "too_many_attempts" && error.retryAfter) {
    // The service speaks in seconds; people wait in whole minutes.
    return t("account.errors.too_many_attempts_wait", { count: Math.max(1, Math.ceil(error.retryAfter / 60)) });
  }
  const scoped = scope ? `account.${scope}.errors.${error.code}` : null;
  return scoped && i18n.exists(scoped) ? t(scoped) : t(`account.errors.${error.code}`);
}
