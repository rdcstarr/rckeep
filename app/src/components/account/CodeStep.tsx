import { useState } from "react";
import { Mail } from "lucide-react";
import { useTranslation } from "react-i18next";
import { FormGroup } from "@/components/FormGroup";
import Screen from "@/components/Screen";
import { StatusLine } from "@/components/account/StatusLine";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useCountdown } from "@/hooks/useCountdown";
import { accountApi, type AccountError, type AccountStep } from "@/lib/accountApi";
import { accountErrorText, toAccountError } from "@/lib/accountErrors";
import { formatDuration } from "@/lib/format";
import { serverName } from "@/lib/serverName";

/** How long the owner waits before another code can be asked for. */
export const RESEND_AFTER_MS = 60_000;

/** The length of a mailed code. */
const CODE_LENGTH = 8;

interface Props {
  email: string;
  /** The server the code goes to, which the mail names too: a code of another one is not for this screen. */
  server: string;
  purpose: "register" | "login" | "recover";
  /** False when asking for another code would not help: the service says so with the step. */
  canResend: boolean;
  /** True on a Mac that already has a storage, which keeps working whatever happens to the mail. */
  hasStorage: boolean;
  onStep: (step: AccountStep) => void;
  onBack: () => void;
  /** Called when the service refuses this version of the app, so the update that fixes it can be looked for. */
  onUpgradeRequired: () => void;
  /** Called with a refusal that ends this step, such as a code whose step is over. */
  onEnded: (error: AccountError) => void;
}

/** Asks for the eight-digit code that was mailed, naming the server it goes to: one field that takes a paste, Send again after a minute, and on a Mac that has a storage a reminder that it keeps working. */
export default function CodeStep({
  email,
  server,
  purpose,
  canResend: canResendFirst,
  hasStorage,
  onStep,
  onBack,
  onUpgradeRequired,
  onEnded,
}: Props) {
  const { t } = useTranslation();
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState<"submit" | "resend" | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [resent, setResent] = useState(false);
  const [canResend, setCanResend] = useState(canResendFirst);
  const [deadline, setDeadline] = useState(() => Date.now() + RESEND_AFTER_MS);
  const wait = useCountdown(deadline);

  /** Sends the code; a code whose step is over leaves the step, any other refusal is shown here. */
  async function submit(event: React.FormEvent) {
    event.preventDefault();
    setBusy("submit");
    setProblem(null);
    setResent(false);
    try {
      onStep(await accountApi.submitCode(code));
    } catch (failure) {
      const error = toAccountError(failure);
      if (error.code === "upgrade_required") onUpgradeRequired();
      if (error.code === "code_expired") onEnded(error);
      else setProblem(accountErrorText(t, error));
    } finally {
      setBusy(null);
    }
  }

  /** Asks for another code and starts the minute again. */
  async function resend() {
    setBusy("resend");
    setProblem(null);
    try {
      const step = await accountApi.resendCode();
      if (step.step === "code") setCanResend(step.canResend);
      setCode("");
      setResent(true);
      setDeadline(Date.now() + RESEND_AFTER_MS);
    } catch (failure) {
      const error = toAccountError(failure);
      if (error.code === "upgrade_required") onUpgradeRequired();
      if (error.code === "code_expired") onEnded(error);
      else setProblem(accountErrorText(t, error));
    } finally {
      setBusy(null);
    }
  }

  return (
    <Screen
      icon={<Mail />}
      title={t("account.code.title")}
      description={t(purpose === "register" ? "account.code.descriptionRegister" : "account.code.description", {
        email,
      })}
    >
      <form onSubmit={submit} className="flex flex-col gap-3">
        <FormGroup>
          <Input
            value={code}
            // A pasted "1234 5678" or "1234-5678" still fills the field.
            onChange={(event) => {
              setCode(event.target.value.replace(/\D/g, "").slice(0, CODE_LENGTH));
              setProblem(null);
            }}
            aria-label={t("account.code.label")}
            aria-invalid={problem ? true : undefined}
            aria-describedby="code-server code-status"
            inputMode="numeric"
            autoComplete="one-time-code"
            spellCheck={false}
            autoFocus
            placeholder="00000000"
            className="h-10 rounded-none border-0 bg-transparent text-center text-[17px] tracking-[0.3em] tabular-nums shadow-none focus-visible:ring-0 aria-invalid:ring-0 dark:bg-transparent"
          />
        </FormGroup>
        <div id="code-status" className="flex min-h-4 flex-col gap-1">
          {busy === "submit" && <StatusLine kind="busy">{t("account.code.checking")}</StatusLine>}
          {busy === "resend" && <StatusLine kind="busy">{t("account.code.sending")}</StatusLine>}
          {problem && <StatusLine kind="error">{problem}</StatusLine>}
          {resent && !problem && <StatusLine kind="ok">{t("account.code.resent")}</StatusLine>}
        </div>
        <div className="flex items-center justify-between gap-3">
          <Button type="button" variant="outline" onClick={onBack} disabled={busy !== null}>
            {t("common.back")}
          </Button>
          <Button type="submit" disabled={code.length !== CODE_LENGTH || busy !== null}>
            {t("common.continue")}
          </Button>
        </div>
      </form>
      <div className="flex flex-col items-start gap-1 px-1 text-xs text-muted-foreground">
        <p id="code-server" className="max-w-full break-words">{t("account.code.server", { server: serverName(server) })}</p>
        {canResend ? (
          <div className="flex flex-wrap items-center gap-x-2">
            <span>{t("account.code.noMail")}</span>
            <Button
              type="button"
              variant="link"
              size="xs"
              className="px-0"
              disabled={wait > 0 || busy !== null}
              onClick={() => void resend()}
            >
              {wait > 0 ? t("account.code.sendAgainIn", { time: formatDuration(wait) }) : t("account.code.sendAgain")}
            </Button>
          </div>
        ) : (
          <p>{t("account.code.noResend")}</p>
        )}
        {purpose === "register" && <p>{t("account.code.hasAccount")}</p>}
        {hasStorage && <p>{t("account.code.storageKeepsWorking")}</p>}
      </div>
    </Screen>
  );
}
