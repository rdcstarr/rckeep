import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { Stage, WordAnswer } from "@/lib/api";

/** Why an account command failed: a stable code the interface translates, and how long to wait when it says so. */
export interface AccountError {
  code: AccountErrorCode;
  /** Seconds, with `too_many_attempts` when the service said how long. */
  retryAfter?: number;
}

/** A provider the browser sign-in works with, as the commands name it. */
export type OAuthProvider = "google" | "github";

/** The providers in the order their buttons and rows are drawn. */
export const OAUTH_PROVIDERS: OAuthProvider[] = ["google", "github"];

/** How a provider is named on screen: a brand, spelled the same in every language. */
export const OAUTH_PROVIDER_NAMES: Record<OAuthProvider, string> = { google: "Google", github: "GitHub" };

/** Every failure an account command can end with. */
export type AccountErrorCode =
  | "wrong_credentials" // email or password wrong
  | "invalid_code" // mailed code wrong, expired or used
  | "code_expired" // the step this code belonged to is over: start again
  | "wrong_words" // not this account's 24 words
  | "invalid_words" // not recovery words at all
  | "words_mismatch" // the six typed words are not the ones shown
  | "password_too_short"
  | "password_too_guessable"
  | "registration_closed"
  | "address_has_account" // the address has an account, which this sign-in is not connected to
  | "oauth_not_configured"
  | "oauth_cancelled" // closed, refused or five minutes passed
  | "oauth_failed"
  | "oauth_in_use" // connected to another account
  | "github_no_email" // the GitHub account has no verified primary address
  | "approval_ended" // denied, expired or too many wrong words
  | "already_answered" // another Mac answered this request first
  | "session_ended"
  | "upgrade_required"
  | "too_many_attempts"
  | "incompatible_server"
  | "other_address"
  | "invalid_address"
  | "not_https"
  | "invalid_certificate"
  | "redirect_refused"
  | "unreachable" // nothing was sent, or nothing was changed
  | "no_answer" // sent, but whether it was done is not known
  | "server_error"
  | "conflict" // another Mac changed it first; the current values are now shown
  | "busy" // a transfer is queued or running
  | "updating"
  | "password_needed" // the account has no password yet
  | "keychain"
  | "other";

/** Something about the account's storages the owner should know, until he dismisses it or it no longer holds. */
export interface AccountNotice {
  id: string;
  kind:
    | "old_data" // the service returned older data than this Mac has
    | "conflicting_data" // the service returned other content for the version this Mac has
    | "missing" // the account stopped listing this storage without a removal
    | "unreadable"; // an item that does not decrypt
  /** The bucket the notice is about, when it is about one. */
  bucket?: string;
  /** Whether "Save this Mac's copy again" answers it (a service restored from a backup). */
  canSaveAgain: boolean;
}

/** The account as this Mac knows it; never a secret. */
export interface AccountState {
  signedIn: boolean;
  email: string | null;
  /** The service this Mac uses, as shown to the owner; the hosted one by default. */
  server: string;
  hostedServer: boolean;
  /** Null until the service was asked. */
  googleAvailable: boolean | null;
  /** Null until the service was asked. */
  githubAvailable: boolean | null;
  hasPassword: boolean;
  googleConnected: boolean;
  githubConnected: boolean;
  /** The session ended elsewhere: the archive works from the cache until the owner signs in again. */
  signInAgain: boolean;
  /** The service could not be reached the last time it was asked. */
  offline: boolean;
  /** The service refuses this version of the app. */
  upgradeRequired: boolean;
  notices: AccountNotice[];
}

/** What to show after a step of signing in, signing up or recovering. */
export type AccountStep =
  | { step: "code"; email: string; server: string; purpose: "register" | "login" | "recover"; canResend: boolean } // type the mailed code; canResend is false when asking again would not help
  | { step: "words"; words: string[] } // show the account's 24 words, then ask three of them back
  | { step: "newPassword" } // recovery: choose the new password
  | { step: "approval"; words: string[]; expiresInSeconds: number } // a browser sign-in: six words to type on another Mac
  | { step: "done"; stage: Stage }; // signed in; where the app goes next

/**
 * A new Mac waiting to be approved on this one. A request that was approved, denied elsewhere or cancelled simply leaves the list.
 * An answered one stays listed, as `answered`, until the new Mac takes it, and then as `taken`, until its time is up; one whose fifth wrong try was counted stays listed as `failed` until its time is up: only a dialog already open for it shows that, and none is opened for it.
 */
