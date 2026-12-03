import { useState, type ReactNode } from "react";
import { UserRound } from "lucide-react";
import { useTranslation } from "react-i18next";
import { FormGroup, FormRow, ROW_INPUT } from "@/components/FormGroup";
import Screen from "@/components/Screen";
import LegalLine from "@/components/account/LegalLine";
import OwnServer, { ServerLine } from "@/components/account/OwnServer";
import PasswordFields from "@/components/account/PasswordFields";
import { OAUTH_MARKS } from "@/components/account/oauthMarks";
import { StatusLine } from "@/components/account/StatusLine";
import WordsInput, { wordsProblem } from "@/components/account/WordsInput";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  OAUTH_PROVIDER_NAMES,
  OAUTH_PROVIDERS,
  accountApi,
  type AccountState,
  type AccountStep,
  type OAuthProvider,
} from "@/lib/accountApi";
import { accountErrorText, isFloorRefusal, toAccountError } from "@/lib/accountErrors";
import { cn } from "@/lib/utils";

/** The three things this screen does: sign in, create an account, or reset a password with the recovery words. */
export type CredentialsMode = "signIn" | "create" | "recover";

interface Props {
  mode: CredentialsMode;
  onMode: (mode: CredentialsMode) => void;
  account: AccountState;
  onAccount: (account: AccountState) => void;
  /** An address this screen cannot change: signing in again, or setting the account's password. */
  lockedEmail?: string;
  /** Replaces the mode's own title and description, for a screen that is the same form under another name. */
  heading?: { title: string; description: string };
  /** Something said above the form: why this screen is back, or what just happened. */
  banner?: ReactNode;
  /** Called with the step a command led to and the address it was for. */
  onStep: (step: AccountStep, email: string) => void;
  onOAuth: (provider: OAuthProvider) => void;
  /** Called when the service refuses this version of the app, so the update that fixes it can be looked for. */
  onUpgradeRequired: () => void;
  /** Called as a request is about to be sent; it answers, later, whether the screen still wants what comes back. */
  onBegin: () => () => boolean;
  /** Leaves the screen, on a Mac that has a library to go back to. */
  onCancel?: () => void;
}

