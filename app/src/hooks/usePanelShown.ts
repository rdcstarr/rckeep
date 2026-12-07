import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { windowShown } from "@/hooks/useListRefresh";
import { subscribe } from "@/lib/subscribe";

/** Tells whether the panel is shown (it has the focus) and counts how many times it was opened, so a screen can read what it needs once per opening. */
export function usePanelShown(): { shown: boolean; opened: number } {
  const [state, setState] = useState({ shown: false, opened: 0 });

  useEffect(() => {
    let stopped = false;
    const open = () => setState((current) => (current.shown ? current : { shown: true, opened: current.opened + 1 }));

    // A panel already on screen when this mounts (the browser preview, a reload) has had its focus event.
    void windowShown().then((visible) => visible && !stopped && open());
    let unlisten = () => {};
    try {
      unlisten = subscribe(
        getCurrentWindow().onFocusChanged(({ payload: focused }) => (focused ? open() : setState((current) => ({ ...current, shown: false })))),
      );
    } catch {
      // Outside the Tauri shell there is no window to listen to.
    }

    return () => {
      stopped = true;
      unlisten();
    };
  }, []);

  return state;
}
