import { useEffect, useRef, useState } from "react";
import { FileArchive, Folder } from "lucide-react";
import { useTranslation } from "react-i18next";
import MacAlert from "@/components/MacAlert";
import { Button } from "@/components/ui/button";
import { api, NAME_EXISTS, NO_SPACE, UPDATING, WRONG_WORDS, type Archive } from "@/lib/api";
import { formatSize } from "@/lib/format";

/** Tells whether an archive is a zip, which converts to a folder; every other archive converts to a zip. */
export function isZipArchive(archive: Archive): boolean {
  return archive.kind === "file" && archive.name.endsWith(".zip");
}

interface Props {
  archive: Archive | null;
  /** Called with true once the conversion is queued, false when the alert is dismissed. */
  onClose: (started: boolean) => void;
  /** Told when the saved recovery words do not open the bucket's archive. */
  onWrongWords?: () => void;
}

/** The alert that explains a conversion and starts it on Convert; Cancel is the default button, and a refusal is shown as the alert's error line. */
export default function ConvertDialog({ archive, onClose, onWrongWords }: Props) {
  const { t, i18n } = useTranslation();
  const [error, setError] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  // Keeps the archive on screen while the alert goes away.
  const shown = useRef(archive);
  if (archive) shown.current = archive;
  const current = shown.current;

  useEffect(() => setError(null), [archive]);

  if (!current) return null;
  const toFolder = isZipArchive(current);
  const target = toFolder ? current.name.slice(0, -".zip".length) : `${current.name}.zip`;

  /** Queues the conversion; the alert stays open with a message when the storage or the Mac refuses it. */
  async function convert() {
    setWorking(true);
    setError(null);
    try {
      await api.startConvert(current!.name);
      onClose(true);
    } catch (failure) {
      const code = String(failure);
      if (code === WRONG_WORDS && onWrongWords) return onWrongWords();
      setError(
        code === NO_SPACE
          ? t("convert.noSpace")
          : code === NAME_EXISTS
            ? t("convert.exists", { name: target })
            : code === UPDATING
              ? t("update.blockedStart")
              : t("convert.failed"),
      );
    } finally {
      setWorking(false);
    }
  }

  return (
    <MacAlert
      open={archive !== null}
      onOpenChange={(open) => !open && !working && onClose(false)}
      icon={toFolder ? <Folder /> : <FileArchive />}
      title={t(toFolder ? "convert.titleFolder" : "convert.titleZip", { name: current.name })}
      description={t("convert.description", { size: formatSize(current.size * 2, i18n.language) })}
      error={error}
    >
      <Button variant="outline" disabled={working} onClick={() => void convert()}>
        {t("convert.confirm")}
      </Button>
      <Button disabled={working} autoFocus onClick={() => onClose(false)}>
        {t("common.cancel")}
      </Button>
    </MacAlert>
  );
}
