import { useState } from "react";
import { CircleCheck, CircleX } from "lucide-react";
import { useTranslation } from "react-i18next";
import { FileIcon } from "@/components/NativeIcons";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { api, isFinished, type TransferProgress } from "@/lib/api";
import { displayName } from "@/lib/entryName";
import { formatDuration, formatSize } from "@/lib/format";

const SIZED = ["uploading", "downloading"];

/** Guesses the icon of a transfer from what it is called: a zip, a file with an extension, otherwise a folder. */
function iconOf(transfer: TransferProgress): "file" | "folder" {
  if (transfer.kind === "unzip") return "folder";
  return transfer.name.includes(".") ? "file" : "folder";
}

/** The key of the step's label: an upload that is moving puts the new archive where the old one was, which is not a rename. */
export function stepKey(transfer: TransferProgress): string {
  return transfer.kind === "upload" && transfer.step === "moving" ? "replacing" : transfer.step;
}

/** One transfer: icon, name, a 4px bar and a status line, with a small stop button while it runs. */
export default function TransferRow({ transfer }: { transfer: TransferProgress }) {
  const { t, i18n } = useTranslation();
  // Disables the button from the press on; only the transfer's own event says it is stopping, since one in its last step goes on regardless.
  const [pressed, setPressed] = useState(false);
  const finished = isFinished(transfer.step);
  const stopping = !finished && transfer.cancelling;

  let status: React.ReactNode;
  if (transfer.step === "done") {
    status = (
      <span className="flex items-center gap-1 text-success">
        <CircleCheck className="size-3" />
        {t(`transfer.done.${transfer.kind}`)}
      </span>
    );
  } else if (transfer.step === "failed") {
    status = (
      <span className="line-clamp-2 break-words text-destructive" data-selectable title={transfer.error ? displayName(transfer.error) : undefined}>
        {transfer.error ? t("transfer.failedWith", { error: displayName(transfer.error) }) : t("transfer.failed")}
      </span>
    );
  } else if (transfer.step === "cancelled") {
    status = t("transfer.step.cancelled");
  } else if (stopping) {
    status = t("transfer.cancelling");
  } else {
    const sized = SIZED.includes(transfer.step) && transfer.totalBytes > 0;
    const sizes = t("transfer.progress", {
      done: formatSize(transfer.bytes, i18n.language),
      total: formatSize(transfer.totalBytes, i18n.language),
    });
    // A conversion names its step ("Converting: downloading") and still shows the sizes while it moves data.
    const label = transfer.kind === "convert" ? t(`transfer.convertStep.${transfer.step}`) : t(`transfer.step.${stepKey(transfer)}`);
    status = [
      transfer.kind === "convert" ? label : sized ? sizes : label,
      transfer.kind === "convert" && sized && sizes,
      transfer.etaSeconds !== null && t("transfer.timeLeft", { time: formatDuration(transfer.etaSeconds) }),
    ]
      .filter(Boolean)
      .join(" — ");
  }

  return (
    <li className="flex items-center gap-3 px-3 py-2.5">
      <FileIcon kind={iconOf(transfer)} name={transfer.name} size={32} />
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <span className="truncate text-sm" title={transfer.name}>
          {transfer.name}
        </span>
        {!finished && (
          // One bar fills once across all the steps and is never remounted; it pulses while the pass has no reading of how far it has got, and grey while it is being cancelled.
          <Progress
            value={transfer.percent}
            aria-label={`${transfer.name}: ${stopping ? t("transfer.cancelling") : t(`transfer.step.${stepKey(transfer)}`)}`}
            className={stopping || !transfer.measured ? "motion-safe:animate-pulse" : undefined}
            indicatorClassName={stopping ? "bg-muted-foreground" : undefined}
          />
        )}
        <span className="text-xs text-muted-foreground tabular-nums">{status}</span>
      </div>
      {!finished && (
        <Button
          variant="ghost"
          size="icon-xs"
          aria-label={t("transfer.cancel")}
          disabled={pressed || stopping}
          className="shrink-0 rounded-full text-tertiary hover:bg-transparent hover:text-muted-foreground"
          onClick={() => {
            setPressed(true);
            void api.cancelTransfer(transfer.id).catch(() => setPressed(false));
          }}
        >
          <CircleX className="size-4" />
        </Button>
      )}
    </li>
  );
}
