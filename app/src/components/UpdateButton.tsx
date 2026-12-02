import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import type { UpdaterControls } from "@/hooks/useUpdater";

/** The toolbar's Update capsule: names the new version, waits for transfers, shows the download percent, and offers a retry after a failure. */
export default function UpdateButton({ updater }: { updater: UpdaterControls }) {
  const { t } = useTranslation();
  const { state, version, blocked } = updater;

  if (state.kind === "idle" || !version) return null;

  if (state.kind === "downloading" || state.kind === "installing") {
    return (
      <Button aria-disabled caption={t("update.working")} className="h-9 cursor-default tabular-nums hover:brightness-100 active:brightness-100">
        {state.kind === "installing" || state.percent === null
          ? t("update.installing")
          : t("update.downloading", { percent: state.percent })}
      </Button>
    );
  }

  if (state.kind === "failed") {
    return (
      <Button
        variant="destructive"
        className="h-9"
        caption={t("update.retry")}
        onClick={() => void updater.install()}
      >
        {t(state.reason === "unverified" ? "update.unverified" : "update.failed")}
      </Button>
    );
  }

  // aria-disabled keeps the pointer events, so the caption can still explain the wait.
  return (
    <Button
      aria-disabled={blocked || undefined}
      caption={blocked ? t("update.afterTransfers") : undefined}
      className={blocked ? "h-9 opacity-40 hover:brightness-100 active:brightness-100" : "h-9"}
      onClick={() => !blocked && void updater.install()}
    >
      {t("update.to", { version })}
    </Button>
  );
}
