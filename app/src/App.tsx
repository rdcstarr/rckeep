import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import ConnectScreen from "@/components/ConnectScreen";
import CreateScreen from "@/components/CreateScreen";
import JoinScreen from "@/components/JoinScreen";
import Library from "@/components/Library";
import Screen from "@/components/Screen";
import Settings from "@/components/settings/Settings";
import TopBar from "@/components/TopBar";
import UpdateButton from "@/components/UpdateButton";
import ApprovalDialog from "@/components/account/ApprovalDialog";
import type { LoggedOut } from "@/components/account/LogOutAlert";
import SignInScreen, { type SignInPurpose } from "@/components/account/SignInScreen";
import { StatusLine } from "@/components/account/StatusLine";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { useAccount } from "@/hooks/useAccount";
import { useApprovals } from "@/hooks/useApprovals";
import { useUpdater } from "@/hooks/useUpdater";
import { accountApi } from "@/lib/accountApi";
import { api, type SavedConnection, type Stage } from "@/lib/api";

/** Tells storages apart: the address and the bucket are what the library opens. */
function storageKey(connection: SavedConnection | null): string {
  return connection ? `${connection.address}|${connection.bucket}` : "";
}

/** The window content: the screen for where this Mac stands, under the draggable top bar. */
export default function App() {
  const { t } = useTranslation();
  const [stage, setStage] = useState<Stage | "loading" | "failed">("loading");
  const [account, setAccount] = useAccount();
  const [settingsOpen, setSettingsOpen] = useState(false);
  // The sign-in screen laid over the library of a Mac that already has a storage, with what it is for.
  const [signIn, setSignIn] = useState<SignInPurpose | null>(null);
  // The service could not be told of the last logout, so its session is still alive until another Mac ends it.
  const [sessionNote, setSessionNote] = useState(false);
  // Library reports whether a transfer is queued or running, so an update never interrupts one.
  const [transfersBusy, setTransfersBusy] = useState(false);
  const updater = useUpdater(transfersBusy);
  const approvals = useApprovals(account?.signedIn === true && !account.signInAgain);
  // The sign-in screen of a Mac with nothing saved stays until it hands over by itself, even when the account turns signed in under it.
  const [flowOpen, setFlowOpen] = useState(false);
  // The storage the library opened, so that an account step that leaves it as it was does not reload the library and forget its transfers.
  const opened = useRef<string | null>(null);
  // Bumped when the connection changes, so the library reloads from the new bucket.
  const [connection, setConnection] = useState(0);
  // The backend found the words saved on this Mac not to open the bucket's archive: the join screen says so.
  const [wrongWords, setWrongWords] = useState(false);
  // The join or create screen says whether the account may take the window elsewhere: not during its request.
  const [followable, setFollowable] = useState(false);
  // The owner is leaving through Log out: the account must not take the screen away under its question.
  const [leaving, setLeaving] = useState(false);
  const signInRef = useRef(signIn);
  signInRef.current = signIn;
  const onWrongWords = useCallback(() => {
    // Under the sign-in screen nothing the library reads may change where the app stands; the next reading says it again.
    if (signInRef.current !== null) return;
    setWrongWords(true);
    setStage("join");
  }, []);

  const start = useCallback(() => {
    setStage("loading");
    // The state is taken as soon as it is there: the stage may wait for the bucket, and what the account says meanwhile is newer.
    Promise.all([api.stage(), accountApi.state().then(setAccount)])
      .then(([next]) => setStage(next))
      .catch(() => setStage("failed"));
  }, [setAccount]);

  useEffect(start, [start]);

  useEffect(() => {
    if (stage !== "ready" && stage !== "join") setSignIn(null);
    if (stage !== "ready") return;
    api
      .savedConnection()
      .then((saved) => (opened.current = storageKey(saved)))
      .catch(() => {});
  }, [stage, connection]);

  useEffect(() => {
    if (stage === "connect" && account && !account.signedIn) setFlowOpen(true);
  }, [stage, account]);

  // A service that refuses this version has something to say about updating: look for the release that fixes it.
  const lookForUpdate = useCallback(() => void updater.check(), [updater.check]);
  useEffect(() => {
    if (account?.upgradeRequired) lookForUpdate();
  }, [account?.upgradeRequired, lookForUpdate]);

  /** Goes where an account step led: the library reloads when the storage it opens changed, and the account is read again. */
  const afterAccount = useCallback(
    (next: Stage) => {
      setSignIn(null);
      setFlowOpen(false);
      setSessionNote(false);
      if (stage === "ready" && next === "ready") {
        api
          .savedConnection()
          .then((saved) => {
            if (storageKey(saved) !== opened.current) setConnection((count) => count + 1);
          })
          .catch(() => setConnection((count) => count + 1));
      } else {
        setConnection((count) => count + 1);
      }
      setStage(next);
      accountApi
        .state()
        .then(setAccount)
        .catch(() => {});
    },
    [setAccount, stage],
  );

  /** Forgets this Mac's account: the library, its archive and the form start over at the stage the backend names. */
  const afterLogOut = useCallback(
    (result: LoggedOut) => {
      setSettingsOpen(false);
      setConnection((count) => count + 1);
      setWrongWords(false);
      setTransfersBusy(false);
      setSessionNote(!result.sessionEnded);
      setFlowOpen(false);
      setStage(result.stage);
      accountApi
        .state()
        .then(setAccount)
        .catch(() => {});
    },
    [setAccount],
  );

  // On Add storage, Join and a failed Create the owner is waiting for the account's storage or words as much as for his own: when the account changes, where the app stands is read again.
  useEffect(() => {
    const setup = stage === "join" || stage === "create";
    // A setup screen is left alone while its request runs, and while the sign-in screen is over it.
    const follows = !leaving && (stage === "connect" ? !flowOpen : setup && followable && signIn === null);
    if (!follows || !account?.signedIn) return;
    let stale = false;
    api
      .stage()
      .then((next) => !stale && next !== stage && afterAccount(next))
      .catch(() => {});
    return () => {
      stale = true;
    };
  }, [stage, account, flowOpen, followable, signIn, leaving, afterAccount]);

  const leave = { onLoggedOut: afterLogOut, onLeaving: setLeaving };

  return (
    <div className="flex h-screen flex-col overflow-hidden">
      {stage !== "ready" && (
        <TopBar title={t("app.name")}>
          <UpdateButton updater={updater} />
        </TopBar>
      )}
      {stage === "loading" && (
        <Screen>
          <p role="status" className="flex items-center justify-center gap-2 text-sm text-muted-foreground">
            <Spinner className="size-3.5" />
            {t("stage.loading")}
          </p>
        </Screen>
      )}
      {stage === "failed" && (
        <Screen>
          <p role="alert" className="text-center text-sm">
            {t("stage.failed")}
          </p>
          <Button variant="outline" className="self-center" onClick={start}>
            {t("common.retry")}
          </Button>
        </Screen>
      )}
      {stage === "connect" &&
        account &&
        (account.signedIn && !flowOpen ? (
          <ConnectScreen {...leave} account={account} onConnected={afterAccount} />
        ) : (
          <SignInScreen
            account={account}
            onAccount={setAccount}
            hasStorage={false}
            onStage={afterAccount}
            onUpgradeRequired={lookForUpdate}
            banner={sessionNote && <StatusLine kind="note">{t("account.logOut.notEnded")}</StatusLine>}
          />
        ))}
      {stage === "create" && account && <CreateScreen {...leave} account={account} onFollowable={setFollowable} onDone={() => setStage("ready")} />}
      {stage === "join" && account && (
        <div className="contents" inert={signIn !== null}>
          <JoinScreen
            wrongWords={wrongWords}
            {...leave}
            account={account}
            onFollowable={setFollowable}
            onSignInAgain={() => setSignIn("signInAgain")}
            onStage={afterAccount}
            onDone={() => {
              setWrongWords(false);
              setConnection((count) => count + 1);
              setStage("ready");
            }}
          />
        </div>
      )}
      {stage === "ready" && (
        // Under the sign-in screen the library stays mounted, so the transfers it follows are not lost, but nothing in it can be reached.
        <div className="contents" inert={signIn !== null}>
          <Library
            key={connection}
            updater={updater}
            onBusyChange={setTransfersBusy}
            onWrongWords={onWrongWords}
            onSettings={() => setSettingsOpen(true)}
            covered={signIn !== null}
          />
        </div>
      )}
      {(stage === "ready" || stage === "join") && signIn !== null && account && (
        <div className="fixed inset-0 z-40 flex flex-col bg-background">
          <TopBar title={t("app.name")}>
            <UpdateButton updater={updater} />
          </TopBar>
          <SignInScreen
            account={account}
            onAccount={setAccount}
            purpose={signIn}
            hasStorage
            onStage={afterAccount}
            onCancel={() => setSignIn(null)}
            onUpgradeRequired={lookForUpdate}
          />
        </div>
      )}
      <Settings
        open={settingsOpen}
        updater={updater}
        transfersBusy={transfersBusy}
        account={account}
        onAccount={setAccount}
        onSignIn={setSignIn}
        onLoggedOut={afterLogOut}
        onClose={() => setSettingsOpen(false)}
        onConnected={(next) => {
          setSettingsOpen(false);
          setConnection((count) => count + 1);
          setWrongWords(false);
          setStage(next);
        }}
      />
      {approvals.open && (
        <ApprovalDialog
          key={approvals.open.request.id}
          open={approvals.open}
          onClose={approvals.close}
          onAnswered={approvals.answered}
          onRefresh={approvals.refresh}
        />
      )}
    </div>
  );
}