/** The first screen of an account: email and password to sign in or create one, email and 24 words to recover one, with the browser sign-ins and an own server. */
export default function CredentialsForm({
  mode,
  onMode,
  account,
  onAccount,
  lockedEmail,
  heading,
  banner,
  onStep,
  onOAuth,
  onUpgradeRequired,
  onBegin,
  onCancel,
}: Props) {
  const { t } = useTranslation();
  const [typedEmail, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [words, setWords] = useState("");
  const [sending, setSending] = useState(false);
  const [choosingServer, setChoosingServer] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [floor, setFloor] = useState<string | null>(null);
  const [wordsIssue, setWordsIssue] = useState<string | null>(null);
  const [lostWords, setLostWords] = useState(false);
  const email = lockedEmail ?? typedEmail.trim();
  const choosing = mode === "create";
  // Nothing is sent while a server is being asked: the one it would go to may be changing.
  const busy = sending || choosingServer;
  const providers = OAUTH_PROVIDERS.filter((provider) => account[`${provider}Available`]);
  const ready =
    email !== "" && (mode === "recover" ? words.trim() !== "" : password !== "" && (!choosing || repeat === password));

  /** Forgets whatever the last send said, once the owner edits what was sent. */
  function clearProblems() {
    setProblem(null);
    setFloor(null);
    setWordsIssue(null);
  }

  /** Moves to another mode with the secrets of this one forgotten, and the address kept. */
  function switchMode(next: CredentialsMode) {
    setPassword("");
    setRepeat("");
    setWords("");
    setProblem(null);
    setFloor(null);
    setWordsIssue(null);
    setLostWords(false);
    onMode(next);
  }

  /** Sends what the mode asks for; the secrets are forgotten once a step follows. */
  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (busy) return;
    setProblem(null);
    setFloor(null);
    setWordsIssue(null);
    if (mode === "recover") {
      const issue = wordsProblem(t, words, 24);
      if (issue) {
        setWordsIssue(issue);
        return;
      }
    }
    const current = onBegin();
    setSending(true);
    try {
      if (mode === "create") {
        const refusal = await accountApi.checkPassword(password, email);
        if (!current()) return;
        if (refusal) {
          setFloor(accountErrorText(t, { code: refusal }));
          return;
        }
      }
      const step =
        mode === "signIn"
          ? await accountApi.signIn(email, password)
          : mode === "create"
            ? await accountApi.register(email, password)
            : await accountApi.recover(email, words);
      if (current()) onStep(step, email);
    } catch (failure) {
      if (!current()) return;
      const error = toAccountError(failure);
      if (error.code === "upgrade_required") onUpgradeRequired();
      if (mode === "create" && isFloorRefusal(error.code))
        setFloor(accountErrorText(t, error));
      else setProblem(accountErrorText(t, error));
    } finally {
      setSending(false);
    }
  }

  const emailRow = (
    <FormRow label={t("account.email")}>
      <Input
        type="email"
        value={email}
        onChange={(event) => {
          setEmail(event.target.value);
          clearProblems();
        }}
        readOnly={lockedEmail !== undefined}
        autoFocus={lockedEmail === undefined}
        autoComplete="email"
        autoCapitalize="off"
        spellCheck={false}
        className={cn(ROW_INPUT, lockedEmail !== undefined && "truncate text-muted-foreground")}
      />
    </FormRow>
  );

  return (
    <Screen
      icon={<UserRound />}
      title={heading?.title ?? t(`account.${mode}.title`)}
      description={heading?.description ?? t(`account.${mode}.description`)}
    >
      {banner}
      <form onSubmit={submit} noValidate className="flex flex-col gap-5">
        <div className="flex flex-col gap-2">
          {mode === "recover" ? (
            <>
              <FormGroup>{emailRow}</FormGroup>
              <WordsInput
                id="recover-words"
                label={t("account.words.label24")}
                value={words}
                onChange={(next) => {
                  setWords(next);
                  clearProblems();
                }}
                rows={4}
                placeholder={t("join.placeholder")}
                problem={wordsIssue}
                autoFocus={lockedEmail !== undefined}
              />
              <div className="flex flex-col gap-1 px-1">
                <Button
                  type="button"
                  variant="link"
                  size="xs"
                  className="self-start px-0 text-muted-foreground"
                  aria-expanded={lostWords}
                  onClick={() => setLostWords(!lostWords)}
                >
                  {t("account.recover.lostToggle")}
                </Button>
                {lostWords && <p className="text-xs text-muted-foreground">{t("account.recover.lost")}</p>}
              </div>
            </>
          ) : (
            <PasswordFields
              key={mode}
              email={email}
              password={password}
              repeat={repeat}
              onChange={(next, again) => {
                setPassword(next);
                setRepeat(again);
                clearProblems();
              }}
              choosing={choosing}
              busy={busy}
              autoFocus={lockedEmail !== undefined}
              problem={mode === "signIn" ? problem : floor}
            >
              {emailRow}
            </PasswordFields>
          )}
          {mode === "signIn" && (
            <Button
              type="button"
              variant="link"
              size="xs"
              className="self-end px-1"
              disabled={busy}
              onClick={() => switchMode("recover")}
            >
              {t("account.signIn.forgot")}
            </Button>
          )}
          {sending && <StatusLine kind="busy">{t("account.sending")}</StatusLine>}
          {problem && mode !== "signIn" && <StatusLine kind="error">{problem}</StatusLine>}
        </div>
        <div className="flex items-center justify-between gap-3">
          {mode === "signIn" ? (
            lockedEmail === undefined ? (
              <Button type="button" variant="outline" disabled={busy} onClick={() => switchMode("create")}>
                {t("account.signIn.create")}
              </Button>
            ) : (
              onCancel && (
                <Button type="button" variant="outline" disabled={busy} onClick={onCancel}>
                  {t("common.cancel")}
                </Button>
              )
            )
          ) : (
            <Button
              type="button"
              variant="outline"
              disabled={busy}
              onClick={() => (lockedEmail !== undefined && onCancel ? onCancel() : switchMode("signIn"))}
            >
              {lockedEmail !== undefined ? t("common.cancel") : t("account.backToSignIn")}
            </Button>
          )}
          <Button type="submit" disabled={!ready || busy}>
            {t(`account.${mode}.submit`)}
          </Button>
        </div>
      </form>
      {mode === "signIn" && providers.length > 0 && (
        // One group, closer to each other than to the form above.
        <div className="flex flex-col gap-2">
          {providers.map((provider) => {
            const Mark = OAUTH_MARKS[provider];
            return (
              <Button
                key={provider}
                type="button"
                variant="outline"
                size="lg"
                className="w-full gap-2"
                disabled={busy}
                onClick={() => onOAuth(provider)}
              >
                <Mark />
                {t("account.oauth.continue", { provider: OAUTH_PROVIDER_NAMES[provider] })}
              </Button>
            );
          })}
        </div>
      )}
      {mode !== "recover" && lockedEmail === undefined && <LegalLine account={account} centered />}
      {lockedEmail === undefined ? (
        <OwnServer account={account} onAccount={onAccount} onBusy={setChoosingServer} disabled={busy} />
      ) : (
        <ServerLine account={account} />
      )}
    </Screen>
  );
}
