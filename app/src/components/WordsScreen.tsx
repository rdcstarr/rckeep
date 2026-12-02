import { useEffect, useRef, useState } from "react";
import { KeyRound, TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import { FormGroup } from "@/components/FormGroup";
import Screen from "@/components/Screen";
import { StatusLine } from "@/components/account/StatusLine";
import { Button } from "@/components/ui/button";
import { copySecret } from "@/lib/copySecret";
import { cn } from "@/lib/utils";

interface Props {
  words: string[];
  title: string;
  warning: string;
  hint: string;
  onContinue: () => void;
  /** Leaves without going on, where leaving is possible: creating an account can be given up before it exists. */
  onCancel?: () => void;
}

/** Shows the 24 recovery words in a grouped box, blurred until "Show words" is pressed, with Copy and a Continue that waits for the words to be shown. */
export default function WordsScreen({ words, title, warning, hint, onContinue, onCancel }: Props) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  const [copyFailed, setCopyFailed] = useState(false);
  const [revealed, setRevealed] = useState(false);
  const continueButton = useRef<HTMLButtonElement>(null);

  // The button that was pressed to show the words goes away with the blur: the focus moves on to Continue instead of being lost.
  useEffect(() => {
    if (revealed) continueButton.current?.focus();
  }, [revealed]);

  /** Copies the words, space-separated, as a secret the clipboard gives up after a minute. */
  async function copy() {
    try {
      await copySecret(words.join(" "));
    } catch {
      setCopyFailed(true);
      return;
    }
    setCopyFailed(false);
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  }

  return (
    <Screen icon={<KeyRound />} title={title}>
      <div className="flex flex-col gap-1">
        <p className="flex items-start gap-2 text-sm">
          <TriangleAlert className="mt-0.5 size-4 shrink-0 text-warning" />
          {warning}
        </p>
        <p className="pl-6 text-xs text-muted-foreground">{hint}</p>
      </div>
      <div className="relative">
        <FormGroup>
          <ol
            aria-label={t("create.wordsLabel")}
            aria-hidden={!revealed}
            data-selectable
            className={cn(
              "grid grid-flow-col grid-rows-8 gap-x-4 px-3 py-2 transition-[filter] duration-150",
              !revealed && "pointer-events-none blur-sm select-none",
            )}
          >
            {words.map((word, index) => (
              <li key={index} className="flex items-baseline gap-2 py-0.5 text-sm">
                <span className="w-4 shrink-0 text-right text-xs text-tertiary tabular-nums">{index + 1}</span>
                <span className="min-w-0 truncate font-medium tabular-nums">{word}</span>
              </li>
            ))}
          </ol>
        </FormGroup>
        {!revealed && (
          <div className="absolute inset-0 flex items-center justify-center">
            <Button variant="outline" autoFocus onClick={() => setRevealed(true)}>
              {t("create.show")}
            </Button>
          </div>
        )}
      </div>
      {copyFailed && <StatusLine kind="error">{t("create.copyFailed")}</StatusLine>}
      <div className="flex items-center justify-between gap-3">
        <div className="flex items-center gap-2">
          {onCancel && (
            <Button variant="outline" onClick={onCancel}>
              {t("common.cancel")}
            </Button>
          )}
          <Button variant="outline" onClick={() => void copy()}>
            {copied ? t("create.copied") : t("create.copy")}
          </Button>
        </div>
        <Button ref={continueButton} disabled={!revealed} onClick={onContinue}>
          {t("common.continue")}
        </Button>
      </div>
    </Screen>
  );
}
