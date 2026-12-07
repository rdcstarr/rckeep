import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import PanelHeadline from "@/components/PanelHeadline";
import PanelSummary from "@/components/PanelSummary";
import TransferRow from "@/components/TransferRow";
import { Button } from "@/components/ui/button";
import { usePanelApprovals } from "@/hooks/usePanelApprovals";
import { PANEL_MAX_HEIGHT, PANEL_WIDTH, usePanelHeight } from "@/hooks/usePanelHeight";
import { usePanelListing } from "@/hooks/usePanelListing";
import { usePanelShown } from "@/hooks/usePanelShown";
import { useQuitting } from "@/hooks/useQuitting";
import { useTransfers } from "@/hooks/useTransfers";
import { api, isFinished } from "@/lib/api";
import { headline } from "@/lib/headline";
import { orderTransfers } from "@/lib/transferOrder";

/** The menu bar panel: the one headline that matters most, the transfers of this launch, a summary of the archive and the way into the window. */
export default function MenuBarPanel() {
  const { t } = useTranslation();
  const surface = useRef<HTMLElement>(null);
  const { shown, opened } = usePanelShown();
  const { transfers, clearFinished } = useTransfers(() => {});
  const { listing, load } = usePanelListing(opened);
  const approvals = usePanelApprovals(shown);
  const quitting = useQuitting();
  usePanelHeight(surface);

  useEffect(() => {
    document.body.classList.add("panel");
    const onKey = (event: KeyboardEvent) => event.key === "Escape" && void api.hidePanel();
    window.addEventListener("keydown", onKey);
    return () => {
      document.body.classList.remove("panel");
      window.removeEventListener("keydown", onKey);
    };
  }, []);

  const lead = headline({ quitting, approvals, transfers, listing });
  const ordered = orderTransfers(transfers);

  return (
    <main
      ref={surface}
      style={{ width: PANEL_WIDTH, maxHeight: PANEL_MAX_HEIGHT }}
      className="flex flex-col overflow-hidden rounded-[10px] bg-popover text-popover-foreground shadow-edge"
    >
      <PanelHeadline headline={lead} onRetry={() => void load(true)} />
      {!quitting && (
        <>
          {ordered.length > 0 && (
            <>
              <ul aria-label={t("transfer.label")} className="min-h-0 divide-y overflow-y-auto border-t">
                {ordered.map((transfer) => (
                  <TransferRow key={transfer.id} transfer={transfer} />
                ))}
              </ul>
              {ordered.some((transfer) => isFinished(transfer.step)) && (
                <div className="flex justify-end border-t px-4 py-2">
                  <Button variant="link" size="xs" className="h-auto px-0 text-xs" onClick={clearFinished}>
                    {t("transfer.clear")}
                  </Button>
                </div>
              )}
            </>
          )}
          {ordered.length === 0 && <PanelSummary listing={listing} />}
          <div className="flex justify-end border-t px-3 py-2.5">
            <Button onClick={() => void api.openMainWindow()}>{t("panel.open")}</Button>
          </div>
        </>
      )}
    </main>
  );
}
