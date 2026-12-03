import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import ConfirmRecovery from "@/components/ConfirmRecovery";
import Notice from "@/components/Notice";
import WordsScreen from "@/components/WordsScreen";
import ApprovalWords from "@/components/account/ApprovalWords";
import CodeStep from "@/components/account/CodeStep";
import CredentialsForm, { type CredentialsMode } from "@/components/account/CredentialsForm";
import NewPasswordStep from "@/components/account/NewPasswordStep";
import OAuthWaiting from "@/components/account/OAuthWaiting";
import UseWordsStep from "@/components/account/UseWordsStep";
import {
  accountApi,
  type AccountError,
  type AccountState,
  type AccountStep,
  type OAuthProvider,
} from "@/lib/accountApi";
import { accountErrorText, isAccountError, toAccountError } from "@/lib/accountErrors";
import { api, type ConfirmResult, type Stage, type WordAnswer } from "@/lib/api";
import { subscribe } from "@/lib/subscribe";

/** What the screen is for: a first sign-in, signing in again after the session ended, or choosing the password of an account that has none. */
export type SignInPurpose = "signIn" | "signInAgain" | "setPassword";

type View =
  | { kind: "form" }
  | { kind: "code"; email: string; server: string; purpose: "register" | "login" | "recover"; canResend: boolean }
  | { kind: "words"; words: string[] }
  | { kind: "confirmWords"; words: string[] }
  | { kind: "newPassword" }
  | { kind: "oauth" }
  | { kind: "approval" }
  | { kind: "useWords" };

/** A browser sign-in approval under way: the six words and when the request ends. */
interface Approval {
  words: string[];
  deadline: number;
}

interface Props {
  account: AccountState;
  onAccount: (account: AccountState) => void;
  purpose?: SignInPurpose;
  /** True on a Mac that already has a storage: the code step says the archive keeps working. */
  hasStorage: boolean;
  /** Where the app goes once the account step is done. */
  onStage: (stage: Stage) => void;
  /** Leaves the screen, on a Mac that has a library to go back to. */
  onCancel?: () => void;
  /** Called when the service refuses this version of the app, so the update that fixes it can be looked for. */
  onUpgradeRequired: () => void;
  /** Something said above the form, such as that this Mac was logged out. */
  banner?: ReactNode;
}

