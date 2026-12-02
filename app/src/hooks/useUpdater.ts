import { useCallback, useEffect, useRef, useState } from "react";
import { updater, type PendingUpdate } from "@/lib/updater";

/** How long an install stays blocked after the backend refused its lock, before it can be tried again. */
export const LOCK_RETRY_MS = 15_000;

/** How often the app looks for a new release by itself. */
export const CHECK_EVERY_MS = 6 * 60 * 60 * 1000;

export type UpdateState =
  | { kind: "idle" }
  | { kind: "available" }
  | { kind: "downloading"; percent: number | null }
  | { kind: "installing" }
  | { kind: "failed"; reason: "unverified" | "other" };

/** What a check found. */
export type CheckOutcome = "available" | "upToDate" | "unreachable";

/** What the updater hook gives the screens. */
export interface UpdaterControls {
  /** The newer version that can be installed, or null. */
  version: string | null;
  state: UpdateState;
  /** What the latest check found, background or manual; null until the first one ends. */
  lastCheck: CheckOutcome | null;
  /** True while a transfer is queued or running, when installing must wait. */
  blocked: boolean;
  /** Looks for an update now and says what it found; background checks ignore the answer. */
  check: () => Promise<CheckOutcome>;
  /** Downloads, installs and restarts, unless a transfer is running. */
  install: () => Promise<void>;
}

/** Looks for a new release at launch and every six hours, silently, and installs it when asked and no transfer is running. */
export function useUpdater(blocked: boolean): UpdaterControls {
  const [version, setVersion] = useState<string | null>(null);
  const [state, setState] = useState<UpdateState>({ kind: "idle" });
  const [lastCheck, setLastCheck] = useState<CheckOutcome | null>(null);
  const pending = useRef<PendingUpdate | null>(null);
  const working = useRef(false);
  const [lockRefused, setLockRefused] = useState(false);

  // The backend refused the lock because of a transfer this window cannot see: wait for the next change of the
  // transfer state, or a short while, before offering the install again.
  useEffect(() => {
    if (!lockRefused) return;
    const timer = setTimeout(() => setLockRefused(false), LOCK_RETRY_MS);
    return () => clearTimeout(timer);
  }, [lockRefused]);
  useEffect(() => setLockRefused(false), [blocked]);

  const check = useCallback(async (): Promise<CheckOutcome> => {
    try {
      const found = await updater.check();
      if (!found) {
        setLastCheck("upToDate");
        return "upToDate";
      }
      setLastCheck("available");
      pending.current = found;
      setVersion(found.version);
      setState((current) => (current.kind === "downloading" || current.kind === "installing" ? current : { kind: "available" }));
      return "available";
    } catch {
      setLastCheck("unreachable");
      return "unreachable";
    }
  }, []);

  useEffect(() => {
    void check();
    const timer = setInterval(() => void check(), CHECK_EVERY_MS);
    return () => clearInterval(timer);
  }, [check]);

  const install = useCallback(async () => {
    const update = pending.current;
    if (!update || blocked || lockRefused || working.current) return;
    working.current = true;
    let locked = false;
    let total = 0;
    let done = 0;
    try {
      // The window's own `blocked` can be stale or blind: the backend is the one that knows what is running.
      if (!(await updater.beginUpdate())) {
        setLockRefused(true);
        return;
      }
      locked = true;
      setState({ kind: "downloading", percent: null });
      await update.downloadAndInstall((event) => {
        if (event.event === "Started") total = event.data.contentLength ?? 0;
        if (event.event === "Progress") {
          done += event.data.chunkLength;
          setState({ kind: "downloading", percent: total > 0 ? Math.min(100, Math.floor((done / total) * 100)) : null });
        }
        if (event.event === "Finished") setState({ kind: "installing" });
      });
      setState({ kind: "installing" });
      // The lock stays held: the restart ends the process, and nothing may start before then.
      await updater.relaunch();
    } catch (error) {
      if (locked) await updater.endUpdate().catch(() => {});
      setState({ kind: "failed", reason: /signature|verif/i.test(String(error)) ? "unverified" : "other" });
    } finally {
      working.current = false;
    }
  }, [blocked, lockRefused]);

  return { version, state, lastCheck, blocked: blocked || lockRefused, check, install };
}
