import { useState } from "react";
import { useTranslation } from "react-i18next";
import { FormGroup } from "@/components/FormGroup";
import AccountRow from "@/components/settings/AccountRow";
import ChangePasswordDialog from "@/components/account/ChangePasswordDialog";
import LogOutOthersAlert from "@/components/account/LogOutOthersAlert";
import OAuthDialog from "@/components/account/OAuthDialog";
import { OAUTH_MARKS } from "@/components/account/oauthMarks";
import { StatusLine } from "@/components/account/StatusLine";
import { Button } from "@/components/ui/button";
import {
  OAUTH_PROVIDER_NAMES,
  OAUTH_PROVIDERS,
  accountApi,
  type AccountNotice,
  type AccountState,
  type OAuthProvider,
} from "@/lib/accountApi";
import { accountErrorText, toAccountError } from "@/lib/accountErrors";
import type { SignInPurpose } from "@/components/account/SignInScreen";
import { serverName } from "@/lib/serverName";

interface Props {
  account: AccountState;
  /** True while a transfer is queued or running: logging out must wait. */
  transfersBusy: boolean;
  /** True while the service is asked before the log out alert opens. */
  loggingOutAsk: boolean;
  onAccount: (account: AccountState) => void;
  /** Opens the sign-in screen over the library for this purpose. */
  onSignIn: (purpose: SignInPurpose) => void;
  /** Starts the question about logging out. */
  onLogOut: () => void;
}

/** The Account page of Settings: who is signed in, the password, the connected Google and GitHub accounts, the other Macs, everything the account has to say, and Log out at the foot. */
export default function AccountPage({ account, transfersBusy, loggingOutAsk, onAccount, onSignIn, onLogOut }: Props) {
  const { t } = useTranslation();
  const [changing, setChanging] = useState(false);
  // The provider of the dialog last opened, which stays while the dialog closes.
  const [oauthProvider, setOAuthProvider] = useState<OAuthProvider>("google");
  const [oauthAction, setOAuthAction] = useState<"connect" | "disconnect" | null>(null);
  const [loggingOutOthers, setLoggingOutOthers] = useState(false);
  const [done, setDone] = useState<string | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  // What is being sent from a row or a notice: its buttons wait, so the same press cannot be sent twice.
  const [running, setRunning] = useState(false);

  /** Runs an account command from a notice or a row and shows its refusal under the group; the earlier note is gone as it starts. */
  async function run(command: () => Promise<AccountState>) {
    setFailure(null);
    setDone(null);
    setRunning(true);
    try {
      onAccount(await command());
    } catch (error) {
      setFailure(accountErrorText(t, toAccountError(error)));
    } finally {
      setRunning(false);
    }
  }

  /** Opens one of the dialogs, with the note of the last one gone. */
  function opening(open: () => void) {
    setDone(null);
    setFailure(null);
    open();
  }

  // A session that ended leaves only what needs no session: the rows that talk to the service wait, with the reason as their caption.
  const inert = account.signInAgain;
  const inertCaption = inert ? t("account.settings.signInFirst") : undefined;
  /** Props that make a button inert in the way Update is while it waits, and press nothing. */
  const waiting = (on: boolean) => ({
    "aria-disabled": on || undefined,
    caption: on ? inertCaption : undefined,
    className: on ? "opacity-40" : undefined,
  });

  /** Opens the connect or disconnect dialog of `provider`. */
  function openOAuth(provider: OAuthProvider, action: "connect" | "disconnect") {
    opening(() => {
      setOAuthProvider(provider);
      setOAuthAction(action);
    });
  }

  return (
    <div className="flex flex-col gap-2">
      <FormGroup>
        {account.signInAgain && (
          <AccountRow
            title={t("account.settings.sessionEndedTitle")}
            status={t("account.settings.sessionEnded")}
            problem
            action={<Button onClick={() => onSignIn("signInAgain")}>{t("account.settings.signInAgain")}</Button>}
          />
        )}
        <AccountRow
          title={account.email ?? ""}
          caption={account.email ?? undefined}
          status={
            account.signInAgain
              ? undefined
              : account.hostedServer
                ? t("account.settings.signedIn")
                : t("account.settings.signedInTo", { server: serverName(account.server) })
          }
        />
        <AccountRow
          title={t("account.settings.password")}
          status={account.hasPassword ? undefined : t("account.settings.noPassword")}
          action={
            account.hasPassword ? (
              <Button variant="outline" {...waiting(inert)} onClick={() => !inert && opening(() => setChanging(true))}>
                {t("account.settings.change")}
              </Button>
            ) : (
              <Button variant="outline" onClick={() => onSignIn("setPassword")}>
                {t("account.settings.set")}
              </Button>
            )
          }
        />
        {OAUTH_PROVIDERS.filter((provider) => account[`${provider}Available`] || account[`${provider}Connected`]).map(
          (provider) => {
            const Mark = OAUTH_MARKS[provider];
            const values = { provider: OAUTH_PROVIDER_NAMES[provider] };
            const connected = account[`${provider}Connected`];
            return (
              <AccountRow
                key={provider}
                title={OAUTH_PROVIDER_NAMES[provider]}
                status={t(
                  connected
                    ? account.hasPassword
                      ? "account.settings.connected"
                      : "account.settings.connectedNoPassword"
                    : "account.settings.notConnected",
                )}
                action={
                  connected ? (
                    <Button
                      variant="outline"
                      {...(account.hasPassword
                        ? waiting(inert)
                        : {
                            "aria-disabled": true,
                            caption: t("account.settings.needsPassword"),
                            className: "opacity-40",
                          })}
                      onClick={() => account.hasPassword && !inert && openOAuth(provider, "disconnect")}
                    >
                      {t("account.oauth.disconnect", values)}
                    </Button>
                  ) : (
                    <Button
                      variant="outline"
                      {...waiting(inert)}
                      onClick={() => !inert && openOAuth(provider, "connect")}
                    >
                      <Mark />
                      {t("account.oauth.connect", values)}
                    </Button>
                  )
                }
              />
            );
          },
        )}
        <AccountRow
          title={t("account.settings.others")}
          status={t("account.settings.othersDescription")}
          action={
            <Button
              variant="outline"
              {...waiting(inert)}
              onClick={() => !inert && opening(() => setLoggingOutOthers(true))}
            >
              {t("account.settings.othersButton")}
            </Button>
          }
        />
      </FormGroup>
      <div className="flex flex-col gap-1.5">
        {account.upgradeRequired && <StatusLine kind="error">{t("account.errors.upgrade_required")}</StatusLine>}
        {account.offline && (
          <div className="flex items-start justify-between gap-3">
            <StatusLine kind="note">{t("account.settings.offline")}</StatusLine>
            <Button variant="outline" size="sm" disabled={running} onClick={() => void run(accountApi.sync)}>
              {t("account.settings.checkAgain")}
            </Button>
          </div>
        )}
        {account.notices.map((notice) => (
          <NoticeLine
            key={notice.id}
            notice={notice}
            running={running}
            waiting={waiting(inert)}
            onRun={run}
          />
        ))}
        {done && <StatusLine kind="ok">{done}</StatusLine>}
        {failure && <StatusLine kind="error">{failure}</StatusLine>}
      </div>
      <ChangePasswordDialog
        open={changing}
        email={account.email ?? ""}
        connected={account.googleConnected || account.githubConnected}
        onChanged={(next) => {
          onAccount(next);
          setChanging(false);
          setDone(t("account.settings.passwordChanged"));
        }}
        onClose={() => setChanging(false)}
      />
      <OAuthDialog
        provider={oauthProvider}
        action={oauthAction}
        email={account.email ?? ""}
        onDone={(next) => {
          onAccount(next);
          setDone(
            t(oauthAction === "connect" ? "account.settings.providerConnected" : "account.settings.providerDisconnected", {
              provider: OAUTH_PROVIDER_NAMES[oauthProvider],
            }),
          );
          setOAuthAction(null);
        }}
        onClose={() => setOAuthAction(null)}
      />
      <LogOutOthersAlert
        open={loggingOutOthers}
        onClose={(ok) => {
          setLoggingOutOthers(false);
          if (ok) setDone(t("account.settings.othersDone"));
        }}
      />
      <div className="mt-2">
        {/* Like Update, it waits for the transfers by staying inert, keeping its pointer events so the caption can say why. */}
        <Button
          variant="destructive"
          aria-disabled={transfersBusy || undefined}
          disabled={loggingOutAsk}
          aria-busy={loggingOutAsk || undefined}
          caption={transfersBusy ? t("account.logOut.busy") : undefined}
          className={transfersBusy ? "opacity-40" : undefined}
          onClick={() => !transfersBusy && !loggingOutAsk && onLogOut()}
        >
          {loggingOutAsk ? t("account.logOut.checking") : t("account.logOut.button")}
        </Button>
      </div>
    </div>
  );
}

