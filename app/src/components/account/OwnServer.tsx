import { useId, useState } from "react";
import { ChevronRight } from "lucide-react";
import { useTranslation } from "react-i18next";
import { FormGroup, FormRow, ROW_INPUT } from "@/components/FormGroup";
import { StatusLine } from "@/components/account/StatusLine";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { accountApi, type AccountState } from "@/lib/accountApi";
import { accountErrorText, toAccountError } from "@/lib/accountErrors";
import { serverName } from "@/lib/serverName";
import { cn } from "@/lib/utils";

interface Props {
  account: AccountState;
  /** Told with the account as the service check left it. */
  onAccount: (account: AccountState) => void;
  /** Told when a server starts and stops being asked: nothing may be sent meanwhile. */
  onBusy: (busy: boolean) => void;
  /** True while something else on the screen is being sent: the server it goes to does not change under it. */
  disabled?: boolean;
}

/** Which server Sign in uses, always said, with the "Own server" disclosure under it: an address checked before anything is sent, and the way back to the hosted one. */
export default function OwnServer({ account, onAccount, onBusy, disabled = false }: Props) {
  const { t } = useTranslation();
  const panel = useId();
  const [open, setOpen] = useState(!account.hostedServer);
  const [address, setAddress] = useState("");
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  /** Asks the Mac to use another server, or the hosted one with null; a refused address changes nothing. */
  async function choose(next: string | null) {
    setBusy(true);
    onBusy(true);
    setProblem(null);
    try {
      onAccount(await accountApi.setServer(next));
      setAddress("");
    } catch (failure) {
      setProblem(accountErrorText(t, toAccountError(failure)));
    } finally {
      setBusy(false);
      onBusy(false);
    }
  }

  return (
    <div className="flex flex-col gap-2">
      <ServerLine account={account} />
      <Button
        type="button"
        variant="link"
        size="xs"
        className="gap-1 self-center px-1 text-muted-foreground"
        disabled={disabled}
        aria-expanded={open}
        aria-controls={panel}
        onClick={() => setOpen(!open)}
      >
        <ChevronRight className={cn("size-3 transition-transform", open && "rotate-90")} />
        {t("account.server.toggle")}
      </Button>
      <div id={panel}>
        {open && (
          <form
            onSubmit={(event) => {
              event.preventDefault();
              void choose(address.trim());
            }}
            className="flex flex-col gap-2"
          >
            <FormGroup>
              <FormRow label={t("account.server.address")}>
                <Input
                  value={address}
                  onChange={(event) => {
                    setAddress(event.target.value);
                    setProblem(null);
                  }}
                  placeholder={t("account.server.placeholder")}
                  inputMode="url"
                  autoComplete="off"
                  autoCapitalize="off"
                  spellCheck={false}
                  aria-invalid={problem ? true : undefined}
                  aria-describedby={`${panel}-status`}
                  className={ROW_INPUT}
                />
              </FormRow>
            </FormGroup>
            <div id={`${panel}-status`} className="flex flex-col gap-1">
              {busy && <StatusLine kind="busy">{t("account.server.checking")}</StatusLine>}
              {problem && <StatusLine kind="error">{problem}</StatusLine>}
            </div>
            <div className="flex items-center justify-between gap-3">
              {account.hostedServer ? (
                <span />
              ) : (
                <Button type="button" variant="outline" size="sm" disabled={disabled || busy} onClick={() => void choose(null)}>
                  {t("account.server.useHosted")}
                </Button>
              )}
              <Button type="submit" size="sm" disabled={disabled || busy || address.trim() === ""}>
                {t("account.server.use")}
              </Button>
            </div>
          </form>
        )}
      </div>
    </div>
  );
}

/** The line that says which server receives what is typed on the form. */
export function ServerLine({ account }: { account: AccountState }) {
  const { t } = useTranslation();
  const server = serverName(account.server);
  return (
    <div role="status">
      <StatusLine kind="note" centered>
        {t(account.hostedServer ? "account.server.hosted" : "account.server.using", { server })}
      </StatusLine>
    </div>
  );
}
