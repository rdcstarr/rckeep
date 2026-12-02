import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { StatusLine } from "@/components/account/StatusLine";
import WordsInput, { wordsProblem } from "@/components/account/WordsInput";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { MAX_TRIES, type OpenRequest } from "@/hooks/useApprovals";
import { accountApi } from "@/lib/accountApi";
import { accountErrorText, toAccountError } from "@/lib/accountErrors";
import { approvalView, FINAL_VIEWS, type ApprovalView, type Listed } from "@/lib/approvalView";
import { formatFinderDate } from "@/lib/format";

interface Props {
  /** The request this dialog was opened for, as last seen, and whether the service stopped listing it. */
  open: OpenRequest;
  /** Closes the dialog: the request is put off, and comes back only when another wrong try is counted while it is waiting. */
  onClose: () => void;
  /** Called just before a command of this Mac is sent and again when it is answered, so a reading of the list that started before is never applied. */
  onAnswered: () => void;
  /** Reads the list again at once, dropping any reading that started before. */
  onRefresh: () => void;
}

/** The line and its kind for each view that is not the words. */
const LINES: Partial<Record<ApprovalView, { key: string; kind: "busy" | "ok" | "note" }>> = {
  sent: { key: "sent", kind: "busy" },
  answered: { key: "answered", kind: "busy" },
  approved: { key: "approved", kind: "ok" },
  taken: { key: "taken", kind: "note" },
  failed: { key: "endedTries", kind: "note" },
  gone: { key: "gone", kind: "note" },
};

/**
 * A new Mac wants to sign in. What it shows comes from what the service lists for the request and from whether this Mac's own Approve was accepted,
 * through `approvalView`; the views that cannot change are kept once seen, and a command that fails concludes nothing.
 */