export interface ApprovalRequest {
  id: string;
  name: string;
  createdAt: string; // RFC 3339
  expiresAt: string; // RFC 3339
  /** The words typed before did not match. */
  mismatch: boolean;
  /** `waiting` for a first or another typing, `answered` once an approval was accepted and until the new Mac takes it, `failed` once the fifth wrong try ended it, `taken` once the new Mac took it (the service lists it, emptied, until its time is up). Only a `taken` request means the new Mac is in. Only `waiting` opens a dialog or takes words; a success removes the request. */
  state: "waiting" | "answered" | "failed" | "taken";
  /** Whether this session of this Mac answered the request: kept while it is answered or taken, dropped when a wrong six-word proof sends it back to waiting, and untouched by wrong 24 words. */
  answeredHere: boolean;
  /** How many typings have failed so far; it goes up by one each time the new Mac's proof fails, and the request ends on the fifth. */
  failedTries: number;
}

/** Emitted when anything in `AccountState` changed. */
export const ACCOUNT_EVENT = "account://changed";

/** Emitted with `ApprovalRequest[]` when the waiting requests changed. */
export const APPROVALS_EVENT = "account://approvals";

/** Emitted with `AccountStep` or `AccountError` when a wait started by `oauthStart` moves on by itself. */
export const OAUTH_EVENT = "account://oauth";

/** The account commands. A rejected promise carries an `AccountError`. */
export const accountApi = {
  state: () => invoke<AccountState>("account_state"),

  /** Uses another account service, or the hosted one with null; only while signed out. Checked before anything is sent. */
  setServer: (address: string | null) => invoke<AccountState>("account_set_server", { address }),

  /** Says whether a password passes the floor for an email. */
  checkPassword: (password: string, email: string) =>
    invoke<null | "password_too_short" | "password_too_guessable">("account_check_password", { password, email }),
  generatePassphrase: (email: string) => invoke<string>("account_generate_passphrase", { email }),

  register: (email: string, password: string) => invoke<AccountStep>("account_register", { email, password }),
  signIn: (email: string, password: string) => invoke<AccountStep>("account_sign_in", { email, password }),
  recover: (email: string, words: string) => invoke<AccountStep>("account_recover", { email, words }),
  /** The mailed code of whichever flow is under way. */
  submitCode: (code: string) => invoke<AccountStep>("account_submit_code", { code }),
  resendCode: () => invoke<AccountStep>("account_resend_code"),
  /** The three words asked back; only then is the account created. Pressed again after `no_answer`, it is the same request. */
  confirmWords: (answers: WordAnswer[]) =>
    invoke<{ ok: false; wrong: number[] } | { ok: true; next: AccountStep }>("account_confirm_words", { answers }),
  finishRecovery: (password: string) => invoke<AccountStep>("account_finish_recovery", { password }),
  /** Leaves the flow under way and forgets everything it held. */
  cancel: () => invoke<void>("account_cancel"),

  /** Opens the browser and waits; what follows comes as the result or through `OAUTH_EVENT`. */
  oauthStart: (provider: OAuthProvider) => invoke<AccountStep>("account_oauth_start", { provider }),
  /** The account's 24 words instead of an approval on another Mac. */
  oauthUseWords: (words: string) => invoke<AccountStep>("account_oauth_use_words", { words }),
  oauthConnect: (provider: OAuthProvider, password: string) =>
    invoke<AccountState>("account_oauth_connect", { provider, password }),
  oauthDisconnect: (provider: OAuthProvider, password: string) =>
    invoke<AccountState>("account_oauth_disconnect", { provider, password }),

  approvals: () => invoke<ApprovalRequest[]>("account_approvals"),
  approve: (id: string, words: string) => invoke<void>("account_approve", { id, words }),
  deny: (id: string) => invoke<void>("account_deny", { id }),

  changePassword: (current: string, next: string) => invoke<AccountState>("account_change_password", { current, next }),
  /** Refused with `busy` while transfers run. `sessionEnded` is false when the service could not be told. */
  logOut: () => invoke<{ sessionEnded: boolean; stage: Stage }>("account_log_out"),
  logOutOthers: () => invoke<void>("account_log_out_others"),

  saveAgain: (noticeId: string) => invoke<AccountState>("account_save_again", { noticeId }),
  dismissNotice: (noticeId: string) => invoke<AccountState>("account_dismiss_notice", { noticeId }),
  /** Asks the service now, as showing the window does. */
  sync: () => invoke<AccountState>("account_sync"),

  onChange: (handler: (state: AccountState) => void): Promise<UnlistenFn> =>
    listen<AccountState>(ACCOUNT_EVENT, (event) => handler(event.payload)),
  onApprovals: (handler: (requests: ApprovalRequest[]) => void): Promise<UnlistenFn> =>
    listen<ApprovalRequest[]>(APPROVALS_EVENT, (event) => handler(event.payload)),
  onOAuth: (handler: (next: AccountStep | AccountError) => void): Promise<UnlistenFn> =>
    listen<AccountStep | AccountError>(OAUTH_EVENT, (event) => handler(event.payload)),
};
