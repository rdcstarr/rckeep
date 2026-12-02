import { useCallback, useRef, useState } from "react";
import type { DropItem } from "@/lib/api";

/** A dropped item with the id of its own turn in the queue. */
export type QueuedItem = DropItem & { id: number };

/** The dropped items waiting for their upload dialog, one at a time, with the position in the current batch. */
export function useUploadQueue() {
  const [waiting, setWaiting] = useState<QueuedItem[]>([]);
  const [handled, setHandled] = useState(0);
  const lastId = useRef(0);

  // An item whose path is already waiting, or whose dialog is open (the first of `waiting`), is not queued again.
  const enqueue = useCallback((items: DropItem[]) => {
    const queued = items.map((item) => ({ ...item, id: ++lastId.current }));
    setWaiting((current) => {
      const next = [...current];
      for (const item of queued) {
        if (!next.some((waitingItem) => waitingItem.path === item.path)) next.push(item);
      }
      return next;
    });
  }, []);

  const finish = useCallback(() => {
    setWaiting((current) => current.slice(1));
    setHandled((count) => (waiting.length > 1 ? count + 1 : 0));
  }, [waiting.length]);

  return {
    current: waiting[0] ?? null,
    position: { current: handled + 1, total: handled + waiting.length },
    enqueue,
    finish,
  };
}
