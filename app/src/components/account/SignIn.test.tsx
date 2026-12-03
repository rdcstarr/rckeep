import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { afterEach, expect, test, vi } from "vitest";
import App from "@/App";
import { RESEND_AFTER_MS } from "@/components/account/CodeStep";
import { OAUTH_EVENT, type AccountError, type AccountState, type AccountStep } from "@/lib/accountApi";
import type { Stage } from "@/lib/api";
import { ACCOUNT_WORDS, accountState, signedIn, SIX_WORDS } from "@/test/account";
import { mockBackend, type Handlers } from "@/test/backend";
import { fakeUpdater } from "@/test/updater";

const PASSPHRASE = "maple river candy forest anchor ocean";

/** Starts the app on a Mac standing at `stage`, with the account commands answered by `handlers`. */
function launch(handlers: Handlers = {}, stage: Stage = "connect") {
  return mockBackend({
    stage: () => stage,
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "my-bucket", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_check_password: () => null,
    // A Mac with no pasteboard of its own: secrets are copied through the browser.
    copy_secret: () => false,
    ...handlers,
  });
}

/** Types into the field with this label. */
function type(label: string, value: string) {
  fireEvent.change(screen.getByLabelText(label), { target: { value } });
}

/** Presses the button with this name. */
function press(name: string | RegExp) {
  fireEvent.click(screen.getByRole("button", { name }));
}

/** Fills the Sign in form and presses its button. */
function signIn(email = "ana@example.com", password = "a long password here") {
  type("Email", email);
  type("Password", password);
  press("Sign in");
}

/** The error a refused command rejects with. */
function refusal(code: AccountError["code"], retryAfter?: number): never {
  throw { code, retryAfter };
}

/** The step that asks for the mailed code of a flow. */
const codeStep = (purpose: "register" | "login" | "recover", email = "ana@example.com"): AccountStep => ({
  step: "code",
  server: "https://api.rckeep.com", email,
  purpose,
  canResend: true,
});

afterEach(() => {
  vi.useRealTimers();
});

test("first launch: a Mac with nothing saved shows Sign in and nothing asks for S3 values", async () => {
  launch();
  render(<App />);

  expect(await screen.findByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
  expect(screen.getByLabelText("Email")).toBeTruthy();
  expect(screen.getByLabelText("Password")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Create account" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Forgot password?" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Connect an S3 without an account" })).toBeNull();
  expect(screen.queryByLabelText("S3 address")).toBeNull();
  expect(screen.queryByLabelText("Bucket")).toBeNull();
});

test("code sent: a strong password leads to the code step, which says a code is on its way if sign-up is open", async () => {
  const calls = launch({ account_register: () => codeStep("register") });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  press("Create account");
  type("Email", "ana@example.com");
  type("Password", PASSPHRASE);
  type("Repeat password", PASSPHRASE);
  press("Continue");

  expect(await screen.findByRole("heading", { name: "Check your email" })).toBeTruthy();
  expect(screen.getByText("If sign-up is open for ana@example.com, an eight-digit code is on its way.")).toBeTruthy();
  expect(calls.find((call) => call.command === "account_register")?.args).toEqual({
    email: "ana@example.com",
    password: PASSPHRASE,
  });
});

test("the address already has an account: the code step answers as for any address and reminds that an existing account signs in instead", async () => {
  launch({ account_register: () => codeStep("register") });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  press("Create account");
  type("Email", "ana@example.com");
  type("Password", PASSPHRASE);
  type("Repeat password", PASSPHRASE);
  press("Continue");

  expect(
    await screen.findByText(/An address that already has an account gets no mail here: go back and sign in instead\./),
  ).toBeTruthy();
});

test.each([
  ["password_too_short", "short", "Too short: use at least 14 characters."],
  [
    "password_too_guessable",
    "password123456789",
    "Too easy to guess: avoid your name, your email and common words. A generated passphrase is the safest.",
  ],
] as const)(
  "weak password (%s): the app says why, offers a generated passphrase and does not create the account",
  async (reason, password, sentence) => {
    const calls = launch({ account_check_password: () => reason, account_register: () => codeStep("register") });
    render(<App />);
    await screen.findByRole("heading", { name: "Sign in to Rckeep" });

    press("Create account");
    type("Email", "ana@example.com");
    type("Password", password);
    type("Repeat password", password);
    press("Continue");

    expect(await screen.findByText(sentence)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Generate a passphrase" })).toBeTruthy();
    expect(calls.some((call) => call.command === "account_register")).toBe(false);
  },
);

test("the floor is asked for in the text: at least 14 characters, and the two reasons", async () => {
  launch();
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  press("Create account");

  expect(screen.getByText(/at least 14 characters\. A password that is short, or easy to guess/)).toBeTruthy();
});

test("Generate passphrase fills both fields, shows the passphrase once and copies it", async () => {
  const written: string[] = [];
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText: async (text: string) => void written.push(text) },
    configurable: true,
  });
  const calls = launch({ account_generate_passphrase: () => PASSPHRASE });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Create account");
  type("Email", "ana@example.com");

  press("Generate a passphrase");

  expect(await screen.findByText(PASSPHRASE)).toBeTruthy();
  expect((screen.getByLabelText("Password") as HTMLInputElement).value).toBe(PASSPHRASE);
  expect((screen.getByLabelText("Repeat password") as HTMLInputElement).value).toBe(PASSPHRASE);
  expect(calls.find((call) => call.command === "account_generate_passphrase")?.args).toEqual({
    email: "ana@example.com",
  });
  press("Copy the passphrase");
  await waitFor(() => expect(written).toEqual([PASSPHRASE]));
  // Typing by hand replaces the generated one on screen.
  type("Password", "something else entirely");
  expect(screen.queryByText(PASSPHRASE)).toBeNull();
});