interface NoticeLineProps {
  notice: AccountNotice;
  /** True while a command from a row or a notice is being sent. */
  running: boolean;
  /** The props that make a button inert while the session has ended, or nothing. */
  waiting: { "aria-disabled": true | undefined; caption: string | undefined; className: string | undefined };
  onRun: (command: () => Promise<AccountState>) => Promise<void>;
}

/** One thing the account says about the storages, with the buttons that answer it: dismiss, save this Mac's copy again. */
function NoticeLine({ notice, running, waiting, onRun }: NoticeLineProps) {
  const { t } = useTranslation();

  return (
    <div className="flex flex-col gap-1.5 rounded-[10px] border bg-alt-row px-3 py-2">
      <p className="text-xs break-words">
        {notice.bucket && <span className="font-medium">{notice.bucket}: </span>}
        {t(`account.notices.${notice.kind}`)}
      </p>
      <div className="flex flex-wrap gap-2">
        {notice.canSaveAgain && (
          <Button
            size="sm"
            {...waiting}
            disabled={running}
            onClick={() => !waiting["aria-disabled"] && void onRun(() => accountApi.saveAgain(notice.id))}
          >
            {t("account.notices.saveAgain")}
          </Button>
        )}
        <Button
          variant="outline"
          size="sm"
          disabled={running}
          onClick={() => void onRun(() => accountApi.dismissNotice(notice.id))}
        >
          {t("account.notices.dismiss")}
        </Button>
      </div>
    </div>
  );
}
