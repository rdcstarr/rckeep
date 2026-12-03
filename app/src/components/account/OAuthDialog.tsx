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
import { OAUTH_PROVIDER_NAMES, accountApi, type AccountState, type OAuthProvider } from "@/lib/accountApi";
import { accountErrorText, toAccountError } from "@/lib/accountErrors";

interface Props {
  provider: OAuthProvider;
  /** What the dialog does with the provider's account; null while it is closed. */
  action: "connect" | "disconnect" | null;
  email: string;
  /** Called with the account once the provider was connected or disconnected. */
  onDone: (account: AccountState) => void;
  onClose: () => void;
}

/** Asks for the current password before connecting or disconnecting `provider`, and for Connect waits with the owner for the browser. */
export default function OAuthDialog({ provider, action, email, onDone, onClose }: Props) {
  const { t } = useTranslation();
  const values = { provider: OAUTH_PROVIDER_NAMES[provider] };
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
        ? accountApi.oauthConnect(provider, password)
        : accountApi.oauthDisconnect(provider, password));
      if (mine !== run.current) return;
      setPassword("");
      setBusy(false);
      onDone(account);
    } catch (failure) {
      if (mine !== run.current) return;
      const error = toAccountError(failure);
      setProblem(accountErrorText(t, error, "oauth", provider));
      setWrongPassword(error.code === "wrong_credentials");
      setBusy(false);
    }
  }

  return (
    <Dialog open={action !== null} onOpenChange={(next) => !next && close()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            {t(action === "disconnect" ? "account.oauth.disconnectTitle" : "account.oauth.connectTitle", values)}
          </DialogTitle>
          <DialogDescription>
            {t(
              action === "disconnect" ? "account.oauth.disconnectDescription" : "account.oauth.connectDescription",
              values,
            )}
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
              {t(action === "connect" ? "account.oauth.waiting" : "account.sending", values)}
            </StatusLine>
          )}
          {problem && <StatusLine kind="error">{problem}</StatusLine>}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={close} disabled={busy && action === "disconnect"}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={password === "" || busy}>
              {t(action === "disconnect" ? "account.oauth.disconnect" : "account.oauth.connect", values)}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
