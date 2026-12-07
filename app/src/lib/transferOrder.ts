import { isFinished, type TransferProgress } from "@/lib/api";

/** Orders two transfers by when they finished, newest first, the higher `seq` breaking a tie. */
export function finishedAfter(a: TransferProgress, b: TransferProgress): number {
  return (b.finishedAt ?? 0) - (a.finishedAt ?? 0) || b.seq - a.seq;
}

/** Where a transfer sits in the panel's list: running first, then waiting, then finished. */
function band(transfer: TransferProgress): number {
  if (isFinished(transfer.step)) return 2;
  return transfer.step === "queued" ? 1 : 0;
}

/** Puts the transfers in the panel's order: running, waiting, then finished with the latest first; the others keep their order. */
export function orderTransfers(transfers: TransferProgress[]): TransferProgress[] {
  return [...transfers].sort((a, b) => band(a) - band(b) || (band(a) === 2 ? finishedAfter(a, b) : 0));
}
