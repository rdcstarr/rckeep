import { useTranslation } from "react-i18next";
import { stepKey } from "@/components/TransferRow";
import { Button } from "@/components/ui/button";
import { api } from "@/lib/api";
import { formatDuration, formatFinderDate } from "@/lib/format";
import type { Headline } from "@/lib/headline";

interface Props {
  headline: Headline;
  /** Reads the archive listing again, for the storage that could not be reached. */
  onRetry: () => void;
}

/** The first thing the menu bar panel says: a 13px title, up to two 11px lines under it and, in two states, one button. */
export default function PanelHeadline({ headline, onRetry }: Props) {
  const { t, i18n } = useTranslation();
  const when = (timestamp: string) => formatFinderDate(timestamp, t, i18n.language);
  let title: string;
  let lines: string[] = [];
  let action: { label: string; run: () => void } | null = null;

  switch (headline.kind) {
    case "cleaning":
    case "finishingRename":
      title = t("panel.closing.title");
      lines = [t(`panel.closing.${headline.kind}`)];
      break;
    case "approval": {
      const { request } = headline;
      title = t("account.approvalSheet.title");
      lines = [
        request.name === "" ? t("account.approvalSheet.nameHidden") : t("account.approvalSheet.name", { name: request.name }),
        when(request.createdAt),
      ];
      action = { label: t("panel.review"), run: () => void api.openMainWindow() };
      break;
    }
    case "failed":
      title = headline.count > 1 ? t("panel.failed.many", { count: headline.count }) : t(`panel.failed.${headline.failedKind}`);
      if (headline.originalUntouched) lines = [t("panel.failed.untouched")];
      break;
    case "unreachable":
      title = t("panel.unreachable.title");
      lines = [t("panel.unreachable.description")];
      action = { label: t("common.retry"), run: onRetry };
      break;
    case "running": {
      const { transfer, others, othersWaiting } = headline;
      const more = others > 0 ? [t(othersWaiting ? "panel.more.waiting" : "panel.more.inProgress", { count: others })] : [];
      if (transfer.cancelling) {
        title = t("transfer.cancelling");
        lines = more;
        break;
      }
      if (transfer.step === "verifying") {
        title = t("panel.verifying.title");
        lines = [t("panel.verifying.description")];
        break;
      }
      const label = transfer.kind === "convert" ? t(`transfer.convertStep.${transfer.step}`) : t(`transfer.step.${stepKey(transfer)}`);
      title = transfer.etaSeconds === null ? label : `${label} — ${t("transfer.timeLeft", { time: formatDuration(transfer.etaSeconds) })}`;
      lines = more;
      break;
    }
    case "finished": {
      const { transfer, more } = headline;
      title = t(`transfer.done.${transfer.kind}`);
      const finished = transfer.finishedAt === null ? "" : when(new Date(transfer.finishedAt * 1000).toISOString());
      lines = [more > 0 ? `${finished} ${t("panel.finishedMore", { count: more })}` : finished].filter(Boolean);
      break;
    }
    case "noArchives":
      title = t("panel.noArchives.title");
      lines = [t("panel.noArchives.description")];
      break;
    case "idle":
      title = t("panel.idle");
      break;
  }

  return (
    <div className="flex flex-col gap-0.5 px-4 pt-3.5 pb-3">
      <h2 className="text-[13px] leading-4 font-semibold break-words">{title}</h2>
      {lines.map((line, index) => (
        <p key={index} className="text-[11px] leading-4 break-words text-muted-foreground tabular-nums">
          {line}
        </p>
      ))}
      {action && (
        <Button variant="outline" className="mt-2.5 self-start" onClick={action.run}>
          {action.label}
        </Button>
      )}
    </div>
  );
}
