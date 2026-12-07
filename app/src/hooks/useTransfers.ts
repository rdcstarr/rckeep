import { useCallback, useEffect, useRef, useState } from "react";
import { api, isFinished, onTransferProgress, onTransfersCleared, type TransferProgress } from "@/lib/api";
import { subscribe } from "@/lib/subscribe";

/** How many finished transfers the list keeps, the backend's number too, so every screen shows the same list. */
export const KEPT_FINISHED = 20;

/** Tells whether a progress was cleared already: it is finished and its `seq` is not above the last clear's. */
function isCleared(progress: TransferProgress, clearedSeq: number): boolean {
  return isFinished(progress.step) && progress.seq <= clearedSeq;
}

/** Keeps the 20 most recently finished transfers and every unfinished one, in their order. */
function trimFinished(list: TransferProgress[]): TransferProgress[] {
  const kept = new Set(
    list
      .filter((transfer) => isFinished(transfer.step))
      .sort((a, b) => (b.finishedAt ?? 0) - (a.finishedAt ?? 0) || b.seq - a.seq)
      .slice(0, KEPT_FINISHED),
  );
  return list.filter((transfer) => !isFinished(transfer.step) || kept.has(transfer));
}

/** Puts a progress in the list when it is newer than the copy held (a new id goes last); returns null when nothing changes. */
function merge(list: TransferProgress[], progress: TransferProgress, clearedSeq: number): TransferProgress[] | null {
  if (isCleared(progress, clearedSeq)) return null;
  const held = list.find((transfer) => transfer.id === progress.id);
  if (!held) return trimFinished([...list, progress]);
  if (progress.seq <= held.seq) return null;
  return trimFinished(list.map((transfer) => (transfer === held ? progress : transfer)));
}

/**
 * The transfers of this launch for a screen: the backend's snapshot kept current by the progress events, newest `seq`
 * per transfer winning, with `onStep` called when a transfer enters a new step after the screen opened.
 */
export function useTransfers(onStep: (transfer: TransferProgress) => void) {
  const [transfers, setTransfers] = useState<TransferProgress[]>([]);
  const list = useRef<TransferProgress[]>([]);
  const clearedSeq = useRef(0);
  const lastStep = useRef(new Map<string, string>());
  const onStepRef = useRef(onStep);
  onStepRef.current = onStep;

  useEffect(() => {
    let alive = true;
    const show = (next: TransferProgress[]) => {
      list.current = next;
      setTransfers(next);
    };

    const progressReady = onTransferProgress((progress) => {
      const next = merge(list.current, progress, clearedSeq.current);
      if (!next) return;
      show(next);
      if (lastStep.current.get(progress.id) !== progress.step) {
        lastStep.current.set(progress.id, progress.step);
        onStepRef.current(progress);
      }
    });
    const clearedReady = onTransfersCleared(({ seq }) => {
      clearedSeq.current = Math.max(clearedSeq.current, seq);
      show(list.current.filter((transfer) => !isCleared(transfer, clearedSeq.current)));
    });

    // The snapshot is read once both listeners are attached, so nothing that happens meanwhile is lost; whichever
    // copy of a transfer is newer wins, and a step seen only in the snapshot is recorded without being announced.
    void Promise.all([progressReady, clearedReady])
      .then(() => api.transfers())
      .then((snapshot) => {
        if (!alive) return;
        let next = list.current;
        for (const progress of snapshot) {
          const merged = merge(next, progress, clearedSeq.current);
          if (!merged) continue;
          next = merged;
          lastStep.current.set(progress.id, progress.step);
        }
        if (next !== list.current) show(next);
      })
      .catch(() => {});

    const stopProgress = subscribe(progressReady);
    const stopCleared = subscribe(clearedReady);
    return () => {
      alive = false;
      stopProgress();
      stopCleared();
    };
  }, []);

  const clearFinished = useCallback(() => {
    void api.clearFinishedTransfers().catch(() => {});
  }, []);

  return { transfers, clearFinished };
}
