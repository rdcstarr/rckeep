import { useEffect, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { subscribe } from "@/lib/subscribe";

/** Follows Finder drags over the window: returns whether one is hovering, and hands the dropped paths to `onDrop`. */
export function useFileDrop(onDrop: (paths: string[]) => void): boolean {
  const [dragging, setDragging] = useState(false);
  const onDropRef = useRef(onDrop);
  onDropRef.current = onDrop;

  useEffect(() => {
    let unlisten = () => {};

    try {
      unlisten = subscribe(
        getCurrentWebview().onDragDropEvent((event) => {
          const payload = event.payload;
          if (payload.type === "enter") setDragging(true);
          if (payload.type === "leave") setDragging(false);
          if (payload.type === "drop") {
            setDragging(false);
            if (payload.paths.length > 0) onDropRef.current(payload.paths);
          }
        }),
      );
    } catch {
      // Outside the Tauri shell there is no webview to listen to.
    }

    return unlisten;
  }, []);

  return dragging;
}
