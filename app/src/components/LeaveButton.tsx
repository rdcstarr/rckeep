import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import LogOutAlert, { type LoggedOut } from "@/components/account/LogOutAlert";
import { Button } from "@/components/ui/button";
import { useLogOutAsk } from "@/hooks/useLogOutAsk";
import type { AccountState } from "@/lib/accountApi";

/** What a setup screen needs to be left: whose it is, and where leaving leads. */
export interface LeaveProps {
  /** The account as this Mac knows it. */
  account: AccountState;
  onLoggedOut: (result: LoggedOut) => void;
  /** Told whether the way out is being used: its question is asked or open, or its command runs. */
  onLeaving?: (leaving: boolean) => void;
}

/** The way out of a setup screen: Log out, with its question. */
export default function LeaveButton({ account, onLoggedOut, onLeaving }: LeaveProps) {
  const { t } = useTranslation();
  const logOut = useLogOutAsk(account);
  const leaving = logOut.asking || logOut.open;
  useEffect(() => {
    onLeaving?.(leaving);
    return () => onLeaving?.(false);
  }, [leaving, onLeaving]);

  return (
    <>
      <Button
        type="button"
        variant="destructive"
        disabled={logOut.asking}
        aria-busy={logOut.asking || undefined}
        onClick={() => void logOut.ask()}
      >
        {logOut.asking ? t("account.logOut.checking") : t("account.logOut.button")}
      </Button>
      <LogOutAlert
        open={logOut.open}
        account={logOut.account ?? account}
        onClose={(result) => {
          logOut.close();
          if (result) onLoggedOut(result);
        }}
      />
    </>
  );
}
