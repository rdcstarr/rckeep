import { useCallback, useEffect, useRef, useState } from "react";
import { accountApi, type AccountState } from "@/lib/accountApi";

/** How long the service is waited for before the alert opens with what is known. */
export const ASK_LIMIT_MS = 5_000;

/**
 * Asking to log out: the service is asked first, so the alert names whatever will stay, and opens with what is known when it cannot answer in time.
 * `asking` is true meanwhile, for the button to say so; `account` is what the alert should use. `close` shuts the alert and drops a question that is still being asked (so does unmounting).
 */
export function useLogOutAsk(known: AccountState | null | undefined) {
  const [open, setOpen] = useState(false);
  const [asking, setAsking] = useState(false);
  const [fresh, setFresh] = useState<AccountState | null>(null);
  // Counts the questions: closing the screen or leaving it makes the answer of an earlier one stale.
  const run = useRef(0);

  const ask = useCallback(async () => {
    const mine = ++run.current;
    setAsking(true);
    let timer: ReturnType<typeof setTimeout> | undefined;
    let answer: AccountState | null = null;
    try {
      answer = await Promise.race([
        accountApi.sync(),
        new Promise<null>((resolve) => (timer = setTimeout(() => resolve(null), ASK_LIMIT_MS))),
      ]);
    } catch {
      // Offline, or the session ended: the alert says what is known.
    } finally {
      clearTimeout(timer);
    }
    if (mine !== run.current) return;
    setFresh(answer);
    setAsking(false);
    setOpen(true);
  }, []);

  /** Shuts the alert and drops a question that is still being asked. */
  const close = useCallback(() => {
    run.current += 1;
    setAsking(false);
    setOpen(false);
    setFresh(null);
  }, []);

  useEffect(
    () => () => {
      run.current += 1;
    },
    [],
  );

  return { open, asking, ask, close, account: fresh ?? known };
}
