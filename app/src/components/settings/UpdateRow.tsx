import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { FormGroup } from "@/components/FormGroup";
import { Button } from "@/components/ui/button";
import type { UpdaterControls } from "@/hooks/useUpdater";
import { updater as backend } from "@/lib/updater";
import { cn } from "@/lib/utils";

type Manual = "idle" | "checking" | "upToDate" | "unreachable";

/** The settings line with the installed version, a "Check for updates" button and what the check found. */
export default function UpdateRow({ updater }: { updater: UpdaterControls }) {
  const { t } = useTranslation();
  const [installed, setInstalled] = useState<string | null>(null);
  const [manual, setManual] = useState<Manual>("idle");
  const { version, state, blocked } = updater;
  const offered = state.kind !== "idle" && version !== null;
  const working = state.kind === "downloading" || state.kind === "installing";

  useEffect(() => {
    backend.version().then(setInstalled).catch(() => setInstalled(null));
  }, []);

  /** Checks by hand; an offered update then shows in this line and in the toolbar. */
  async function checkNow() {
    setManual("checking");
    const outcome = await updater.check();
    setManual(outcome === "available" ? "idle" : outcome);
  }

  const failed = state.kind === "failed";
  let status: string | null = null;
  if (failed) status = t(state.reason === "unverified" ? "update.unverified" : "update.failed");
  else if (state.kind === "installing" || (state.kind === "downloading" && state.percent === null))
    status = t("update.installing");
  else if (state.kind === "downloading") status = t("update.downloading", { percent: state.percent });
  else if (manual === "checking") status = t("update.checking");
  else if (manual === "upToDate") status = t("update.upToDate");
  else if (manual === "unreachable") status = t("update.unreachable");
  else if (offered) status = t("update.available", { version });
  // Without a manual check, the line still says what the automatic one found, so it is never blank.
  else if (updater.lastCheck === "upToDate") status = t("update.upToDate");
  else if (updater.lastCheck === "unreachable") status = t("update.unreachable");
  else status = t("update.checking");

  return (
    <FormGroup>
      <div className="flex min-h-11 items-center gap-3 px-3 py-2">
        <div className="flex min-w-0 flex-1 flex-col">
          <span>{t("update.version", { version: installed ?? "…" })}</span>
          <span
            role="status"
            className={cn("min-h-4 text-xs", failed || manual === "unreachable" ? "text-destructive" : "text-muted-foreground")}
          >
            {status}
          </span>
        </div>
        {offered && !working ? (
          <Button
            aria-disabled={blocked || undefined}
            caption={blocked ? t("update.afterTransfers") : undefined}
            className={blocked ? "opacity-40 hover:brightness-100 active:brightness-100" : undefined}
            onClick={() => !blocked && void updater.install()}
          >
            {t("update.to", { version })}
          </Button>
        ) : (
          <Button variant="outline" disabled={manual === "checking" || working} onClick={() => void checkNow()}>
            {t("update.check")}
          </Button>
        )}
      </div>
    </FormGroup>
  );
}
