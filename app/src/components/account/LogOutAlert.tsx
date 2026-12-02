import { LogOut } from "lucide-react";
import { useTranslation } from "react-i18next";
import ConfirmAlert from "@/components/ConfirmAlert";
import { accountApi, type AccountState } from "@/lib/accountApi";
import { accountErrorText, toAccountError } from "@/lib/accountErrors";
import type { Stage } from "@/lib/api";

/** What logging out led to: where the app goes next, and whether the service was told. */
export interface LoggedOut {
  stage: Stage;
  sessionEnded: boolean;
}

interface Props {
  open: boolean;
  account: AccountState;
  /** Called with the outcome once this Mac has logged out, or null when the alert is dismissed. */
  onClose: (result: LoggedOut | null) => void;
  /** Told when the log out command starts and when it ends, so the screen can leave its reply to decide while it is in flight. */
  onWorkingChange?: (working: boolean) => void;
}

/** The alert before logging out of the account on this Mac: what is forgotten, and what the service not answering means; Cancel is the default. */
export default function LogOutAlert({ open, account, onClose, onWorkingChange }: Props) {
  const { t } = useTranslation();
  const sentences = [
    t("account.logOut.description"),
    account.offline && t("account.logOut.offline"),
  ].filter(Boolean);

  return (
    <ConfirmAlert
      open={open}
      icon={<LogOut />}
      title={t("account.logOut.title")}
      description={sentences.join(" ")}
      confirm={t("account.logOut.confirm")}
      run={async () => onClose(await accountApi.logOut())}
      errorText={(failure) => accountErrorText(t, toAccountError(failure))}
      onClose={() => onClose(null)}
      onWorkingChange={onWorkingChange}
    />
  );
}
