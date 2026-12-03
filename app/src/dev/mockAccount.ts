import { emit } from "@tauri-apps/api/event";
import {
  ACCOUNT_EVENT,
  APPROVALS_EVENT,
  OAUTH_EVENT,
  type AccountError,
  type AccountErrorCode,
  type AccountNotice,
  type AccountState,
  type AccountStep,
  type ApprovalRequest,
  type OAuthProvider,
} from "@/lib/accountApi";
import type { Stage, WordAnswer } from "@/lib/api";

/** What `handleAccount` answers for a command that is not an account command, so the caller goes on to its own. */
export const NOT_AN_ACCOUNT_COMMAND = Symbol("not an account command");

/** The account's 24 recovery words in the preview. */
const ACCOUNT_WORDS = (
  "abandon ability able about above absent absorb abstract absurd abuse access accident " +
  "account accuse achieve acid acoustic acquire across act action actor actress actual"
).split(" ");

/** The six words a new Mac shows in the preview. */
const SIX_WORDS = "ocean maple river candy forest anchor".split(" ");

const HOSTED = "https://api.rckeep.com";

const ALL_NOTICES: AccountNotice[] = (["old_data", "conflicting_data", "missing", "unreadable"] as const).map(
  (kind, index) => ({
    id: `notice-${index}`,
    kind,
    bucket: kind === "unreadable" ? undefined : "rckeep-family-archive-production-eu-central-with-a-very-long-bucket-name",
    canSaveAgain: kind === "old_data",
  }),
);

/** Rejects with an account error, as a failed command does. */
function refuse(code: AccountErrorCode, retryAfter?: number): never {
  throw { code, retryAfter } satisfies AccountError;
}

/** Answers after a short wait, so the loading states can be looked at. */
function later<T>(value: T, ms = 700): Promise<T> {
  return new Promise((resolve) => setTimeout(() => resolve(value), ms));
}

/** Folds typed words into the form the preview compares: lower case, single spaces. */
function normal(text: string): string {
  return text
    .toLowerCase()
    .split(/[\s,]+/)
    .filter(Boolean)
    .join(" ");
}

/**
 * A fake account service for the browser preview, steered by URL parameters: `?account=in,nopassword,google,github,offline,ended,upgrade,notices,own,long,approval,lasttry,answered,takenelsewhere,lost,leave`
 * for the state, `?google=cancelled|exists|closed|noemail|mismatch|ended|approved|used` for what the browser brings back (for either provider; `noemail` is GitHub's only), `?githubless=1` for a service without GitHub, and magic text in the forms
 * (an email with "wrong", "many", "old" or "down"; codes 000000, 111111, 222222; a password with "password"). No password is ever read from the URL.
 */
