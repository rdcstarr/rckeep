import { useEffect, useState } from "react";

/** The whole seconds left until `deadline` (a `Date.now()` value). */
function secondsLeft(deadline: number): number {
  return Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
}

/** Counts down to `deadline`, re-rendering once a second until it is reached. */
export function useCountdown(deadline: number): number {
  const [, tick] = useState(0);

  useEffect(() => {
    const timer = setInterval(() => {
      tick((count) => count + 1);
      if (secondsLeft(deadline) === 0) clearInterval(timer);
    }, 1000);
    return () => clearInterval(timer);
  }, [deadline]);

  return secondsLeft(deadline);
}
