import { useState } from "react";
import { useTranslation } from "react-i18next";
import PasswordFields from "@/components/account/PasswordFields";
import { StatusLine } from "@/components/account/StatusLine";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { accountApi, type AccountState } from "@/lib/accountApi";
import { accountErrorText, isFloorRefusal, toAccountError } from "@/lib/accountErrors";

interface Props {
  open: boolean;
  email: string;
  /** True when a Google account is connected, which a new password disconnects: the dialog says so before the change. */
  googleConnected: boolean;
  /** Called with the account once the password changed. */
  onChanged: (account: AccountState) => void;
  onClose: () => void;
}

/** The dialog that changes the password: the current one, then a new one asked twice, with the floor and a generated passphrase. */
export default function ChangePasswordDialog({ open, email, googleConnected, onChanged, onClose }: Props) {
  const { t } = useTranslation();
  const [current, setCurrent] = useState("");
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [busy, setBusy] = useState(false);
  const [floor, setFloor] = useState<string | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [wrongCurrent, setWrongCurrent] = useState(false);

  /** Forgets every password typed, so nothing is left in this component once the dialog is gone. */
  function clear() {
    setCurrent("");
    setPassword("");
    setRepeat("");
    setFloor(null);
    setFailure(null);
    setWrongCurrent(false);
  }

  /** Checks the floor, then changes the password; the answer lost on the way is told apart from a refusal. */
  async function submit(event: React.FormEvent) {
    event.preventDefault();
    setBusy(true);
    setFloor(null);
    setFailure(null);
    setWrongCurrent(false);
    try {
      const refusal = await accountApi.checkPassword(password, email);
      if (refusal) {
        setFloor(accountErrorText(t, { code: refusal }));
        return;
      }
      const account = await accountApi.changePassword(current, password);
      clear();
      onChanged(account);
    } catch (error) {
      const refused = toAccountError(error);
      if (isFloorRefusal(refused.code))
        setFloor(accountErrorText(t, refused));
      else {
        setFailure(accountErrorText(t, refused, "changePassword"));
        setWrongCurrent(refused.code === "wrong_credentials");
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next && !busy) {
          clear();
          onClose();
        }
      }}
    >
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("account.changePassword.title")}</DialogTitle>
          <DialogDescription>{t("account.changePassword.description")}</DialogDescription>
        </DialogHeader>
        <form onSubmit={submit} className="grid gap-4">
          {googleConnected && <StatusLine kind="note">{t("account.changePassword.googleDisconnected")}</StatusLine>}
          <PasswordFields
            email={email}
            password={current}
            repeat=""
            onChange={(next) => {
              setCurrent(next);
              setFailure(null);
              setWrongCurrent(false);
            }}
            choosing={false}
            label={t("account.changePassword.current")}
            invalid={wrongCurrent}
            busy={busy}
            autoFocus
          />
          <PasswordFields
            email={email}
            password={password}
            repeat={repeat}
            onChange={(next, again) => {
              setPassword(next);
              setRepeat(again);
              setFloor(null);
              setFailure(null);
            }}
            choosing
            busy={busy}
            label={t("account.changePassword.new")}
            repeatLabel={t("account.changePassword.repeat")}
            problem={floor}
          />
          {busy && <StatusLine kind="busy">{t("account.newPassword.saving")}</StatusLine>}
          {failure && <StatusLine kind="error">{failure}</StatusLine>}
          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              disabled={busy}
              onClick={() => {
                clear();
                onClose();
              }}
            >
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={current === "" || password === "" || repeat !== password || busy}>
              {t("account.changePassword.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
