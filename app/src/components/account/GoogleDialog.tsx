import { useRef, useState } from "react";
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
import { accountErrorText, toAccountError } from "@/lib/accountErrors";

interface Props {
  /** What the dialog does with the Google account; null while it is closed. */
  action: "connect" | "disconnect" | null;
  email: string;
  /** Called with the account once Google was connected or disconnected. */
  onDone: (account: AccountState) => void;
  onClose: () => void;
}

/** Asks for the current password before connecting or disconnecting Google, and for Connect waits with the owner for the browser. */
export default function GoogleDialog({ action, email, onDone, onClose }: Props) {
  const { t } = useTranslation();
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [wrongPassword, setWrongPassword] = useState(false);
  // Counts the sends: closing or sending again makes the answer of an earlier one stale, so it changes nothing.
  const run = useRef(0);

  /** Forgets the password and closes; a wait for the browser is cancelled in the Mac as well and its answer will not count. */
  function close() {
    if (busy && action === "connect") void accountApi.cancel().catch(() => {});
    run.current += 1;
    setPassword("");
    setProblem(null);
    setWrongPassword(false);
    setBusy(false);
    onClose();
  }

  /** Sends the password with the command; the browser part of Connect keeps the dialog waiting. */
  async function submit(event: React.FormEvent) {
    event.preventDefault();
    const mine = ++run.current;
    setBusy(true);
    setProblem(null);
    setWrongPassword(false);
    try {
      const account = await (action === "connect"
        ? accountApi.googleConnect(password)
        : accountApi.googleDisconnect(password));
      if (mine !== run.current) return;
      setPassword("");
      setBusy(false);
      onDone(account);
    } catch (failure) {
      if (mine !== run.current) return;
      const error = toAccountError(failure);
      setProblem(accountErrorText(t, error, "google"));
      setWrongPassword(error.code === "wrong_credentials");
      setBusy(false);
    }
  }

  return (
    <Dialog open={action !== null} onOpenChange={(next) => !next && close()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            {t(action === "disconnect" ? "account.google.disconnectTitle" : "account.google.connectTitle")}
          </DialogTitle>
          <DialogDescription>
            {t(action === "disconnect" ? "account.google.disconnectDescription" : "account.google.connectDescription")}
          </DialogDescription>
        </DialogHeader>
        <form onSubmit={submit} className="grid gap-4">
          <PasswordFields
            email={email}
            password={password}
            repeat=""
            onChange={(next) => {
              setPassword(next);
              setProblem(null);
              setWrongPassword(false);
            }}
            choosing={false}
            label={t("account.changePassword.current")}
            invalid={wrongPassword}
            busy={busy}
            autoFocus
          />
          {busy && (
            <StatusLine kind="busy">
              {t(action === "connect" ? "account.google.waiting" : "account.sending")}
            </StatusLine>
          )}
          {problem && <StatusLine kind="error">{problem}</StatusLine>}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={close} disabled={busy && action === "disconnect"}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={password === "" || busy}>
              {t(action === "disconnect" ? "account.google.disconnect" : "account.google.connect")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
