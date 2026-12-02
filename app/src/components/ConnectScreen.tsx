import { HardDrive } from "lucide-react";
import { useTranslation } from "react-i18next";
import ConnectionForm from "@/components/ConnectionForm";
import LeaveButton, { type LeaveProps } from "@/components/LeaveButton";
import Screen from "@/components/Screen";
import { api, type Stage } from "@/lib/api";

interface Props extends LeaveProps {
  onConnected: (stage: Stage) => void;
}

/** The screen that adds the account's storage: four rows in a grouped box, the live result of testing them, and Log out beside Save. */
export default function ConnectScreen({ onConnected, account, onLoggedOut }: Props) {
  const { t } = useTranslation();

  return (
    <Screen
      icon={<HardDrive />}
      title={t("connect.title")}
      description={t("connect.description")}
    >
      <ConnectionForm
        onConnected={onConnected}
        // Another Mac added the account's first storage before this one: where the app stands has changed, so it is read again.
        onConflict={() =>
          void api
            .stage()
            .then(onConnected)
            .catch(() => {})
        }
        autoFocus
        leading={<LeaveButton account={account} onLoggedOut={onLoggedOut} />}
      />
    </Screen>
  );
}
