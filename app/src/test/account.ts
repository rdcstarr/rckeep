import type { AccountState } from "@/lib/accountApi";

/** An account state with nothing signed in; `overrides` change what a test is about. */
export function accountState(overrides: Partial<AccountState> = {}): AccountState {
  return {
    signedIn: false,
    email: null,
    server: "https://api.rckeep.com",
    hostedServer: true,
    googleAvailable: false,
    githubAvailable: false,
    hasPassword: false,
    googleConnected: false,
    githubConnected: false,
    signInAgain: false,
    offline: false,
    upgradeRequired: false,
    notices: [],
    ...overrides,
  };
}

/** A signed-in Mac of the account `ana@example.com`, with a password and nothing wrong. */
export function signedIn(overrides: Partial<AccountState> = {}): AccountState {
  return accountState({ signedIn: true, email: "ana@example.com", hasPassword: true, ...overrides });
}

/** What a setup screen is left with, on a signed-in Mac. */
export const LEAVE_PROPS = {
  account: signedIn(),
  onLoggedOut: () => {},
};

/** The account props every Settings test needs besides what it is testing: a signed-in Mac. */
export const ACCOUNT_PROPS = {
  account: signedIn(),
  onAccount: () => {},
  onSignIn: () => {},
  onLoggedOut: () => {},
};

/** The 24 words the tests use for an account's recovery phrase, all on the BIP39 list. */
export const ACCOUNT_WORDS =
  "abandon ability able about above absent absorb abstract absurd abuse access accident account accuse achieve acid acoustic acquire across act action actor actress actual".split(
    " ",
  );

/** The six words a new Mac shows in the tests. */
export const SIX_WORDS = ["ocean", "maple", "river", "candy", "forest", "anchor"];
