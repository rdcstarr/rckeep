import type { TFunction } from "i18next";
import { FormGroup } from "@/components/FormGroup";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { firstUnknownWord, parseWords } from "@/lib/words";

/** Says what is wrong with typed words before anything is sent: a word that is not a recovery word, or the wrong number of them. */
export function wordsProblem(t: TFunction, text: string, expected: number): string | null {
  const words = parseWords(text);
  const unknown = firstUnknownWord(words);
  if (unknown !== null) return t("account.words.unknown", { number: unknown });
  if (words.length !== expected) return t("account.words.count", { typed: words.length, expected });
  return null;
}

interface Props {
  id: string;
  label: string;
  value: string;
  onChange: (value: string) => void;
  rows: number;
  placeholder?: string;
  problem?: string | null;
  autoFocus?: boolean;
}

/** One field for words typed or pasted with spaces, commas or line breaks in any case, in a grouped box with its problem named under it. */
export default function WordsInput({ id, label, value, onChange, rows, placeholder, problem, autoFocus }: Props) {
  return (
    <div className="flex flex-col gap-1.5">
      <Label htmlFor={id} className="px-1 text-xs font-normal text-muted-foreground">
        {label}
      </Label>
      <FormGroup>
        <Textarea
          id={id}
          value={value}
          onChange={(event) => onChange(event.target.value)}
          rows={rows}
          placeholder={placeholder}
          aria-invalid={problem ? true : undefined}
          aria-describedby={problem ? `${id}-problem` : undefined}
          autoFocus={autoFocus}
          autoComplete="off"
          autoCapitalize="off"
          spellCheck={false}
          className="resize-none rounded-none border-0 bg-transparent px-3 shadow-none focus-visible:ring-0 aria-invalid:ring-0 dark:bg-transparent"
          style={{ minHeight: `${rows * 1.25 + 0.75}rem` }}
        />
      </FormGroup>
      <p id={`${id}-problem`} role={problem ? "alert" : undefined} className="min-h-4 px-1 text-xs text-destructive">
        {problem}
      </p>
    </div>
  );
}