test("the generated passphrase is handed to the Mac as a secret, and the browser's clipboard never sees it", async () => {
  const written: string[] = [];
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText: async (text: string) => void written.push(text) },
    configurable: true,
  });
  const calls = launch({ account_generate_passphrase: () => PASSPHRASE, copy_secret: () => true });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Create account");
  type("Email", "ana@example.com");
  press("Generate a passphrase");
  await screen.findByText(PASSPHRASE);

  press("Copy the passphrase");

  await waitFor(() =>
    expect(calls.filter((call) => call.command === "copy_secret").map((call) => call.args)).toEqual([{ text: PASSPHRASE }]),
  );
  expect(written).toEqual([]);
});

test("show and hide turn both password fields visible and back, and the button says which it will do", async () => {
  launch();
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Create account");

  expect(screen.getByLabelText("Password").getAttribute("type")).toBe("password");
  press("Show the password");
  expect(screen.getByLabelText("Password").getAttribute("type")).toBe("text");
  expect(screen.getByLabelText("Repeat password").getAttribute("type")).toBe("text");
  press("Hide the password");
  expect(screen.getByLabelText("Repeat password").getAttribute("type")).toBe("password");
});

test("two different passwords cannot be sent", async () => {
  launch();
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Create account");
  type("Email", "ana@example.com");
  type("Password", PASSPHRASE);
  type("Repeat password", PASSPHRASE.replace("maple", "mople"));

  expect(screen.getByText("The two passwords are not the same.")).toBeTruthy();
  expect((screen.getByRole("button", { name: "Continue" }) as HTMLButtonElement).disabled).toBe(true);
});

