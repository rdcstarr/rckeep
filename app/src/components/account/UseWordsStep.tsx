import { useState } from "react";
import { KeyRound } from "lucide-react";
import { useTranslation } from "react-i18next";
import Screen from "@/components/Screen";
import { StatusLine } from "@/components/account/StatusLine";
import WordsInput, { wordsProblem } from "@/components/account/WordsInput";
import { Button } from "@/components/ui/button";
import { accountApi, type AccountError, type AccountStep } from "@/lib/accountApi";
import { accountErrorText, toAccountError } from "@/lib/accountErrors";

interface Props {
  onStep: (step: AccountStep) => void;
  onBack: () => void;
  /** Called with a refusal that ends this step, such as an approval that ended. */
  onEnded: (error: AccountError) => void;
}

/** After a browser sign-in: the account's 24 words typed in place of an approval on another Mac. */
export default function UseWordsStep({ onStep, onBack, onEnded }: Props) {
  const { t } = useTranslation();
  const [words, setWords] = useState("");
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  /** Checks the words here first, then sends them; the typed words are forgotten as soon as the step ends. */
  async function submit(event: React.FormEvent) {
    event.preventDefault();
    const local = wordsProblem(t, words, 24);
    if (local) {
      setProblem(local);
      return;
    }
    setBusy(true);
    setProblem(null);
    try {
      onStep(await accountApi.oauthUseWords(words));
    } catch (failure) {
      const error = toAccountError(failure);
      // The flow is over in the Mac for these: Sign in shows why.
      if (["approval_ended", "session_ended", "no_answer", "code_expired"].includes(error.code)) onEnded(error);
      else setProblem(accountErrorText(t, error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Screen icon={<KeyRound />} title={t("account.useWords.title")} description={t("account.useWords.description")}>
      <form onSubmit={submit} className="flex flex-col gap-5">
        <div className="flex flex-col gap-1">
          <WordsInput
            id="use-words"
            label={t("account.words.label24")}
            value={words}
            onChange={(next) => {
              setWords(next);
              setProblem(null);
            }}
            rows={5}
            placeholder={t("join.placeholder")}
            problem={problem}
            autoFocus
          />
          {busy && <StatusLine kind="busy">{t("account.code.checking")}</StatusLine>}
        </div>
        <div className="flex items-center justify-between gap-3">
          <Button type="button" variant="outline" onClick={onBack} disabled={busy}>
            {t("common.back")}
          </Button>
          <Button type="submit" disabled={words.trim() === "" || busy}>
            {t("account.useWords.submit")}
          </Button>
        </div>
      </form>
    </Screen>
  );
}
