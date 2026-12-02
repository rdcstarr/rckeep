import { Globe } from "lucide-react";
import { useTranslation } from "react-i18next";
import Screen from "@/components/Screen";
import { StatusLine } from "@/components/account/StatusLine";
import { Button } from "@/components/ui/button";

/** The screen shown while the system browser holds the sign-in: what to do there and a way to give up. */
export default function GoogleWaiting({ onCancel }: { onCancel: () => void }) {
  const { t } = useTranslation();

  return (
    <Screen
      icon={<Globe />}
      title={t("account.google.waitingTitle")}
      description={t("account.google.waitingDescription")}
    >
      <StatusLine kind="busy" centered>
        {t("account.google.waiting")}
      </StatusLine>
      <div className="flex justify-center">
        <Button variant="outline" autoFocus onClick={onCancel}>
          {t("common.cancel")}
        </Button>
      </div>
    </Screen>
  );
}
