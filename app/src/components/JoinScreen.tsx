import { useEffect, useRef, useState } from "react";
import { Link } from "lucide-react";
import { useTranslation } from "react-i18next";
import LeaveButton, { type LeaveProps } from "@/components/LeaveButton";
import Screen from "@/components/Screen";
import { StatusLine } from "@/components/account/StatusLine";
import WordsInput from "@/components/account/WordsInput";
import { Button } from "@/components/ui/button";
import { api, type JoinResult, type Stage } from "@/lib/api";
import { failureText } from "@/lib/errors";
import { toAccountError } from "@/lib/accountErrors";

interface Props extends LeaveProps {
  onDone: () => void;
  /** True when words are already saved on this Mac but no longer open the bucket's archive. */
  wrongWords?: boolean;
  /** Opens the sign-in screen, offered when the account's session has ended. */
  onSignInAgain: () => void;
  /** Called with where the app stands when the account served another storage item meanwhile and was taken in. */
  onStage: (stage: Stage) => void;
  /** Told whether the account may take the window elsewhere: false while a request of this screen is in flight. */
  onFollowable?: (followable: boolean) => void;
}

/** Asks for the pasted recovery text that opens the archive the bucket already holds, with the way out beside it. */
export default function JoinScreen({
  onDone,
  wrongWords = false,
  account,
  onSignInAgain,
  onLoggedOut,
  onLeaving,
  onStage,
  onFollowable,
}: Props) {
  const { t } = useTranslation();
  const [text, setText] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [sessionEnded, setSessionEnded] = useState(false);
  // Leaving is always at hand, so an answer may come to a screen that is gone: it must not move the app on.
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  useEffect(() => {
    onFollowable?.(!submitting);
    return () => onFollowable?.(false);
  }, [submitting, onFollowable]);
  const [former, setFormer] = useState(false);
  // What is wrong with the words this Mac had before is not about the text that was typed.
  const [formerProblem, setFormerProblem] = useState<string | null>(null);
  // The words this Mac had before are offered only where the ones it has do not open the archive.
  useEffect(() => {
    if (!wrongWords) return;
    let stale = false;
    api
      .savedConnection()
      .then((saved) => !stale && setFormer(Boolean(saved?.formerWords)))
      .catch(() => {});
    return () => {
      stale = true;
    };
  }, [wrongWords]);
  const ended = sessionEnded || account.signInAgain;

  /** Opens the archive with the pasted text, or with the words this Mac had before, and hands what refused it to `say`; `scope` picks the wording of a refusal that is specific to what was pressed. */
  async function open(join: () => Promise<JoinResult>, mismatch: string, say: (problem: string) => void, scope?: string) {
    setSubmitting(true);
    setProblem(null);
    setFormerProblem(null);
    setSessionEnded(false);
    try {
      const result = await join();
      if (!mounted.current) return;
      if (result.ok) onDone();
      else say(t(result.reason === "mismatch" ? mismatch : `join.${result.reason}`));
    } catch (error) {
      if (!mounted.current) return;
      say(failureText(t, error, scope));
      const code = typeof error === "object" ? toAccountError(error).code : null;
      setSessionEnded(code === "session_ended");
      // The account's own item was served and taken in: where the app stands has changed, so it is read again.
      if (code === "conflict")
        void api
          .stage()
          .then((next) => mounted.current && onStage(next))
          .catch(() => {});
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <Screen icon={<Link />} title={t("join.title")} description={t("join.description")}>
      {wrongWords && (
        <p role="status" className="px-1 text-sm text-muted-foreground">
          {t("join.wrongWords")}
        </p>
      )}
      <form
        id="join-form"
        onSubmit={(event) => {
          event.preventDefault();
          void open(() => api.joinArchive(text), "join.mismatch", setProblem);
        }}
        className="flex flex-col gap-5"
      >
        <WordsInput
          id="join-text"
          label={t("join.label")}
          value={text}
          onChange={(next) => {
            setText(next);
            setProblem(null);
            setFormerProblem(null);
          }}
          rows={5}
          placeholder={t("join.placeholder")}
          problem={problem}
        />
      </form>
      {former && (
        <div className="flex flex-col items-start gap-1">
          <Button
            type="button"
            variant="link"
            size="xs"
            className="px-1"
            disabled={submitting}
            onClick={() => void open(api.joinFormerWords, "join.mismatchFormer", setFormerProblem, "former")}
          >
            {t("join.former")}
          </Button>
          {formerProblem && <StatusLine kind="error">{formerProblem}</StatusLine>}
        </div>
      )}
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
        <LeaveButton account={account} onLoggedOut={onLoggedOut} onLeaving={onLeaving} />
        <div className="ml-auto flex flex-wrap justify-end gap-2">
          {/* With the session ended Sign in again is the only default. */}
          <Button
            type="submit"
            form="join-form"
            variant={ended ? "outline" : "default"}
            disabled={text.trim() === "" || submitting}
          >
            {t("join.submit")}
          </Button>
          {ended && <Button onClick={onSignInAgain}>{t("account.settings.signInAgain")}</Button>}
        </div>
      </div>
    </Screen>
  );
}