export function createMockAccount(search: URLSearchParams, scenario: string) {
  const flags = new Set((search.get("account") ?? "").split(",").filter(Boolean));
  const googleMode = search.get("google") ?? "approval";
  const hasStorage = scenario === "ready";
  const long = flags.has("long");
  // A Mac that has a storage is always signed in: only the `connect` scenario can be signed out.
  const signedIn = scenario !== "connect" || flags.has("in");
  const state: AccountState = {
    signedIn,
    email: signedIn
      ? long
        ? "anastasia.vasilescu-popescu.with.a.very.long.address@subdomain.example-company-name.com"
        : "ana@example.com"
      : null,
    server: flags.has("own")
      ? long
        ? "keep.internal.example-company-name.com/rckeep/account-service/v1/with/a/long/path"
        : "keep.example.org"
      : HOSTED,
    hostedServer: !flags.has("own"),
    googleAvailable: search.get("googleless") ? false : true,
    hasPassword: !flags.has("nopassword"),
    googleConnected: flags.has("google"),
    githubAvailable: search.get("githubless") ? false : true,
    githubConnected: flags.has("github"),
    signInAgain: flags.has("ended"),
    offline: flags.has("offline"),
    upgradeRequired: flags.has("upgrade"),
    notices: flags.has("notices") ? ALL_NOTICES.map((notice) => ({ ...notice })) : [],
  };
  let approvals: ApprovalRequest[] = flags.has("approval")
    ? [
        {
          id: "request-1",
          name: long
            ? "Anastasia's very long named MacBook Pro in the office on the second floor"
            : "Ana's MacBook Air",
          createdAt: new Date(Date.now() - 60_000).toISOString(),
          expiresAt: new Date(Date.now() + 540_000).toISOString(),
          mismatch: flags.has("lasttry"),
          failedTries: flags.has("lasttry") ? 4 : 0,
          state: "waiting" as const,
          answeredHere: false,
        },
      ]
    : [];
  let flow: { email: string; purpose: "register" | "login" | "recover" } | null = null;

  /** Tells the window the account changed, as the backend does. */
  const pushState = () => void emit(ACCOUNT_EVENT, { ...state });
  /** Tells the window the waiting requests changed. */
  const pushApprovals = () =>
    void emit(
      APPROVALS_EVENT,
      approvals.map((request) => ({ ...request })),
    );
  /** Where the app goes after an account step: the library when this Mac already has a storage, else adding one. */
  const stageAfter = (): Stage => (hasStorage ? "ready" : "connect");

  /** Signs the Mac in as the flow's address and says where the app goes next. */
  function done(password: boolean): AccountStep {
    state.signedIn = true;
    state.email = flow?.email ?? "ana@example.com";
    state.hasPassword = password;
    state.signInAgain = false;
    flow = null;
    pushState();
    return { step: "done", stage: stageAfter() };
  }

  /** Checks a password against the floor the real service applies. */
  function floor(password: string, email: string): null | "password_too_short" | "password_too_guessable" {
    if (password.length < 14) return "password_too_short";
    const local = email.split("@")[0]?.toLowerCase();
    if (/password|123456|qwerty/i.test(password) || (local && password.toLowerCase().includes(local)))
      return "password_too_guessable";
    return null;
  }

  /** Refuses the way the service would for the address typed, so each refusal can be reached from the form. */
  function checkAddress(email: string) {
    if (email.includes("wrong")) refuse("wrong_credentials");
    if (email.includes("many")) refuse("too_many_attempts", 180);
    if (email.includes("old")) refuse("upgrade_required");
    if (email.includes("down")) refuse("unreachable");
  }

  /** What the browser brings back after the sign-in with `provider`, as `?google=` asks. */
  function startOAuth(provider: OAuthProvider): Promise<AccountStep> {
    if (googleMode === "cancelled") return later(null, 1200).then(() => refuse("oauth_cancelled"));
    if (googleMode === "exists") return later(null, 1200).then(() => refuse("address_has_account"));
    if (googleMode === "noemail" && provider === "github") return later(null, 1200).then(() => refuse("github_no_email"));
    if (googleMode === "closed") return later(null, 1200).then(() => refuse("registration_closed"));
    flow = { email: "ana@example.com", purpose: "login" };
    if (googleMode === "mismatch")
      setTimeout(() => void emit(OAUTH_EVENT, { code: "words_mismatch" } satisfies AccountError), 3500);
    if (googleMode === "ended")
      setTimeout(() => void emit(OAUTH_EVENT, { code: "approval_ended" } satisfies AccountError), 3500);
    if (googleMode === "approved") setTimeout(() => void emit(OAUTH_EVENT, done(false)), 4000);
    return later({ step: "approval", words: SIX_WORDS, expiresInSeconds: 600 }, 1200);
  }

  /** Answers one command, or says it is not an account command. */
  function handleAccount(command: string, args: Record<string, unknown>): unknown {
    switch (command) {
      case "account_state":
        return { ...state };
      case "account_set_server": {
        const address = args.address as string | null;
        return later(null, 600).then(() => {
          if (address === null) {
            Object.assign(state, { server: HOSTED, hostedServer: true });
          } else {
            if (address.startsWith("http://")) refuse("not_https");
            if (address.includes("cert")) refuse("invalid_certificate");
            if (address.includes("redirect")) refuse("redirect_refused");
            if (address.includes("other")) refuse("incompatible_server");
            if (address.includes("down")) refuse("unreachable");
            if (!/^https:\/\/[^\s/]+\.[^\s/]+/.test(address)) refuse("invalid_address");
            Object.assign(state, { server: address, hostedServer: false });
          }
          pushState();
          return { ...state };
        });
      }
      case "account_check_password":
        return floor(String(args.password), String(args.email));
      case "account_generate_passphrase":
        return "maple river candy forest anchor ocean";
      case "account_register":
        checkAddress(String(args.email));
        flow = { email: String(args.email), purpose: "register" };
        return later({ step: "code", server: state.server, email: flow.email, purpose: "register", canResend: true });
      case "account_sign_in":
        checkAddress(String(args.email));
        flow = { email: String(args.email), purpose: "login" };
        return later({ step: "code", server: state.server, email: flow.email, purpose: "login", canResend: !flow.email.includes("nosend") });
      case "account_recover":
        if (normal(String(args.words)) !== ACCOUNT_WORDS.join(" ")) refuse("wrong_words");
        flow = { email: String(args.email), purpose: "recover" };
        return later({ step: "code", server: state.server, email: flow.email, purpose: "recover", canResend: true });
      case "account_submit_code": {
        const code = String(args.code);
        if (code === "00000000") return later(null).then(() => refuse("invalid_code"));
        if (code === "11111111") return later(null).then(() => refuse("code_expired"));
        if (code === "22222222") return later(null).then(() => refuse("too_many_attempts", 120));
        return later(
          flow?.purpose === "register"
            ? ({ step: "words", words: ACCOUNT_WORDS } as AccountStep)
            : flow?.purpose === "recover"
              ? ({ step: "newPassword" } as AccountStep)
              : done(true),
        );
      }
      case "account_resend_code":
        return later({ step: "code", server: state.server, email: flow?.email ?? "", purpose: flow?.purpose ?? "login", canResend: true });
      case "account_confirm_words": {
        const wrong = (args.answers as WordAnswer[])
          .filter((answer) => ACCOUNT_WORDS[answer.index] !== answer.word)
          .map((answer) => answer.index);
        return later(wrong.length === 0 ? { ok: true, next: done(true) } : { ok: false, wrong });
      }
      case "account_finish_recovery":
        return later(done(true));
      case "account_cancel":
        flow = null;
        return null;
      case "account_oauth_start":
        return startOAuth(args.provider as OAuthProvider);
      case "account_oauth_use_words":
        if (normal(String(args.words)) !== ACCOUNT_WORDS.join(" "))
          return later(null).then(() => refuse("wrong_words"));
        return later(done(false));
      case "account_oauth_connect":
      case "account_oauth_disconnect":
        if (String(args.password).includes("wrong")) return later(null).then(() => refuse("wrong_credentials"));
        if (command === "account_oauth_connect" && googleMode === "used")
          return later(null, 1500).then(() => refuse("oauth_in_use"));
        return later(null, command === "account_oauth_connect" ? 2000 : 600).then(() => {
          state[`${args.provider as OAuthProvider}Connected`] = command === "account_oauth_connect";
          pushState();
          return { ...state };
        });
      case "account_approvals":
        return approvals.map((request) => ({ ...request }));
      case "account_approve": {
        const request = approvals.find((candidate) => candidate.id === args.id);
        if (!request) refuse("approval_ended");
        // Another Mac answered first, or the new Mac took it too; or the answer is lost on the way; or the request ended: each refuses this Mac as the service would.
        if (flags.has("answered") || flags.has("takenelsewhere")) {
          approvals = approvals.map((candidate) =>
            candidate === request ? { ...candidate, state: "answered" as const } : candidate,
          );
          pushApprovals();
          if (flags.has("takenelsewhere")) {
            setTimeout(() => {
              approvals = approvals.map((candidate) =>
                candidate.id === request.id ? { ...candidate, name: "", state: "taken" as const } : candidate,
              );
              pushApprovals();
            }, 1500);
          }
          refuse("already_answered");
        }
        if (flags.has("lost")) refuse("no_answer");
        if (flags.has("leave")) {
          approvals = approvals.filter((candidate) => candidate.id !== request.id);
          pushApprovals();
          refuse("approval_ended");
        }
        const matches = normal(String(args.words)) === SIX_WORDS.join(" ");
        // The service lists the request as answered before it tells this Mac; the new Mac then takes it, or its proof fails.
        approvals = approvals.map((candidate) =>
          candidate === request ? { ...candidate, state: "answered" as const, answeredHere: true } : candidate,
        );
        pushApprovals();
        setTimeout(() => {
          approvals = approvals.map((candidate) => {
            if (candidate.id !== request.id) return candidate;
            // The new Mac took it: the service lists it, emptied, until its time is up.
            if (matches) return { ...candidate, name: "", state: "taken" as const };
            const failedTries = Math.min(5, candidate.failedTries + 1);
            return {
              ...candidate,
              mismatch: true,
              // A wrong six-word proof sends it back to waiting, and the answer is no longer this Mac's.
              answeredHere: false,
              failedTries,
              state: failedTries >= 5 ? ("failed" as const) : ("waiting" as const),
            };
          });
          pushApprovals();
        }, 2500);
        return later(null);
      }
      case "account_deny":
        approvals = approvals.filter((request) => request.id !== args.id);
        pushApprovals();
        return null;
      case "account_change_password":
        if (String(args.current).includes("wrong")) return later(null).then(() => refuse("wrong_credentials"));
        if (flags.has("lost")) return later(null).then(() => refuse("no_answer"));
        return later({ ...state });
      case "account_log_out":
        if (scenario === "transfers") refuse("busy");
        state.signedIn = false;
        state.email = null;
        pushState();
        return later({ sessionEnded: !state.offline, stage: "connect" satisfies Stage });
      case "account_log_out_others":
        return later(null);
      case "account_save_again":
      case "account_dismiss_notice":
        state.notices = state.notices.filter((notice) => notice.id !== args.noticeId);
        pushState();
        return { ...state };
      case "account_sync":
        return later({ ...state }, 500);
      default:
        return NOT_AN_ACCOUNT_COMMAND;
    }
  }

  return { handleAccount, signedIn: () => state.signedIn, sessionEnded: () => state.signInAgain };
}
