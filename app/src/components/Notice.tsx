import { CircleAlert, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";

interface Props {
  message: string;
  onDismiss: () => void;
}

/** A dismissible error line shown under the toolbar when an action could not start. */
export default function Notice({ message, onDismiss }: Props) {
  const { t } = useTranslation();

  return (
    <div role="alert" className="flex items-center gap-3 rounded-xl bg-destructive/10 py-1.5 pr-1.5 pl-3.5 text-sm">
      <CircleAlert className="size-4 shrink-0 text-destructive" />
      <p className="min-w-0 flex-1 break-words">{message}</p>
      <Button variant="ghost" size="icon-sm" aria-label={t("library.dismiss")} onClick={onDismiss}>
        <X />
      </Button>
    </div>
  );
}
