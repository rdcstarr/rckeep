import { useRef, useState } from "react";
import { Trash2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import MacAlert from "@/components/MacAlert";
import { Button } from "@/components/ui/button";
import { api, WRONG_WORDS } from "@/lib/api";
import { breakableName } from "@/lib/format";

interface Props {
  archive: string | null;
  onClose: (deleted: boolean) => void;
  /** Told when the saved recovery words do not open the bucket's archive. */
  onWrongWords?: () => void;
}

/** Asks to confirm the deletion of the named archive; Cancel is the default button and deleting happens only on the red one. */
export default function DeleteDialog({ archive, onClose, onWrongWords }: Props) {
  const { t } = useTranslation();
  const [working, setWorking] = useState(false);
  const [failed, setFailed] = useState(false);
  // Keeps the name on screen while the alert goes away.
  const shownName = useRef(archive);
  if (archive) shownName.current = archive;

  /** Deletes the archive; the alert stays open with a message when it fails. */
  async function confirm() {
    if (!archive) return;
    setWorking(true);
    setFailed(false);
    try {
      await api.deleteArchive(archive);
      onClose(true);
    } catch (error) {
      if (String(error) === WRONG_WORDS && onWrongWords) onWrongWords();
      else setFailed(true);
    } finally {
      setWorking(false);
    }
  }

  return (
    <MacAlert
      open={archive !== null}
      onOpenChange={(open) => {
        if (!open && !working) {
          setFailed(false);
          onClose(false);
        }
      }}
      icon={<Trash2 />}
      title={t("library.delete.title", { name: breakableName(shownName.current ?? "") })}
      description={t("library.delete.description")}
      error={failed ? t("library.delete.failed", { name: shownName.current }) : null}
    >
      <Button variant="destructive" disabled={working} onClick={() => void confirm()}>
        {t(working ? "library.delete.working" : "library.delete.confirm")}
      </Button>
      <Button disabled={working} autoFocus onClick={() => onClose(false)}>
        {t("common.cancel")}
      </Button>
    </MacAlert>
  );
}
