/**
 * Turns the promise of an event listener into the call that stops it, also when that call comes before the listener
 * has attached; a listener that cannot attach (outside the Tauri shell) is left alone.
 */
export function subscribe(attach: Promise<() => void>): () => void {
  let stopped = false;
  let unlisten: (() => void) | undefined;
  attach.then((stop) => (stopped ? stop() : (unlisten = stop))).catch(() => {});
  return () => {
    stopped = true;
    unlisten?.();
  };
}
