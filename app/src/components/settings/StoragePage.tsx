import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import ConnectionForm from "@/components/ConnectionForm";
import { StatusLine } from "@/components/account/StatusLine";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { api, type SavedConnection, type Stage } from "@/lib/api";

interface Props {
  /** True while a transfer is queued or running: a save refused for it is tried again once it ends. */
  transfersBusy: boolean;
  onConnected: (stage: Stage) => void;
}

/** The Storage page of Settings: the saved connection read from the backend, with its address and bucket locked and only the keys edited; it replaces the saved connection only on success. */
export default function StoragePage({ transfersBusy, onConnected }: Props) {
  const { t } = useTranslation();
  // Bumped when another Mac changed the storage first, so the saved values are read again.
  const [reload, setReload] = useState(0);
  const [changedElsewhere, setChangedElsewhere] = useState(false);
  const [saved, setSaved] = useState<SavedConnection | null | undefined>(undefined);
  // The backend could not answer: the page says so instead of showing empty locked fields.
  const [unreadable, setUnreadable] = useState(false);

  useEffect(() => {
    let stale = false;
    setSaved(undefined);
    setUnreadable(false);
    api
      .savedConnection()
      .then((connection) => !stale && setSaved(connection))
      .catch(() => !stale && setUnreadable(true));
    return () => {
      stale = true;
    };
  }, [reload]);

  return (
    <div className="flex flex-col gap-2">
      <p className="px-1 text-xs text-muted-foreground">{t("settings.storageDescription")}</p>
      {unreadable ? (
        <div className="flex items-start justify-between gap-3">
          <StatusLine kind="error">{t("settings.unreadable")}</StatusLine>
          <Button variant="outline" size="sm" onClick={() => setReload((count) => count + 1)}>
            {t("common.retry")}
          </Button>
        </div>
      ) : saved === undefined ? (
        <div className="flex flex-col gap-2" role="status" aria-label={t("settings.loading")}>
          <Skeleton className="h-9" />
          <Skeleton className="h-9" />
          <Skeleton className="h-9" />
          <Skeleton className="h-9" />
        </div>
      ) : (
        <ConnectionForm
          key={reload}
          initial={saved}
          transfersBusy={transfersBusy}
          lockNote={t("connect.failure.account")}
          onConflict={() => {
            setChangedElsewhere(true);
            setReload((count) => count + 1);
          }}
          onConnected={onConnected}
        />
      )}
      {saved?.plainHttp && <p className="px-1 text-xs text-muted-foreground">{t("settings.plainHttp")}</p>}
      {changedElsewhere && <StatusLine kind="error">{t("account.errors.conflict")}</StatusLine>}
    </div>
  );
}
