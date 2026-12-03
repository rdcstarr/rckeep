import { useState } from "react";
import { ArrowDownUp, CircleCheck, CircleX } from "lucide-react";
import { useTranslation } from "react-i18next";
import { FileIcon, SymbolIcon } from "@/components/NativeIcons";
import { Button } from "@/components/ui/button";
import ToolbarGroup from "@/components/ToolbarGroup";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Progress } from "@/components/ui/progress";
import { api, isFinished, type TransferProgress } from "@/lib/api";
import { displayName } from "@/lib/entryName";
import { formatDuration, formatSize, percentOf } from "@/lib/format";

const SIZED = ["uploading", "downloading"];

interface Props {
  transfers: TransferProgress[];
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onClear: () => void;
}

/** Guesses the icon of a transfer from what it is called: a zip, a file with an extension, otherwise a folder. */
function iconOf(transfer: TransferProgress): "file" | "folder" {
  if (transfer.kind === "unzip") return "folder";
  return transfer.name.includes(".") ? "file" : "folder";
}

/** The bytes a bar shows as done: the check reads everything again without counting, so it keeps the bar full instead of emptying it. */
function shownBytes(transfer: TransferProgress): number {
  return transfer.step === "verifying" ? transfer.totalBytes : transfer.bytes;
}

/** The key of the step's label: an upload that is moving puts the new archive where the old one was, which is not a rename. */
function stepKey(transfer: TransferProgress): string {
  return transfer.kind === "upload" && transfer.step === "moving" ? "replacing" : transfer.step;
}

/** The toolbar's Transfers button, with a progress ring, and the Safari-style popover it opens under itself. */
export default function TransfersPopover({ transfers, open, onOpenChange, onClear }: Props) {
  const { t } = useTranslation();
  const running = transfers.filter((transfer) => !isFinished(transfer.step));
  const overall = percentOf(
    running.reduce((sum, transfer) => sum + shownBytes(transfer), 0),
    running.reduce((sum, transfer) => sum + transfer.totalBytes, 0),
  );

  if (transfers.length === 0) return null;

  return (
    <ToolbarGroup>
      <Popover open={open} onOpenChange={onOpenChange}>
        <PopoverTrigger asChild>
          <Button variant="toolbar" size="icon" aria-label={t("transfer.label")} className="relative">
            <SymbolIcon name="arrow.up.arrow.down" fallback={<ArrowDownUp />} />
            {overall !== null && <ProgressRing percent={overall} />}
          </Button>
        </PopoverTrigger>
        <PopoverContent
          align="end"
          sideOffset={6}
          aria-label={t("transfer.label")}
          className="w-80"
          onOpenAutoFocus={(event) => event.preventDefault()}
        >
          <ul className="max-h-[60vh] divide-y overflow-y-auto">
            {transfers.map((transfer) => (
              <TransferRow key={transfer.id} transfer={transfer} />
            ))}
          </ul>
          {transfers.some((transfer) => isFinished(transfer.step)) && (
            <div className="flex justify-end border-t px-3 py-2">
              <Button variant="link" size="xs" className="h-auto px-0 text-xs" onClick={onClear}>
                {t("transfer.clear")}
              </Button>
            </div>
          )}
        </PopoverContent>
      </Popover>
    </ToolbarGroup>
  );
}

/** A thin circle concentric with the round toolbar button that fills with the overall progress. */
function ProgressRing({ percent }: { percent: number }) {
  const circumference = 2 * Math.PI * 17;

  return (
    <svg aria-hidden viewBox="0 0 36 36" className="pointer-events-none absolute inset-0 size-full -rotate-90">
      <circle cx="18" cy="18" r="17" fill="none" stroke="var(--border)" strokeWidth="2" />
      <circle
        cx="18"
        cy="18"
        r="17"
        fill="none"
        stroke="var(--primary)"
        strokeWidth="2"
        strokeLinecap="round"
        strokeDasharray={circumference}
        strokeDashoffset={circumference * (1 - percent / 100)}
      />
    </svg>
  );
}

/** One transfer: icon, name, a 4px bar and a status line, with a small stop button while it runs. */
function TransferRow({ transfer }: { transfer: TransferProgress }) {
  const { t, i18n } = useTranslation();
  const [cancelling, setCancelling] = useState(false);
  const finished = isFinished(transfer.step);
  // An empty archive has no bytes to count, and its check still keeps the bar full.
  const percent = transfer.step === "verifying" ? 100 : percentOf(transfer.bytes, transfer.totalBytes);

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
          // A new step starts its own bar rather than sliding the last one back to empty; the full bar of the check pulses while it works.
          <Progress
            key={transfer.step}
            value={percent ?? 0}
            aria-label={`${transfer.name}: ${t(`transfer.step.${stepKey(transfer)}`)}`}
            className={transfer.step === "verifying" ? "motion-safe:animate-pulse" : undefined}
          />
        )}
        <span className="text-xs text-muted-foreground tabular-nums">{status}</span>
      </div>
      {!finished && (
        <Button
          variant="ghost"
          size="icon-xs"
          aria-label={t("transfer.cancel")}
          disabled={cancelling}
          className="shrink-0 rounded-full text-tertiary hover:bg-transparent hover:text-muted-foreground"
          onClick={() => {
            setCancelling(true);
            void api.cancelTransfer(transfer.id).catch(() => setCancelling(false));
          }}
        >
          <CircleX className="size-4" />
        </Button>
      )}
    </li>
  );
}
