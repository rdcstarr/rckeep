import { useEffect, useRef } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { subscribe } from "@/lib/subscribe";

/** How often a visible window refreshes its list by itself. */
export const REFRESH_EVERY_MS = 30_000;

/** Two refreshes closer than this are one: a focus event and a tick that land together must not both reach the storage. */
export const REFRESH_MIN_GAP_MS = 2_000;

/**
 * Tells whether the window can be seen. The page's own visibility is checked first; the Tauri window is asked too,
 * because a window hidden to the menu bar or minimised is not always reported as hidden by the webview.
 */
export async function windowShown(): Promise<boolean> {
  if (document.visibilityState !== "visible") return false;
  try {
    const window = getCurrentWindow();
    const [visible, minimized] = await Promise.all([window.isVisible(), window.isMinimized()]);
    return visible && !minimized;
  } catch {
    // Outside the Tauri shell (browser preview, tests) the page's visibility is all there is.
    return true;
  }
}

/**
 * Calls `refresh` every 30 seconds while the window is visible, and at once when it comes back to the front (the page
 * becoming visible, the window gaining focus, Tauri's focus event). It never refreshes a hidden window, never while
 * `canRun` says something else owns the screen, and never twice within two seconds or while one is still running.
 */
export function useListRefresh(refresh: () => Promise<void>, enabled: boolean, canRun: () => boolean): void {
  const latest = useRef({ refresh, canRun });
  latest.current = { refresh, canRun };

  useEffect(() => {
    if (!enabled) return;
    let running = false;
    let last = -Infinity;
    let stopped = false;

    /** One refresh, if the window is shown, nothing blocks it, and none ran a moment ago. */
    async function run() {
      if (running || stopped || Date.now() - last < REFRESH_MIN_GAP_MS) return;
      running = true;
      try {
        if (!latest.current.canRun() || !(await windowShown())) return;
        last = Date.now();
        await latest.current.refresh();
      } finally {
        running = false;
      }
    }

    const timer = setInterval(() => void run(), REFRESH_EVERY_MS);
    const onVisible = () => document.visibilityState === "visible" && void run();
    document.addEventListener("visibilitychange", onVisible);
    window.addEventListener("focus", onVisible);

    let unlisten = () => {};
    try {
      unlisten = subscribe(getCurrentWindow().onFocusChanged(({ payload: focused }) => focused && void run()));
    } catch {
      // Outside the Tauri shell there is no window to listen to.
    }

    return () => {
      stopped = true;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener("focus", onVisible);
      unlisten();
    };
  }, [enabled]);
}