test("wrong or old code: the app says the code does not work, offers another, and no words are made", async () => {
  const calls = launch({
    account_register: () => codeStep("register"),
    account_submit_code: () => refusal("invalid_code"),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Create account");
  type("Email", "ana@example.com");
  type("Password", PASSPHRASE);
  type("Repeat password", PASSPHRASE);
  press("Continue");
  await screen.findByRole("heading", { name: "Check your email" });

  type("Code", "12345678");
  press("Continue");

  expect(
    await screen.findByText(/This code does not work: it may be wrong, too old or already used\. Send another\./),
  ).toBeTruthy();
  expect(screen.getByRole("button", { name: /Send again/ })).toBeTruthy();
  expect(screen.queryByText("Your account's recovery words")).toBeNull();
  expect(calls.some((call) => call.command === "account_confirm_words")).toBe(false);
});

test("a code whose step is over takes the owner back to Sign in with the reason", async () => {
  launch({ account_sign_in: () => codeStep("login"), account_submit_code: () => refusal("code_expired") });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  signIn();
  await screen.findByRole("heading", { name: "Check your email" });

  type("Code", "12345678");
  press("Continue");

  expect(await screen.findByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
  expect(screen.getByText("This step is over. Start again.")).toBeTruthy();
});

test("the code is one field: a paste with spaces or dashes fills it, and only eight digits are kept", async () => {
  launch({ account_sign_in: () => codeStep("login") });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  signIn();
  await screen.findByRole("heading", { name: "Check your email" });

  type("Code", "1234 5678-9");

  expect((screen.getByLabelText("Code") as HTMLInputElement).value).toBe("12345678");
  expect((screen.getByRole("button", { name: "Continue" }) as HTMLButtonElement).disabled).toBe(false);
  type("Code", "1234567");
  expect((screen.getByRole("button", { name: "Continue" }) as HTMLButtonElement).disabled).toBe(true);
});

test("recovery key confirmed: the words are shown, three are retyped, then the account exists and the app asks for a storage", async () => {
  let asked: number[] = [];
  let account = accountState();
  const calls = launch({
    account_register: () => codeStep("register"),
    account_submit_code: () => ({ step: "words", words: ACCOUNT_WORDS }),
    account_confirm_words: (args) => {
      const answers = args.answers as { index: number; word: string }[];
      asked = answers.map((answer) => answer.index);
      account = signedIn();
      return { ok: true, next: { step: "done", stage: "connect" } };
    },
    account_state: () => account,
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Create account");
  type("Email", "ana@example.com");
  type("Password", PASSPHRASE);
  type("Repeat password", PASSPHRASE);
  press("Continue");
  await screen.findByRole("heading", { name: "Check your email" });
  type("Code", "12345678");
  press("Continue");

  expect(await screen.findByRole("heading", { name: "Your account's recovery words" })).toBeTruthy();
  expect(screen.queryByText(/This storage's words|this storage's words/)).toBeNull();
  press("Show words");
  press("Continue");
  await screen.findByRole("heading", { name: "Check your words" });
  const inputs = Array.from(document.querySelectorAll<HTMLInputElement>("input[id^=recovery-word-]"));
  expect(inputs).toHaveLength(3);
  for (const input of inputs) {
    const position = Number(input.id.replace("recovery-word-", ""));
    fireEvent.change(input, { target: { value: ACCOUNT_WORDS[position] } });
  }
  press("Create my account");

  await waitFor(() => expect(calls.some((call) => call.command === "account_confirm_words")).toBe(true));
  expect(asked).toHaveLength(3);
  // Signed in with no storage: the add-storage screen, with Log out.
  expect(await screen.findByRole("heading", { name: "Add your storage" }, { timeout: 3000 })).toBeTruthy();
});

test("a wrong retyped word marks it and nothing is created", async () => {
  launch({
    account_register: () => codeStep("register"),
    account_submit_code: () => ({ step: "words", words: ACCOUNT_WORDS }),
    account_confirm_words: (args) => ({ ok: false, wrong: [(args.answers as { index: number }[])[0].index] }),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Create account");
  type("Email", "ana@example.com");
  type("Password", PASSPHRASE);
  type("Repeat password", PASSPHRASE);
  press("Continue");
  await screen.findByRole("heading", { name: "Check your email" });
  type("Code", "12345678");
  press("Continue");
  await screen.findByRole("heading", { name: "Your account's recovery words" });
  press("Show words");
  press("Continue");
  await screen.findByRole("heading", { name: "Check your words" });
  for (const input of document.querySelectorAll<HTMLInputElement>("input[id^=recovery-word-]"))
    fireEvent.change(input, { target: { value: "nope" } });
  press("Create my account");

  expect((await screen.findAllByText(/This word does not match/)).length).toBeGreaterThan(0);
  expect(screen.getByRole("heading", { name: "Check your words" })).toBeTruthy();
});

test("the answer was lost: pressing Create again sends the same three words, and the button is usable again", async () => {
  let attempts = 0;
  const sent: string[] = [];
  launch({
    account_register: () => codeStep("register"),
    account_submit_code: () => ({ step: "words", words: ACCOUNT_WORDS }),
    account_confirm_words: (args) => {
      attempts += 1;
      sent.push(JSON.stringify(args.answers));
      if (attempts === 1) refusal("no_answer");
      return { ok: true, next: { step: "done", stage: "connect" } };
    },
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Create account");
  type("Email", "ana@example.com");
  type("Password", PASSPHRASE);
  type("Repeat password", PASSPHRASE);
  press("Continue");
  await screen.findByRole("heading", { name: "Check your email" });
  type("Code", "12345678");
  press("Continue");
  await screen.findByRole("heading", { name: "Your account's recovery words" });
  press("Show words");
  press("Continue");
  await screen.findByRole("heading", { name: "Check your words" });
  for (const input of document.querySelectorAll<HTMLInputElement>("input[id^=recovery-word-]")) {
    fireEvent.change(input, { target: { value: ACCOUNT_WORDS[Number(input.id.replace("recovery-word-", ""))] } });
  }
  press("Create my account");

  expect(await screen.findByText(/The request was sent but no answer came back/)).toBeTruthy();
  expect((screen.getByRole("button", { name: "Create my account" }) as HTMLButtonElement).disabled).toBe(false);
  press("Create my account");
  await waitFor(() => expect(attempts).toBe(2));
  expect(sent[0]).toBe(sent[1]);
});

test("second Mac: the right email and password, then the code, open the library of the account's storage", async () => {
  const calls = launch({
    account_sign_in: () => codeStep("login"),
    account_submit_code: () => ({ step: "done", stage: "ready" }),
    account_state: () => accountState(),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  signIn();
  expect(await screen.findByText("We sent an eight-digit code to ana@example.com.")).toBeTruthy();
  type("Code", "12345678");
  press("Continue");

  expect(await screen.findByText("No archives")).toBeTruthy();
  expect(calls.find((call) => call.command === "account_sign_in")?.args).toEqual({
    email: "ana@example.com",
    password: "a long password here",
  });
  expect(calls.find((call) => call.command === "account_submit_code")?.args).toEqual({ code: "12345678" });
});

test("wrong email or password: the app says only that one of them is wrong, and no code is asked for", async () => {
  launch({ account_sign_in: () => refusal("wrong_credentials") });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  signIn();

  expect(await screen.findByText("The email or the password is wrong.")).toBeTruthy();
  expect(screen.queryByRole("heading", { name: "Check your email" })).toBeNull();
  // Neither field is marked, so the sentence does not hint at which one it was.
  expect(screen.getByLabelText("Email").getAttribute("aria-invalid")).toBeNull();
  expect(screen.getByLabelText("Password").getAttribute("aria-invalid")).toBeNull();
});

test("wrong or old sign-in code: the app says so, offers another, and nothing of the account reaches this Mac", async () => {
  const calls = launch({
    account_sign_in: () => codeStep("login"),
    account_submit_code: () => refusal("invalid_code"),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  signIn();
  await screen.findByRole("heading", { name: "Check your email" });

  type("Code", "87654321");
  press("Continue");

  expect(await screen.findByText(/This code does not work/)).toBeTruthy();
  expect(screen.getByRole("button", { name: /Send again/ })).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Check your email" })).toBeTruthy();
  expect(calls.some((call) => call.command === "list_archives")).toBe(false);
});

test("no mail arrives: Send again waits a minute with a countdown, and a Mac with no storage is told nothing of one", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const calls = launch({ account_sign_in: () => codeStep("login"), account_resend_code: () => codeStep("login") });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  signIn();
  await screen.findByRole("heading", { name: "Check your email" });

  /** The Send again button. */
  const again = () => screen.getByRole("button", { name: /Send again/ }) as HTMLButtonElement;
  expect(again().textContent).toBe("Send again in 1 min");
  expect(again().disabled).toBe(true);
  expect(screen.queryByText(/keeps working|without an account/)).toBeNull();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(RESEND_AFTER_MS - 10_000);
  });
  expect(again().textContent).toBe("Send again in 10 s");
  await act(async () => {
    await vi.advanceTimersByTimeAsync(10_500);
  });
  expect(again().textContent).toBe("Send again");
  expect(again().disabled).toBe(false);

  fireEvent.click(again());
  expect(await screen.findByText("Another code is on its way.")).toBeTruthy();
  expect(calls.filter((call) => call.command === "account_resend_code")).toHaveLength(1);
  expect(again().disabled).toBe(true);
});

test("Back from the code step cancels the flow and shows Sign in again", async () => {
  const calls = launch({ account_sign_in: () => codeStep("login"), account_cancel: () => null });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  signIn();
  await screen.findByRole("heading", { name: "Check your email" });

  press("Back");

  expect(await screen.findByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
  expect(calls.filter((call) => call.command === "account_cancel")).toHaveLength(1);
  // The password is not kept for the next try.
  expect((screen.getByLabelText("Password") as HTMLInputElement).value).toBe("");
});

test("right recovery key: email and 24 words, then the code, then a new password, and the account opens", async () => {
  const calls = launch({
    account_recover: () => codeStep("recover"),
    account_submit_code: () => ({ step: "newPassword" }),
    account_finish_recovery: () => ({ step: "done", stage: "ready" }),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  press("Forgot password?");
  expect(screen.getByRole("heading", { name: "Forgot your password?" })).toBeTruthy();
  type("Email", "ana@example.com");
  // Spaces, commas, line breaks and capitals all work.
  const typed = ACCOUNT_WORDS.map((word, index) => (index % 2 ? word.toUpperCase() : word)).join(",\n ");
  type("The 24 recovery words", typed);
  press("Continue");
  await screen.findByRole("heading", { name: "Check your email" });
  type("Code", "12345678");
  press("Continue");
  await screen.findByRole("heading", { name: "Choose a new password" });
  expect(
    screen.getByText("Any connected Google or GitHub account no longer signs in until you connect it again in Settings."),
  ).toBeTruthy();
  type("Password", PASSPHRASE);
  type("Repeat password", PASSPHRASE);
  press("Set the new password");

  expect(await screen.findByText("No archives")).toBeTruthy();
  expect(calls.find((call) => call.command === "account_recover")?.args).toEqual({
    email: "ana@example.com",
    words: typed,
  });
  expect(calls.find((call) => call.command === "account_finish_recovery")?.args).toEqual({ password: PASSPHRASE });
});

test("no recovery key: the app explains that the account cannot be opened, what that means for storages, and that a storage's own words open it", async () => {
  launch();
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Forgot password?");

  expect(screen.queryByText(/Without the password and the 24 recovery words the account cannot be opened/)).toBeNull();
  press("I do not have the words");

  const lost = screen.getByText(/Without the password and the 24 recovery words the account cannot be opened/);
  expect(lost.textContent).toContain("except on a Mac that is still set up");
  expect(lost.textContent).toContain("A storage that has words of its own opens with those.");
});

test("wrong recovery words: the app says they are not this account's, reminds that a storage's words do not open it, and changes nothing", async () => {
  const calls = launch({ account_recover: () => refusal("wrong_words") });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Forgot password?");
  type("Email", "ana@example.com");
  type("The 24 recovery words", ACCOUNT_WORDS.join(" "));

  press("Continue");

  expect(
    await screen.findByText(
      "These are not this account's recovery words. The words of a storage do not open the account.",
    ),
  ).toBeTruthy();
  expect(screen.queryByRole("heading", { name: "Check your email" })).toBeNull();
  expect(calls.some((call) => call.command === "account_submit_code")).toBe(false);
});

test("words that are not recovery words are refused on this Mac, naming the word, before anything is sent", async () => {
  const calls = launch();
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Forgot password?");
  type("Email", "ana@example.com");
  type("The 24 recovery words", `abandon ability ablee ${ACCOUNT_WORDS.slice(3).join(" ")}`);

  press("Continue");

  expect(await screen.findByText("Word 3 is not one of the recovery words. Check how it is spelled.")).toBeTruthy();
  expect(calls.some((call) => call.command === "account_recover")).toBe(false);
});

test("too few words are refused on this Mac with the count", async () => {
  launch();
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Forgot password?");
  type("Email", "ana@example.com");
  type("The 24 recovery words", "abandon ability able");

  press("Continue");

  expect(await screen.findByText("3 of 24 words typed. Type all 24.")).toBeTruthy();
});

test("too many attempts says how long to wait, in minutes", async () => {
  launch({ account_sign_in: () => refusal("too_many_attempts", 180) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  signIn();

  expect(await screen.findByText("Too many attempts. Try again in 3 minutes.")).toBeTruthy();
});

test("a client that is too old: Sign in says an update is needed, looks for one, and offers it there", async () => {
  // At launch no release is known; the one the refusal makes the app look for is found when asked.
  const found = { version: "0.3.0" as string | null };
  fakeUpdater(null);
  launch({ account_sign_in: () => refusal("upgrade_required") });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  expect(screen.queryByRole("button", { name: /^Update to/ })).toBeNull();
  const fake = fakeUpdater(found.version);
  const checksBefore = fake.checks;

  signIn();

  expect(
    await screen.findByText(
      /This version of Rckeep is too old for the account service\. Update Rckeep, then try again\./,
    ),
  ).toBeTruthy();
  expect(await screen.findByRole("button", { name: "Update to 0.3.0" })).toBeTruthy();
  expect(fake.checks).toBeGreaterThan(checksBefore);
});

test("the service refusing the version after the code was asked for looks for the update too", async () => {
  fakeUpdater(null);
  launch({ account_sign_in: () => codeStep("login"), account_submit_code: () => refusal("upgrade_required") });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  signIn();
  await screen.findByRole("heading", { name: "Check your email" });
  const fake = fakeUpdater("0.3.0");

  type("Code", "12345678");
  press("Continue");

  expect(await screen.findByRole("button", { name: "Update to 0.3.0" })).toBeTruthy();
  expect(fake.checks).toBeGreaterThan(0);
});

test("the forms leave the checking of an address to the service, so the system's own untranslated bubble never shows", async () => {
  launch();
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  expect((screen.getByLabelText("Email").closest("form") as HTMLFormElement).noValidate).toBe(true);
});

test("the Own server disclosure checks the address before anything is sent, says which server is used, and goes back to the hosted one", async () => {
  let server = { server: "api.rckeep.com", hostedServer: true };
  const calls = launch({
    account_state: () => accountState(server),
    account_set_server: (args) => {
      if (args.address === "http://plain.example.org") refusal("not_https");
      server =
        args.address === null
          ? { server: "api.rckeep.com", hostedServer: true }
          : { server: "keep.example.org", hostedServer: false };
      return accountState(server);
    },
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  expect(screen.queryByLabelText("Server address")).toBeNull();

  press("Own server");
  expect(screen.getByText("Using the Rckeep server: api.rckeep.com")).toBeTruthy();
  type("Server address", "http://plain.example.org");
  press("Use this server");
  expect(await screen.findByText("The server must use a secure address that starts with https.")).toBeTruthy();
  expect(screen.getByText("Using the Rckeep server: api.rckeep.com")).toBeTruthy();

  type("Server address", "https://keep.example.org");
  press("Use this server");
  expect(await screen.findByText("Using your own server: keep.example.org")).toBeTruthy();
  expect(calls.filter((call) => call.command === "account_set_server").map((call) => call.args.address)).toEqual([
    "http://plain.example.org",
    "https://keep.example.org",
  ]);

  press("Use the Rckeep server");
  expect(await screen.findByText("Using the Rckeep server: api.rckeep.com")).toBeTruthy();
  expect(calls[calls.length - 1].args).toEqual({ address: null });
});

test.each([
  ["invalid_address", "This is not a valid server address."],
  ["not_https", "The server must use a secure address that starts with https."],
  ["invalid_certificate", "The server's certificate is not valid."],
  ["redirect_refused", "The server sends you to another address, which Rckeep does not follow."],
  ["other_address", "This server is set up for another address. Use that one, or correct the address it is set up for."],
  ["incompatible_server", "This address is not an account service that this version of Rckeep understands."],
] as const)("an own server refused for %s says so and nothing is saved", async (code, sentence) => {
  launch({ account_set_server: () => refusal(code) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Own server");
  type("Server address", "https://nope.example.org");

  press("Use this server");

  expect(await screen.findByText(sentence)).toBeTruthy();
  expect(screen.getByText("Using the Rckeep server: api.rckeep.com")).toBeTruthy();
});

test("the server that receives what is typed is named on the form before anything is opened, and on the code step", async () => {
  launch({
    account_state: () => accountState({ server: "https://keep.example.org:8443", hostedServer: false }),
    // The step names the server of its own flow, whichever is chosen by now.
    account_sign_in: () => ({ ...codeStep("login"), server: "https://mail.example.org:8443" }),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  expect(screen.getByText("Using your own server: keep.example.org:8443")).toBeTruthy();
  press("Create account");
  expect(screen.getByText("Using your own server: keep.example.org:8443")).toBeTruthy();
  press("Back to Sign in");
  signIn();

  await screen.findByRole("heading", { name: "Check your email" });
  expect(
    screen.getByText("The mail names the server mail.example.org:8443. Do not type a code whose mail names another one."),
  ).toBeTruthy();
});

test("the hosted server is named without opening anything", async () => {
  launch();
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  expect(screen.queryByLabelText("Server address")).toBeNull();
  expect(screen.getByText("Using the Rckeep server: api.rckeep.com")).toBeTruthy();
});

test("nothing can be sent while a server is being asked, and the one before is named until it was accepted", async () => {
  let accepted: (state: AccountState) => void = () => {};
  const calls = launch({
    account_state: () => accountState({ googleAvailable: true }),
    account_set_server: () => new Promise<AccountState>((resolve) => (accepted = resolve)),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  type("Email", "ana@example.com");
  type("Password", "correct horse battery staple");
  press("Own server");
  type("Server address", "https://keep.example.org");
  press("Use this server");

  const disabled = (name: string) => (screen.getByRole("button", { name }) as HTMLButtonElement).disabled;
  for (const name of ["Sign in", "Create account", "Forgot password?", "Continue with Google", "Own server"])
    expect(disabled(name), name).toBe(true);
  fireEvent.submit(screen.getByLabelText("Email").closest("form") as HTMLFormElement);
  expect(calls.some((call) => call.command === "account_sign_in")).toBe(false);
  expect(screen.getByText("Using the Rckeep server: api.rckeep.com")).toBeTruthy();

  accepted(accountState({ server: "https://keep.example.org", hostedServer: false }));
  expect(await screen.findByText("Using your own server: keep.example.org")).toBeTruthy();
  expect(disabled("Sign in")).toBe(false);
});

test("the server does not change under something that is being sent", async () => {
  const calls = launch({
    account_state: () => accountState({ server: "https://keep.example.org", hostedServer: false }),
    account_sign_in: () => new Promise<AccountStep>(() => {}),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  type("Server address", "https://other.example.org");
  signIn();
  await screen.findByText("Sending…");

  for (const name of ["Use this server", "Use the Rckeep server"])
    expect((screen.getByRole("button", { name }) as HTMLButtonElement).disabled, name).toBe(true);
  press("Use this server");
  expect(calls.some((call) => call.command === "account_set_server")).toBe(false);
});

test("an account bound to its own server opens with the disclosure open and a long address wraps in its line", async () => {
  const longServer = "keep.internal.example-company-name.com/rckeep/account-service/v1/with/a/long/path";
  launch({ account_state: () => accountState({ server: longServer, hostedServer: false }) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  const line = screen.getByText(`Using your own server: ${longServer}`);
  expect(line.className).toContain("break-words");
  expect(screen.getByLabelText("Server address")).toBeTruthy();
});

test("Google is not set up: Continue with Google is not shown", async () => {
  launch({ account_state: () => accountState({ googleAvailable: false }) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  expect(screen.queryByRole("button", { name: "Continue with Google" })).toBeNull();
});

test("Google not asked yet (null) shows no button either", async () => {
  launch({ account_state: () => accountState({ googleAvailable: null }) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  expect(screen.queryByRole("button", { name: "Continue with Google" })).toBeNull();
});

/** Starts the app on Sign in with Google set up. */
function launchGoogle(handlers: Handlers = {}, stage: Stage = "connect") {
  return launch({ account_state: () => accountState({ googleAvailable: true }), ...handlers }, stage);
}

test("back from the browser: six words to type on a Mac already signed in, with the time left and a way to use the 24 words", async () => {
  const calls = launchGoogle({
    account_oauth_start: () => ({ step: "approval", words: SIX_WORDS, expiresInSeconds: 600 }),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  press("Continue with Google");

  expect(await screen.findByRole("heading", { name: "Approve this Mac" })).toBeTruthy();
  const words = within(screen.getByRole("list", { name: "The six words to type on the other Mac" })).getAllByRole(
    "listitem",
  );
  expect(words.map((item) => item.textContent)).toEqual(SIX_WORDS.map((word, index) => `${index + 1}${word}`));
  expect(screen.getByText("The request ends in 10 min.")).toBeTruthy();
  expect(screen.getByText(/On that Mac a request for this one appears\. Type these six words there\./)).toBeTruthy();
  expect(screen.getByRole("button", { name: "Use the 24 words instead" })).toBeTruthy();
  expect(calls.filter((call) => call.command === "account_oauth_start")).toHaveLength(1);
});

test("while the browser is open the app waits, and Cancel gives up", async () => {
  let release: (step: AccountStep) => void = () => {};
  const calls = launchGoogle({
    account_oauth_start: () => new Promise((resolve) => (release = resolve)),
    account_cancel: () => null,
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  press("Continue with Google");
  expect(await screen.findByRole("heading", { name: "Continue in your browser" })).toBeTruthy();
  expect(screen.getByText("Waiting for the browser…")).toBeTruthy();
  press("Cancel");

  expect(await screen.findByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
  expect(calls.filter((call) => call.command === "account_cancel")).toHaveLength(1);
  // The browser answering afterwards changes nothing.
  await act(async () => release({ step: "approval", words: SIX_WORDS, expiresInSeconds: 600 }));
  expect(screen.getByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
});

test.each([
  ["oauth_cancelled", "Google sign-in was cancelled. Nothing changed."],
  ["registration_closed", "Sign-up is not open for this address."],
  [
    "address_has_account",
    "This address already has an account. Sign in to it the way it was made; Google or GitHub can then be connected in Settings.",
  ],
  ["oauth_failed", "Google sign-in did not work. Try again."],
  ["oauth_not_configured", "Google sign-in is not set up on this server."],
] as const)("Google ends with %s: the app is back at Sign in and says so", async (code, sentence) => {
  launchGoogle({ account_oauth_start: () => refusal(code) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  press("Continue with Google");

  expect(await screen.findByText(sentence)).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
});

test("the 24 words instead: the account opens on this Mac without a mailed code", async () => {
  const calls = launchGoogle({
    account_oauth_start: () => ({ step: "approval", words: SIX_WORDS, expiresInSeconds: 600 }),
    account_oauth_use_words: () => ({ step: "done", stage: "ready" }),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Continue with Google");
  await screen.findByRole("heading", { name: "Approve this Mac" });

  press("Use the 24 words instead");
  type("The 24 recovery words", ACCOUNT_WORDS.join("\n"));
  press("Open the account");

  expect(await screen.findByText("No archives")).toBeTruthy();
  expect(calls.some((call) => call.command === "account_submit_code")).toBe(false);
  expect(calls.find((call) => call.command === "account_oauth_use_words")?.args).toEqual({
    words: ACCOUNT_WORDS.join("\n"),
  });
});

test("the 24 words instead: other words are refused, a mistyped word is named on this Mac, and Back returns to the six words", async () => {
  launchGoogle({
    account_oauth_start: () => ({ step: "approval", words: SIX_WORDS, expiresInSeconds: 600 }),
    account_oauth_use_words: () => refusal("wrong_words"),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Continue with Google");
  await screen.findByRole("heading", { name: "Approve this Mac" });
  press("Use the 24 words instead");

  type("The 24 recovery words", `${ACCOUNT_WORDS.slice(0, 4).join(" ")} abandonn ${ACCOUNT_WORDS.slice(5).join(" ")}`);
  press("Open the account");
  expect(await screen.findByText("Word 5 is not one of the recovery words. Check how it is spelled.")).toBeTruthy();

  type("The 24 recovery words", ACCOUNT_WORDS.join(" "));
  press("Open the account");
  expect(
    await screen.findByText(
      "These are not this account's recovery words. The words of a storage do not open the account.",
    ),
  ).toBeTruthy();

  press("Back");
  expect(await screen.findByRole("heading", { name: "Approve this Mac" })).toBeTruthy();
});

test("the other Mac typed the wrong words: the new Mac says they did not match and keeps the same six words", async () => {
  launchGoogle({ account_oauth_start: () => ({ step: "approval", words: SIX_WORDS, expiresInSeconds: 600 }) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Continue with Google");
  await screen.findByRole("heading", { name: "Approve this Mac" });

  await act(async () => {
    await emit(OAUTH_EVENT, { code: "words_mismatch" });
  });

  expect(
    await screen.findByText("The words typed did not match the ones shown. They can be typed again."),
  ).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Approve this Mac" })).toBeTruthy();
  expect(
    within(screen.getByRole("list", { name: "The six words to type on the other Mac" })).getAllByRole("listitem"),
  ).toHaveLength(6);
});

test.each([
  ["approval_ended", "This request ended: it ran out of time, was denied, or had too many wrong words."],
  ["oauth_cancelled", "Google sign-in was cancelled. Nothing changed."],
])("the request ended by itself (%s): the new Mac is back at Sign in and says so", async (code, sentence) => {
  launchGoogle({
    account_oauth_start: () => ({ step: "approval", words: SIX_WORDS, expiresInSeconds: 600 }),
    account_cancel: () => null,
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Continue with Google");
  await screen.findByRole("heading", { name: "Approve this Mac" });

  await act(async () => {
    await emit(OAUTH_EVENT, { code });
  });

  const shown = await screen.findByText(sentence);
  expect(shown).toBeTruthy();
  // The form has no button for the 24 words, so its notice does not point at one.
  expect(shown.textContent).not.toMatch(/24 words|Start again/);
  expect(screen.getByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
});

test("approved: the answer arrives as a step, the account reads as signed in by then, and the library opens", async () => {
  let account = accountState({ googleAvailable: true });
  const calls = launch({
    account_state: () => account,
    account_oauth_start: () => ({ step: "approval", words: SIX_WORDS, expiresInSeconds: 600 }),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Continue with Google");
  await screen.findByRole("heading", { name: "Approve this Mac" });

  account = signedIn();
  await act(async () => {
    await emit(OAUTH_EVENT, { step: "done", stage: "ready" } satisfies AccountStep);
  });

  expect(await screen.findByText("No archives")).toBeTruthy();
  expect(screen.queryByRole("heading", { name: "Add your storage" })).toBeNull();
  expect(calls.some((call) => call.command === "account_cancel")).toBe(false);
});

test("nobody answers in ten minutes: the countdown ends and the screen says the request ended, with a way back", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  launchGoogle({ account_oauth_start: () => ({ step: "approval", words: SIX_WORDS, expiresInSeconds: 600 }) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Continue with Google");
  await screen.findByRole("heading", { name: "Approve this Mac" });

  await act(async () => {
    await vi.advanceTimersByTimeAsync(601_000);
  });

  expect(screen.getByText(/This request ended: it was denied, it ran out of time/)).toBeTruthy();
  expect(screen.getByRole("button", { name: "Back to Sign in" })).toBeTruthy();
});

test("a new Google account whose address Google does not vouch for gets a code first, then the 24 words", async () => {
  launchGoogle({
    account_oauth_start: () => codeStep("register", "ana@corp.example"),
    account_submit_code: () => ({ step: "words", words: ACCOUNT_WORDS }),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  press("Continue with Google");
  expect(await screen.findByRole("heading", { name: "Check your email" })).toBeTruthy();
  type("Code", "12345678");
  press("Continue");

  expect(await screen.findByRole("heading", { name: "Your account's recovery words" })).toBeTruthy();
});

test("a new Google account vouched for by Google goes straight to the 24 words", async () => {
  launchGoogle({ account_oauth_start: () => ({ step: "words", words: ACCOUNT_WORDS }) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  press("Continue with Google");

  expect(await screen.findByRole("heading", { name: "Your account's recovery words" })).toBeTruthy();
});

test.each([
  [
    "no_answer",
    "The request was sent but no answer came back, so it is not known whether it worked. Check, then try again.",
  ],
  ["code_expired", "This step is over. Start again."],
] as const)("the 24 words instead refused with %s ends the flow: Sign in shows the reason", async (code, sentence) => {
  launchGoogle({
    account_oauth_start: () => ({ step: "approval", words: SIX_WORDS, expiresInSeconds: 600 }),
    account_oauth_use_words: () => refusal(code),
    account_cancel: () => null,
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });
  press("Continue with Google");
  await screen.findByRole("heading", { name: "Approve this Mac" });
  press("Use the 24 words instead");
  type("The 24 recovery words", ACCOUNT_WORDS.join(" "));

  press("Open the account");

  expect(await screen.findByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
  expect(screen.getByText(sentence)).toBeTruthy();
});

test("Continue with Google carries Google's mark, keeps its own words as its name and captions itself with them", async () => {
  launchGoogle();
  render(<App />);

  const button = await screen.findByRole("button", { name: "Continue with Google" });

  expect(button.querySelector("svg[aria-hidden]")?.querySelectorAll("path")).toHaveLength(4);
  fireEvent.pointerMove(button, { pointerType: "mouse" });
  expect((await screen.findByRole("tooltip")).textContent).toBe("Continue with Google");
});

/** Starts the app on Sign in with GitHub set up, and Google too. */
function launchGitHub(handlers: Handlers = {}, stage: Stage = "connect") {
  return launch(
    { account_state: () => accountState({ googleAvailable: true, githubAvailable: true }), ...handlers },
    stage,
  );
}

test("Continue with GitHub is shown directly under Continue with Google, and only when the service has GitHub", async () => {
  launchGitHub();
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  const names = screen.getAllByRole("button").map((button) => button.textContent);
  expect(names.indexOf("Continue with GitHub")).toBe(names.indexOf("Continue with Google") + 1);
});

test.each([false, null])("GitHub not set up (%s): Continue with GitHub is not shown, and Google's still is", async (available) => {
  launch({ account_state: () => accountState({ googleAvailable: true, githubAvailable: available }) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  expect(screen.queryByRole("button", { name: "Continue with GitHub" })).toBeNull();
  expect(screen.getByRole("button", { name: "Continue with Google" })).toBeTruthy();
});

test("GitHub alone is offered when Google is not set up", async () => {
  launch({ account_state: () => accountState({ githubAvailable: true }) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  expect(screen.getByRole("button", { name: "Continue with GitHub" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Continue with Google" })).toBeNull();
});

test("Continue with GitHub carries a one-colour mark that follows the text and captions itself", async () => {
  launchGitHub();
  render(<App />);

  const button = await screen.findByRole("button", { name: "Continue with GitHub" });

  const paths = button.querySelector("svg[aria-hidden]")?.querySelectorAll("path");
  expect(paths).toHaveLength(1);
  expect(paths?.[0].getAttribute("fill")).toBe("currentColor");
  fireEvent.pointerMove(button, { pointerType: "mouse" });
  expect((await screen.findByRole("tooltip")).textContent).toBe("Continue with GitHub");
});

test("back from GitHub: the browser is waited for in GitHub's name, then six words are shown", async () => {
  let release: (step: AccountStep) => void = () => {};
  const calls = launchGitHub({ account_oauth_start: () => new Promise((resolve) => (release = resolve)) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  press("Continue with GitHub");

  expect(await screen.findByText("Finish signing in with GitHub in the page that opened, then come back here.")).toBeTruthy();
  expect(calls.find((call) => call.command === "account_oauth_start")?.args).toEqual({ provider: "github" });
  await act(async () => release({ step: "approval", words: SIX_WORDS, expiresInSeconds: 600 }));
  expect(await screen.findByRole("heading", { name: "Approve this Mac" })).toBeTruthy();
  expect(screen.getByText(/^GitHub confirmed who you are\./)).toBeTruthy();
});

test.each([
  ["oauth_cancelled", "GitHub sign-in was cancelled. Nothing changed."],
  ["oauth_failed", "GitHub sign-in did not work. Try again."],
  ["oauth_not_configured", "GitHub sign-in is not set up on this server."],
  [
    "github_no_email",
    "This GitHub account has no verified primary email address. Verify one on GitHub, then try again.",
  ],
  [
    "address_has_account",
    "This address already has an account. Sign in to it the way it was made; Google or GitHub can then be connected in Settings.",
  ],
] as const)("GitHub ends with %s: the app is back at Sign in and says so", async (code, sentence) => {
  launchGitHub({ account_oauth_start: () => refusal(code) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  press("Continue with GitHub");

  expect(await screen.findByText(sentence)).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
});

test("a GitHub address that gets a mailed code is asked for it before any words", async () => {
  launchGitHub({
    account_oauth_start: () => codeStep("register", "new@own-domain.example"),
    account_submit_code: () => ({ step: "words", words: ACCOUNT_WORDS }),
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  press("Continue with GitHub");
  expect(await screen.findByRole("heading", { name: "Check your email" })).toBeTruthy();
  type("Code", "12345678");
  press("Continue");

  expect(await screen.findByRole("heading", { name: "Your account's recovery words" })).toBeTruthy();
});

const LEGAL_SENTENCE = "By using an Rckeep account, you agree to the Terms of Use and have read the Privacy Policy.";

/** The legal line of the screen, or null when there is none. */
function legalLine() {
  return screen.queryByText((_, element) => element?.tagName === "P" && element.textContent === LEGAL_SENTENCE);
}

test("Sign in and Create account for the hosted service say that an account means accepting the Terms and reading the Privacy Policy", async () => {
  launch();
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  expect(legalLine()).toBeTruthy();
  expect(screen.getByRole("button", { name: "Terms of Use" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Privacy Policy" })).toBeTruthy();

  press("Create account");
  await screen.findByRole("heading", { name: "Create your account" });

  expect(legalLine()).toBeTruthy();
  expect(screen.getByRole("button", { name: "Terms of Use" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Privacy Policy" })).toBeTruthy();
  expect(screen.queryByRole("checkbox")).toBeNull();
});

test("an own server and Forgot password carry no legal line", async () => {
  launch({ account_state: () => accountState({ server: "keep.example.org", hostedServer: false }) });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  expect(legalLine()).toBeNull();
  expect(screen.queryByRole("button", { name: "Terms of Use" })).toBeNull();
});

test("Forgot password has no legal line even for the hosted service", async () => {
  launch();
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  press("Forgot password?");
  await screen.findByLabelText("The 24 recovery words");

  expect(legalLine()).toBeNull();
});

test("pressing Terms of Use or Privacy Policy asks for that page and nothing else, and a failure to open it changes nothing", async () => {
  const calls = launch({
    open_legal_page: (args) => {
      if (args.page === "privacy") throw "no browser";
      return null;
    },
  });
  render(<App />);
  await screen.findByRole("heading", { name: "Sign in to Rckeep" });

  press("Terms of Use");
  press("Privacy Policy");

  await waitFor(() => expect(calls.filter((call) => call.command === "open_legal_page")).toHaveLength(2));
  expect(calls.filter((call) => call.command === "open_legal_page").map((call) => call.args)).toEqual([
    { page: "terms" },
    { page: "privacy" },
  ]);
  expect(screen.getByRole("heading", { name: "Sign in to Rckeep" })).toBeTruthy();
});
