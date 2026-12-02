import { CloudOff } from "lucide-react";
import { useTranslation } from "react-i18next";
import LibraryPlaceholder from "@/components/LibraryPlaceholder";
import { Button } from "@/components/ui/button";

interface Props {
  /** Why the listing is not there: the storage could not be reached, or something else went wrong. */
  kind: "unreachable" | "failed";
  onRetry: () => void;
}

/** What stands in for a listing that could not be read, with the button that reads it again. */
export default function ListingProblem({ kind, onRetry }: Props) {
  const { t } = useTranslation();

  return (
    <LibraryPlaceholder
      icon={<CloudOff />}
      title={t(`library.${kind}.title`)}
      description={t(`library.${kind}.description`)}
    >
      <Button variant="outline" onClick={onRetry}>
        {t("common.retry")}
      </Button>
    </LibraryPlaceholder>
  );
}
