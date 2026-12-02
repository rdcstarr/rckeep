import { useState } from "react";
import { ShieldCheck } from "lucide-react";
import { useTranslation } from "react-i18next";
import { FormGroup, FormRow, ROW_INPUT } from "@/components/FormGroup";
import Screen from "@/components/Screen";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { ConfirmResult, WordAnswer } from "@/lib/api";
import { cn } from "@/lib/utils";

/** Picks three distinct positions among the 24 words, in ascending order. */
function pickPositions(): number[] {
  const positions = new Set<number>();
  while (positions.size < 3) positions.add(Math.floor(Math.random() * 24));
  return [...positions].sort((a, b) => a - b);
}

interface Props {
  /** Checks the three answers. */
  confirm: (answers: WordAnswer[]) => Promise<ConfirmResult>;
  onBack: () => void;
  onConfirmed: () => void;
  /** The label of the button that finishes. */
  submitLabel: string;
  /** The sentence for a command that failed. */
  failureText: (error: unknown) => string;
}

/** Asks for three random recovery words in a grouped box and marks the ones typed wrong; the command that checks them is a parameter. */
export default function ConfirmRecovery({ confirm, onBack, onConfirmed, submitLabel, failureText }: Props) {
  const { t } = useTranslation();
  const [positions] = useState(pickPositions);
  const [answers, setAnswers] = useState<Record<number, string>>({});
  const [wrong, setWrong] = useState<number[]>([]);
  const [submitting, setSubmitting] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);

  const complete = positions.every((position) => (answers[position] ?? "").trim() !== "");

  /** Sends the three answers and either finishes or marks the wrong ones. */
  async function submit(event: React.FormEvent) {
    event.preventDefault();
    setSubmitting(true);
    setFailure(null);
    try {
      const result = await confirm(positions.map((index) => ({ index, word: answers[index].trim().toLowerCase() })));
      if (result.ok) {
        onConfirmed();
      } else {
        setWrong(result.wrong);
        document.getElementById(`recovery-word-${result.wrong[0]}`)?.focus();
      }
    } catch (error) {
      setFailure(failureText(error));
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <Screen icon={<ShieldCheck />} title={t("create.confirm.title")} description={t("create.confirm.description")}>
      <form onSubmit={submit} className="flex flex-col gap-5">
        <div className="flex flex-col gap-2">
          <FormGroup>
            {positions.map((position, order) => {
              const isWrong = wrong.includes(position);
              return (
                <FormRow key={position} label={t("create.confirm.word", { number: position + 1 })} invalid={isWrong}>
                  <Input
                    id={`recovery-word-${position}`}
                    value={answers[position] ?? ""}
                    onChange={(event) => {
                      setAnswers({ ...answers, [position]: event.target.value });
                      setWrong(wrong.filter((index) => index !== position));
                    }}
                    autoFocus={order === 0}
                    aria-invalid={isWrong || undefined}
                    aria-describedby={isWrong ? `recovery-word-${position}-error` : undefined}
                    autoComplete="off"
                    autoCapitalize="off"
                    spellCheck={false}
                    className={cn(ROW_INPUT, isWrong && "text-destructive")}
                  />
                </FormRow>
              );
            })}
          </FormGroup>
          {wrong.map((position) => (
            <p key={position} id={`recovery-word-${position}-error`} className="px-1 text-xs text-destructive">
              {t("create.confirm.wrong", { number: position + 1 })}
            </p>
          ))}
          {failure && (
            <p role="alert" className="px-1 text-xs text-destructive">
              {failure}
            </p>
          )}
        </div>
        <div className="flex items-center justify-between gap-3">
          <Button type="button" variant="outline" onClick={onBack} disabled={submitting}>
            {t("create.confirm.back")}
          </Button>
          <Button type="submit" disabled={!complete || submitting}>
            {submitLabel}
          </Button>
        </div>
      </form>
    </Screen>
  );
}
