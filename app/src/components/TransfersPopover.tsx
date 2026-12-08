import { ArrowDownUp } from "lucide-react";
import { useTranslation } from "react-i18next";
import { SymbolIcon } from "@/components/NativeIcons";
import { Button } from "@/components/ui/button";
import ToolbarGroup from "@/components/ToolbarGroup";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import TransferRow from "@/components/TransferRow";
import { isFinished, overallPercent, type TransferProgress } from "@/lib/api";

interface Props {
  transfers: TransferProgress[];
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onClear: () => void;
}

/** The toolbar's Transfers button, with a progress ring, and the Safari-style popover it opens under itself. */
export default function TransfersPopover({ transfers, open, onOpenChange, onClear }: Props) {
  const { t } = useTranslation();
  const overall = overallPercent(transfers);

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
