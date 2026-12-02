import { MonitorOff } from "lucide-react";
import { useTranslation } from "react-i18next";
import ConfirmAlert from "@/components/ConfirmAlert";
import { accountApi } from "@/lib/accountApi";
import { accountErrorText, toAccountError } from "@/lib/accountErrors";

interface Props {
  open: boolean;
  /** Called with true once every other Mac was logged out, false when the alert is dismissed. */
  onClose: (done: boolean) => void;
}

/** The alert before ending every other Mac's session: what it does and what it cannot undo on a Mac in someone else's hands. */
export default function LogOutOthersAlert({ open, onClose }: Props) {
  const { t } = useTranslation();

  return (
    <ConfirmAlert
      open={open}
      icon={<MonitorOff />}
      title={t("account.others.title")}
      description={t("account.others.description")}
      confirm={t("account.others.confirm")}
      run={async () => {
        await accountApi.logOutOthers();
        onClose(true);
      }}
      errorText={(failure) => accountErrorText(t, toAccountError(failure))}
      onClose={() => onClose(false)}
    />
  );
}
