import { useEffect, useState } from "react";
import { api, onQuitting, type Quitting } from "@/lib/api";
import { subscribe } from "@/lib/subscribe";

/** What the app is doing about a confirmed Quit, read on mount and kept current by the event; null while it is not quitting. */
export function useQuitting(): Quitting | null {
  const [quitting, setQuitting] = useState<Quitting | null>(null);

  useEffect(() => {
    let stopped = false;
    const unlisten = subscribe(onQuitting(setQuitting));
    // An event that arrived first is newer than this reading.
    api
      .quitting()
      .then((state) => !stopped && setQuitting((current) => current ?? state))
      .catch(() => {});
    return () => {
      stopped = true;
      unlisten();
    };
  }, []);

  return quitting;
}
