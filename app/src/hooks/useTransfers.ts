import { useCallback, useEffect, useRef, useState } from "react";
import { isFinished, onTransferProgress, type TransferProgress } from "@/lib/api";
import { subscribe } from "@/lib/subscribe";

/** Keeps the latest progress of every transfer, calls `onStep` when one enters a new step, and lets the finished ones be cleared. */
export function useTransfers(onStep: (transfer: TransferProgress) => void) {
  const [transfers, setTransfers] = useState<TransferProgress[]>([]);
  const lastStep = useRef(new Map<string, string>());
  const onStepRef = useRef(onStep);
  onStepRef.current = onStep;

  useEffect(
    () =>
      subscribe(
        onTransferProgress((progress) => {
          setTransfers((current) =>
            current.some((transfer) => transfer.id === progress.id)
              ? current.map((transfer) => (transfer.id === progress.id ? progress : transfer))
              : [...current, progress],
          );
          if (lastStep.current.get(progress.id) !== progress.step) {
            lastStep.current.set(progress.id, progress.step);
            onStepRef.current(progress);
          }
        }),
      ),
    [],
  );

  const clearFinished = useCallback(() => {
    setTransfers((current) => current.filter((transfer) => !isFinished(transfer.step)));
  }, []);

  return { transfers, clearFinished };
}
