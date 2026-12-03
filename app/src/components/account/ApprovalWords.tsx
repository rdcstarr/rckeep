import { MonitorSmartphone } from "lucide-react";
import { useTranslation } from "react-i18next";
import { FormGroup } from "@/components/FormGroup";
import Screen from "@/components/Screen";
import { StatusLine } from "@/components/account/StatusLine";
import { Button } from "@/components/ui/button";
import { useCountdown } from "@/hooks/useCountdown";
import { OAUTH_PROVIDER_NAMES, type AccountError, type OAuthProvider } from "@/lib/accountApi";
import { accountErrorText } from "@/lib/accountErrors";
import { formatDuration } from "@/lib/format";

interface Props {
  provider: OAuthProvider;
  words: string[];
  /** When the request ends, as a `Date.now()` value. */
  deadline: number;
  /** The last thing another Mac or the service said about this request, shown under the words. */
  problem: AccountError | null;
  onUseWords: () => void;
  onCancel: () => void;
}

/** The provider proved who the owner is: six words to type on a Mac that is already signed in, the time left, and the way to use the 24 words instead. */
export default function ApprovalWords({ provider, words, deadline, problem, onUseWords, onCancel }: Props) {
  const { t } = useTranslation();
  const left = useCountdown(deadline);

  return (
    <Screen
      icon={<MonitorSmartphone />}
      title={t("account.approval.title")}
      description={t("account.approval.description", { provider: OAUTH_PROVIDER_NAMES[provider] })}
    >
      <FormGroup>
        <ol
          aria-label={t("account.approval.wordsLabel")}
          data-selectable
          className="grid grid-cols-3 gap-x-4 px-3 py-2"
        >
          {words.map((word, index) => (
            <li key={index} className="flex items-baseline gap-2 py-0.5 text-sm">
              <span className="w-3 shrink-0 text-right text-xs text-tertiary tabular-nums">{index + 1}</span>
              <span className="min-w-0 truncate font-medium">{word}</span>
            </li>
          ))}
        </ol>
      </FormGroup>
      <div className="flex flex-col gap-1">
        <StatusLine kind="note">{t("account.approval.steps")}</StatusLine>
        {problem && left > 0 && <StatusLine kind="error">{accountErrorText(t, problem)}</StatusLine>}
        {left > 0 ? (
          // A plain note, not a live status: a line that changes every second would be read out every second.
          <StatusLine kind="note">{t("account.approval.timeLeft", { time: formatDuration(left) })}</StatusLine>
        ) : (
          <StatusLine kind="error">{t("account.errors.approval_ended")}</StatusLine>
        )}
      </div>
      <div className="flex items-center justify-between gap-3">
        <Button variant="outline" onClick={onCancel}>
          {left > 0 ? t("common.cancel") : t("account.approval.backToSignIn")}
        </Button>
        <Button autoFocus onClick={onUseWords}>
          {t("account.approval.useWords")}
        </Button>
      </div>
    </Screen>
  );
}