export default function ApprovalDialog({ open, onClose, onAnswered, onRefresh }: Props) {
  const { request, gone } = open;
  const { t, i18n } = useTranslation();
  const [words, setWords] = useState("");
  const [busy, setBusy] = useState(false);
  // The list the dialog had seen when this Mac's own Approve was pressed: while it is still the newest after the answer was accepted, the list may be older than the answer, so the request counts as sent; any later list decides alone.
  const [sentOn, setSentOn] = useState<OpenRequest | null>(null);
  // What is wrong with the words typed here, and the one line about the last command: both go when the owner types or the list changes.
  const [problem, setProblem] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // After a refused command nothing is concluded: this holds until a list read after the refusal replaces the one it was read from.
  const [held, setHeld] = useState<OpenRequest | null>(null);
  // The first final view seen, with whether it was this Mac's; a later reading never changes it.
  const final = useRef<ApprovalView | null>(null);
  // The newest list the dialog has seen, so a refusal holds from the moment it comes and only a list dispatched after it ends the hold.
  const newest = useRef(open);
  newest.current = open;

  const listed: Listed = gone ? "gone" : request.state;
  const listedView = approvalView(listed, request.answeredHere);
  const computed: ApprovalView = listedView === "words" && sentOn === open ? "sent" : listedView;
  const unread = held === open;
  // While a command of this dialog is in flight the listing says nothing about it yet: a final view is decided when the command settles.
  if (final.current === null && !unread && !busy && FINAL_VIEWS.includes(computed)) final.current = computed;
  const view: ApprovalView | "unread" = final.current ?? (busy ? "words" : unread ? "unread" : computed);

  useEffect(() => {
    setNotice(null);
    setProblem(null);
  }, [request.state, request.failedTries, gone]);

  // The words are secrets: they are cleared as soon as the dialog shows anything but the field.
  useEffect(() => {
    if (view !== "words") setWords("");
  }, [view]);

  /** Tells what a refusal means: nothing beyond a line or a neutral view, and the list is read again, the reading after it deciding. */
  function refused(failureOf: unknown) {
    const error = toAccountError(failureOf);
    if (error.code === "already_answered" || error.code === "approval_ended") setHeld(newest.current);
    else setNotice(error.code === "no_answer" ? t("account.approvalSheet.unconfirmed") : accountErrorText(t, error));
    if (error.code === "no_answer" || error.code === "already_answered" || error.code === "approval_ended") onRefresh();
  }

  /** Checks the words here, then hands the key over under them. */
  async function approve(event: React.FormEvent) {
    event.preventDefault();
    const local = wordsProblem(t, words, 6);
    if (local) {
      setProblem(local);
      return;
    }
    const pressedOn = newest.current;
    setBusy(true);
    setNotice(null);
    onAnswered();
    try {
      await accountApi.approve(request.id, words);
      onAnswered();
      // Whatever the view does next, the words are gone once they are accepted.
      setWords("");
      setSentOn(pressedOn);
    } catch (error) {
      refused(error);
    } finally {
      setBusy(false);
    }
  }

  /** Refuses the new Mac; nothing of the account reaches it. */
  async function deny() {
    setBusy(true);
    setNotice(null);
    onAnswered();
    try {
      await accountApi.deny(request.id);
      onAnswered();
      onClose();
    } catch (error) {
      refused(error);
    } finally {
      setBusy(false);
    }
  }

  const shown = view === "unread" ? { key: "unread", kind: "note" as const } : LINES[view];
  const askAboutLogOut = view === "answered" || view === "taken";

  return (
    <Dialog open onOpenChange={(next) => !next && onClose()}>
      <DialogContent onInteractOutside={(event) => event.preventDefault()}>
        <DialogHeader>
          <DialogTitle>{t("account.approvalSheet.title")}</DialogTitle>
          <DialogDescription>{t("account.approvalSheet.description")}</DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-0.5 rounded-[10px] border bg-alt-row px-3 py-2">
          <span className="font-medium break-words">
            {request.name === ""
              ? t("account.approvalSheet.nameHidden")
              : t("account.approvalSheet.name", { name: request.name })}
          </span>
          <span className="text-xs text-muted-foreground">{formatFinderDate(request.createdAt, t, i18n.language)}</span>
        </div>
        <form onSubmit={approve} className="grid gap-3">
          {view === "words" && (
            <WordsInput
              id="approval-words"
              label={t("account.approvalSheet.label")}
              value={words}
              onChange={(next) => {
                setWords(next);
                setProblem(null);
                setNotice(null);
              }}
              rows={2}
              placeholder={t("account.approvalSheet.placeholder")}
              problem={problem}
              autoFocus
            />
          )}
          {/* One region, there before its text changes and in both layouts, so an outcome is announced. */}
          <div role="status" className="flex flex-col gap-1">
            {shown ? (
              <>
                <StatusLine kind={shown.kind} silent>
                  {t(`account.approvalSheet.${shown.key}`)}
                </StatusLine>
                {askAboutLogOut && (
                  <StatusLine kind="note" silent>
                    {t("account.approvalSheet.notYou")}
                  </StatusLine>
                )}
              </>
            ) : (
              <>
                {request.mismatch && (
                  <StatusLine kind="error" silent>
                    {t("account.approvalSheet.mismatch", { count: Math.max(0, MAX_TRIES - request.failedTries) })}
                  </StatusLine>
                )}
                {notice && (
                  <StatusLine kind="error" silent>
                    {notice}
                  </StatusLine>
                )}
              </>
            )}
          </div>
          {view === "words" && <StatusLine kind="note">{t("account.approvalSheet.warning")}</StatusLine>}
          <DialogFooter className="items-center">
            {view === "words" ? (
              <>
                <Button
                  type="button"
                  variant="destructive"
                  className="mr-auto"
                  disabled={busy}
                  onClick={() => void deny()}
                >
                  {t("account.approvalSheet.deny")}
                </Button>
                <Button type="button" variant="outline" onClick={onClose}>
                  {t("account.approvalSheet.later")}
                </Button>
                <Button type="submit" disabled={words.trim() === "" || busy}>
                  {t("account.approvalSheet.approve")}
                </Button>
              </>
            ) : (
              <Button type="button" autoFocus onClick={onClose}>
                {t("common.close")}
              </Button>
            )}
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
