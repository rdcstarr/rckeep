import { FileArchive } from "lucide-react";
import { useTranslation } from "react-i18next";
import MacAlert from "@/components/MacAlert";
import { Button } from "@/components/ui/button";
import type { TransferProgress } from "@/lib/api";
import { breakableName } from "@/lib/format";

interface Props {
  download: TransferProgress | null;
  onUnpack: (download: TransferProgress) => void;
  onClose: () => void;
}

/** Offers to unpack a downloaded zip next to itself. */
export default function UnzipOffer({ download, onUnpack, onClose }: Props) {
  const { t } = useTranslation();

  return (
    <MacAlert
      open={download !== null}
      onOpenChange={(open) => !open && onClose()}
      icon={<FileArchive />}
      title={t("transfer.unzip.title", { name: breakableName(download?.name ?? "") })}
      description={t("transfer.unzip.description")}
    >
      <Button variant="outline" onClick={onClose}>
        {t("transfer.unzip.skip")}
      </Button>
      <Button
        autoFocus
        onClick={() => {
          if (download) onUnpack(download);
          onClose();
        }}
      >
        {t("transfer.unzip.confirm")}
      </Button>
    </MacAlert>
  );
}
