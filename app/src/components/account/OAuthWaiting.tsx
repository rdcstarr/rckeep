import { Globe } from "lucide-react";
import { useTranslation } from "react-i18next";
import Screen from "@/components/Screen";
import { StatusLine } from "@/components/account/StatusLine";
import { Button } from "@/components/ui/button";
import { OAUTH_PROVIDER_NAMES, type OAuthProvider } from "@/lib/accountApi";

/** The screen shown while the system browser holds the sign-in with `provider`: what to do there and a way to give up. */
export default function OAuthWaiting({ provider, onCancel }: { provider: OAuthProvider; onCancel: () => void }) {
  const { t } = useTranslation();
  const values = { provider: OAUTH_PROVIDER_NAMES[provider] };

  return (
    <Screen
      icon={<Globe />}
      title={t("account.oauth.waitingTitle", values)}
      description={t("account.oauth.waitingDescription", values)}
    >
      <StatusLine kind="busy" centered>
        {t("account.oauth.waiting", values)}
      </StatusLine>
      <div className="flex justify-center">
        <Button variant="outline" autoFocus onClick={onCancel}>
          {t("common.cancel")}
        </Button>
      </div>
    </Screen>
  );
}
