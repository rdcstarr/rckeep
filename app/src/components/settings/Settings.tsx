import { useEffect, useRef, useState, type ReactNode } from "react";
import { CircleUserRound, HardDrive, AppWindow } from "lucide-react";
import { useTranslation } from "react-i18next";
import { SymbolIcon } from "@/components/NativeIcons";
import AccountPage from "@/components/settings/AccountPage";
import StoragePage from "@/components/settings/StoragePage";
import LoginRow from "@/components/settings/LoginRow";
import UpdateRow from "@/components/settings/UpdateRow";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { useLogOutAsk } from "@/hooks/useLogOutAsk";
import { useWindowFocus } from "@/hooks/useWindowFocus";
import LegalLine from "@/components/account/LegalLine";
import LogOutAlert, { type LoggedOut } from "@/components/account/LogOutAlert";
import type { SignInPurpose } from "@/components/account/SignInScreen";
import type { UpdaterControls } from "@/hooks/useUpdater";
import type { AccountState } from "@/lib/accountApi";
import { api, type Stage } from "@/lib/api";
import { cn } from "@/lib/utils";

type Page = "account" | "storage" | "app";

/** The sidebar entries in order: the page's key in the locale files and its SF Symbol with the lucide icon that stands in elsewhere. */
const PAGES: { page: Page; symbol: string; fallback: ReactNode }[] = [
  { page: "account", symbol: "person.crop.circle", fallback: <CircleUserRound /> },
  { page: "storage", symbol: "externaldrive", fallback: <HardDrive /> },
  { page: "app", symbol: "macwindow", fallback: <AppWindow /> },
];

interface Props {
  updater: UpdaterControls;
  /** True while a transfer is queued or running: logging out must wait. */
  transfersBusy: boolean;
  open: boolean;
  onClose: () => void;
  onConnected: (stage: Stage) => void;
  /** The account as this Mac knows it; null until the first answer. */
  account: AccountState | null;
  onAccount: (account: AccountState) => void;
  /** Opens the sign-in screen over the library for this purpose. */
  onSignIn: (purpose: SignInPurpose) => void;
  /** Called once this Mac has logged out of the account. */
  onLoggedOut: (result: LoggedOut) => void;
}

/** The settings window of an account: a sidebar with the Account, Storage and App pages, opening on Account, and nothing at all while there is no account. */
export default function Settings({
  updater,
  transfersBusy,
  open,
  onClose,
  onConnected,
  account,
  onAccount,
  onSignIn,
  onLoggedOut,
}: Props) {
  const { t } = useTranslation();
  const windowFocused = useWindowFocus();
  const logOut = useLogOutAsk(account);
  const signedIn = account?.signedIn;
  const [page, setPage] = useState<Page>("account");
  // True while the log out command is in flight: its reply decides then, and the account turning signed out under it is not a reason to act.
  const [logOutRunning, setLogOutRunning] = useState(false);
  // Settings is shown only inside an account.
  const shown = open && signedIn === true;
  // Whether the window is on screen now, for a reply that comes after it was closed.
  const shownNow = useRef(shown);
  shownNow.current = shown;
  // What to do once this dialog has finished closing: another screen opens only then, so it can take the focus the dialog's trap would keep.
  const afterClose = useRef<(() => void) | null>(null);

  // A question about logging out that is still being asked goes with the dialog, and the next opening starts on Account.
  useEffect(() => {
    if (open) return;
    logOut.close();
    setPage("account");
  }, [open, logOut.close]);

  // An account that ended while Settings was open must not bring it back when the Mac signs in again.
  useEffect(() => {
    if (open && signedIn === false && !logOutRunning) onClose();
  }, [open, signedIn, logOutRunning, onClose]);

  // The Mac was logged out while the question was open and the command has settled with an error: the question closes and where the app stands is read again.
  const questioning = logOut.open || logOut.asking;
  const alertAccount = logOut.account ?? account;
  useEffect(() => {
    if (signedIn !== false || !questioning || logOutRunning) return;
    logOut.close();
    api.stage().then(onConnected).catch(() => {});
  }, [signedIn, questioning, logOutRunning, logOut.close, onConnected]);

  return (
    <Dialog open={shown} onOpenChange={(next) => !next && onClose()}>
      <DialogContent
        className="flex h-[min(520px,calc(100%-2rem))] w-[720px] gap-0 overflow-hidden p-0"
        onCloseAutoFocus={(event) => {
          const run = afterClose.current;
          afterClose.current = null;
          if (!run) return;
          event.preventDefault();
          run();
        }}
      >
        <DialogTitle className="sr-only">{t("settings.title")}</DialogTitle>
        <DialogDescription className="sr-only">{t("settings.description")}</DialogDescription>
        <Tabs
          value={page}
          onValueChange={(next) => setPage(next as Page)}
          orientation="vertical"
          className="flex min-h-0 min-w-0 flex-1"
        >
          <TabsList
            aria-label={t("settings.title")}
            className="flex w-[200px] shrink-0 flex-col gap-0.5 border-r bg-alt-row p-3"
          >
            {PAGES.map(({ page: entry, symbol, fallback }) => (
              <TabsTrigger
                key={entry}
                value={entry}
                className={cn(
                  "flex h-7 items-center gap-2 rounded-[5px] px-2 text-left text-sm [&_svg]:size-4",
                  windowFocused
                    ? "data-[state=active]:bg-selection data-[state=active]:text-white"
                    : "data-[state=active]:bg-selected-inactive",
                )}
              >
                <SymbolIcon name={symbol} fallback={fallback} />
                {t(`settings.pages.${entry}`)}
              </TabsTrigger>
            ))}
          </TabsList>
          <div className="flex min-h-0 min-w-0 flex-1 flex-col">
            <h2 className="px-5 pt-5 pb-3 text-sm font-bold">{t(`settings.pages.${page}`)}</h2>
            <div className="min-h-0 flex-1 overflow-y-auto px-5 pb-4">
              <TabsContent value="account">
                {account && (
                  <AccountPage
                    account={account}
                    transfersBusy={transfersBusy}
                    loggingOutAsk={logOut.asking}
                    onAccount={onAccount}
                    onLogOut={() => void logOut.ask()}
                    onSignIn={(purpose) => {
                      afterClose.current = () => onSignIn(purpose);
                      onClose();
                    }}
                  />
                )}
              </TabsContent>
              <TabsContent value="storage">
                <StoragePage transfersBusy={transfersBusy} onConnected={onConnected} />
              </TabsContent>
              <TabsContent value="app">
                <UpdateRow updater={updater} />
                <LoginRow />
                {account && <LegalLine account={account} className="mt-3" />}
              </TabsContent>
            </div>
            <div className="flex justify-end border-t px-5 py-3">
              <Button variant="outline" onClick={onClose}>{t("common.close")}</Button>
            </div>
          </div>
        </Tabs>
      </DialogContent>
      {alertAccount && (signedIn || logOut.open) && (
        <LogOutAlert
          open={logOut.open}
          account={alertAccount}
          onWorkingChange={setLogOutRunning}
          onClose={(result) => {
            logOut.close();
            if (!result) return;
            // With Settings closed there is nothing to wait for.
            if (!shownNow.current) return onLoggedOut(result);
            afterClose.current = () => onLoggedOut(result);
            onClose();
          }}
        />
      )}
    </Dialog>
  );
}
