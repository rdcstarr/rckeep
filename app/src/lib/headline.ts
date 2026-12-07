import { isFinished, type Quitting, type TransferProgress } from "@/lib/api";
import type { ApprovalRequest } from "@/lib/accountApi";
import type { Listing } from "@/hooks/useArchiveListing";
import { finishedAfter } from "@/lib/transferOrder";

/** What the menu bar panel says first, one case per rank, carrying only what its view needs. */
export type Headline =
  | { kind: "cleaning" }
  | { kind: "finishingRename" }
  | { kind: "approval"; request: ApprovalRequest }
  | { kind: "failed"; count: number; failedKind: "upload" | "download" | "transfer"; originalUntouched: boolean }
  | { kind: "unreachable" }
  | { kind: "running"; transfer: TransferProgress; others: number; othersWaiting: boolean }
  | { kind: "finished"; transfer: TransferProgress; more: number }
  | { kind: "noArchives" }
  | { kind: "idle" };

/** What the panel is told: the quitting state, the approval requests, the transfers and the archive listing. */
export interface HeadlineState {
  quitting: Quitting | null;
  approvals: ApprovalRequest[];
  transfers: TransferProgress[];
  listing: Listing;
}

/** The one headline of the panel: the first rank that is true wins, and what ranks lower stays in the rows below. */
export function headline({ quitting, approvals, transfers, listing }: HeadlineState): Headline {
  if (quitting) return { kind: quitting };

  const waiting = approvals
    .filter((request) => request.state === "waiting")
    .sort((a, b) => Date.parse(b.createdAt) - Date.parse(a.createdAt));
  if (waiting.length > 0) return { kind: "approval", request: waiting[0] };

  const failed = transfers.filter((transfer) => transfer.step === "failed");
  if (failed.length > 0) {
    const first = failed[0].kind;
    return {
      kind: "failed",
      count: failed.length,
      failedKind: first === "upload" || first === "download" ? first : "transfer",
      originalUntouched: failed.some((transfer) => transfer.kind === "upload"),
    };
  }

  const unfinished = transfers.filter((transfer) => !isFinished(transfer.step));
  if (listing.kind === "unreachable" && unfinished.length === 0) return { kind: "unreachable" };

  if (unfinished.length > 0) {
    const lead = unfinished.find((transfer) => transfer.step !== "queued") ?? unfinished[0];
    const others = unfinished.filter((transfer) => transfer !== lead);
    return { kind: "running", transfer: lead, others: others.length, othersWaiting: others.every((transfer) => transfer.step === "queued") };
  }

  const done = transfers.filter((transfer) => transfer.step === "done").sort(finishedAfter);
  if (done.length > 0) return { kind: "finished", transfer: done[0], more: done.length - 1 };

  if (listing.kind === "ready" && listing.archives.length === 0) return { kind: "noArchives" };
  return { kind: "idle" };
}