/** The account screen: Sign in, Create account and Forgot password are one screen that changes, followed by the code, words, new-password and browser sign-in steps. */
export default function SignInScreen({
  account,
  onAccount,
  purpose = "signIn",
  hasStorage,
  onStage,
  onCancel,
  onUpgradeRequired,
  banner,
}: Props) {
  const { t } = useTranslation();
  const [view, setView] = useState<View>({ kind: "form" });
  const [mode, setMode] = useState<CredentialsMode>(purpose === "setPassword" ? "recover" : "signIn");
  const [email, setEmail] = useState(account.email ?? "");
  const [ended, setEnded] = useState<AccountError | null>(null);
  const [approval, setApproval] = useState<Approval | null>(null);
  const [mismatch, setMismatch] = useState<AccountError | null>(null);
  // A flow under way must be cancelled when the screen goes; one that never started or already finished has nothing to cancel.
  const started = useRef(false);
  const finished = useRef(false);
  // The next step a confirmed set of words led to, applied once the check screen has reported success.
  const afterConfirm = useRef<AccountStep | null>(null);
  // The provider of the sign-in last started, which the screens it leads to name.
  const [provider, setProvider] = useState<OAuthProvider>("google");
  // Bumped when the owner gives up on the browser, so the late answer of that wait is ignored.
  const oauthRun = useRef(0);
  // Counts what the form sent: an answer that comes after the screen moved on, or the owner left, is not applied.
  const attempt = useRef(0);
  const onAccountRef = useRef(onAccount);
  onAccountRef.current = onAccount;
  // The screen being shown, for what arrives by itself: a browser sign-in event only means something in its views.
  const showing = useRef<View["kind"]>("form");

  /** Marks a request as about to be sent: the flow counts as started, and the returned check says whether the screen still wants its answer. */
  const beginAttempt = useCallback(() => {
    started.current = true;
    const mine = ++attempt.current;
    return () => attempt.current === mine;
  }, []);

  /** Shows the screen a step asks for, or hands over to the app once the account step is done. */
  const applyStep = useCallback(
    (step: AccountStep, forEmail?: string) => {
      started.current = true;
      attempt.current += 1;
      if (forEmail) setEmail(forEmail);
      setEnded(null);
      switch (step.step) {
        case "code":
          setEmail(step.email);
          setView({ kind: "code", email: step.email, server: step.server, purpose: step.purpose, canResend: step.canResend });
          break;
        case "words":
          setView({ kind: "words", words: step.words });
          break;
        case "newPassword":
          setView({ kind: "newPassword" });
          break;
        case "approval":
          setApproval({ words: step.words, deadline: Date.now() + step.expiresInSeconds * 1000 });
          setMismatch(null);
          setView({ kind: "approval" });
          break;
        case "done":
          finished.current = true;
          onStage(step.stage);
          break;
      }
    },
    [onStage],
  );

  /** Goes back to the form, ending the flow under way and saying why when it ended by itself. */
  const backToForm = useCallback((reason: AccountError | null) => {
    oauthRun.current += 1;
    attempt.current += 1;
    if (started.current) void accountApi.cancel().catch(() => {});
    started.current = false;
    setApproval(null);
    setEnded(reason);
    setView({ kind: "form" });
  }, []);

  useEffect(
    () =>
      subscribe(
        accountApi.onOAuth((next) => {
          // Only a wait this screen is in the middle of can be answered; anything else is for a flow that is over.
          if (!["oauth", "approval", "useWords"].includes(showing.current)) return;
          if (!isAccountError(next)) return applyStep(next);
          // A wrong typing on the other Mac keeps the request open; any other refusal ends it.
          if (next.code === "words_mismatch") setMismatch(next);
          else backToForm(next);
        }),
      ),
    [applyStep, backToForm],
  );

  useEffect(
    () => () => {
      // What was sent and not yet answered is over with the screen: its answer will not be applied.
      attempt.current += 1;
      if (started.current && !finished.current) void accountApi.cancel().catch(() => {});
    },
    [],
  );

  // A Mac that is not signed in asks the service nothing until this screen is opened; what it offers comes with the account's state.
  useEffect(() => {
    // The answer is the news: while signed out the service publishes nothing by itself, and nothing at all when nothing changed.
    let stale = false;
    accountApi
      .sync()
      .then((fresh) => !stale && onAccountRef.current(fresh))
      .catch(() => {});
    return () => {
      stale = true;
    };
  }, []);

  // An account that is signed in while no flow is under way has nothing left to do on this screen, whatever pressed Cancel: the stage says where the app goes.
  useEffect(() => {
    if (purpose !== "signIn" || !account.signedIn || view.kind !== "form" || started.current) return;
    let stale = false;
    api
      .stage()
      .then((next) => !stale && onStage(next))
      .catch(() => {});
    return () => {
      stale = true;
    };
  }, [purpose, account.signedIn, view.kind, onStage]);

  /** Opens the browser for `chosen` and waits for what it brings back; pressed again after Cancel, only the newest wait counts. */
  async function startOAuth(chosen: OAuthProvider) {
    const run = ++oauthRun.current;
    attempt.current += 1;
    started.current = true;
    setProvider(chosen);
    setEnded(null);
    setView({ kind: "oauth" });
    try {
      const step = await accountApi.oauthStart(chosen);
      if (run === oauthRun.current) applyStep(step);
    } catch (failure) {
      if (run === oauthRun.current) backToForm(toAccountError(failure));
    }
  }

  /** Checks the three retyped words with the account's command and keeps the step it led to for when the screen has moved on. */
  async function confirmWords(answers: WordAnswer[]): Promise<ConfirmResult> {
    const result = await accountApi.confirmWords(answers);
    if (!result.ok) return result;
    afterConfirm.current = result.next;
    return { ok: true };
  }

  const heading =
    purpose === "setPassword" && mode === "recover"
      ? { title: t("account.setPassword.title"), description: t("account.setPassword.description") }
      : purpose === "signInAgain" && mode === "signIn"
        ? { title: t("account.signInAgain.title"), description: t("account.signInAgain.description") }
        : undefined;
  const banners = (
    <>
      {banner}
      {ended && (
        <Notice
          // The form has no button for the 24 words or for starting again, so its notice carries no instruction to press one.
          message={ended.code === "approval_ended" ? t("account.approvalSheet.ended") : accountErrorText(t, ended, undefined, provider)}
          onDismiss={() => setEnded(null)}
        />
      )}
    </>
  );

  showing.current = view.kind;

  switch (view.kind) {
    case "code":
      return (
        <CodeStep
          email={view.email}
          server={view.server}
          purpose={view.purpose}
          canResend={view.canResend}
          hasStorage={hasStorage}
          onStep={applyStep}
          onBack={() => backToForm(null)}
          onUpgradeRequired={onUpgradeRequired}
          onEnded={backToForm}
        />
      );
    case "words":
      return (
        <WordsScreen
          words={view.words}
          title={t("account.words.title")}
          warning={t("account.words.warning")}
          hint={t("account.words.hint")}
          onCancel={() => backToForm(null)}
          onContinue={() => setView({ kind: "confirmWords", words: view.words })}
        />
      );
    case "confirmWords":
      return (
        <ConfirmRecovery
          confirm={confirmWords}
          submitLabel={t("account.words.submit")}
          failureText={(error) => accountErrorText(t, toAccountError(error))}
          onBack={() => setView({ kind: "words", words: view.words })}
          onConfirmed={() => afterConfirm.current && applyStep(afterConfirm.current)}
        />
      );
    case "newPassword":
      return (
        <NewPasswordStep
          email={email}
          setting={purpose === "setPassword"}
          onStep={applyStep}
          onBack={() => backToForm(null)}
          onEnded={backToForm}
        />
      );
    case "oauth":
      return <OAuthWaiting provider={provider} onCancel={() => backToForm(null)} />;
    case "approval":
      return approval ? (
        <ApprovalWords
          provider={provider}
          words={approval.words}
          deadline={approval.deadline}
          problem={mismatch}
          onUseWords={() => setView({ kind: "useWords" })}
          onCancel={() => backToForm(null)}
        />
      ) : null;
    case "useWords":
      return <UseWordsStep onStep={applyStep} onBack={() => setView({ kind: "approval" })} onEnded={backToForm} />;
    case "form":
      return (
        <CredentialsForm
          mode={mode}
          onMode={setMode}
          account={account}
          onAccount={onAccount}
          lockedEmail={purpose === "signIn" ? undefined : (account.email ?? undefined)}
          heading={heading}
          banner={banners}
          onStep={applyStep}
          onOAuth={(chosen) => void startOAuth(chosen)}
          onBegin={beginAttempt}
          onUpgradeRequired={onUpgradeRequired}
          onCancel={onCancel}
        />
      );
  }
}
