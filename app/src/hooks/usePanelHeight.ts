import { useEffect, type RefObject } from "react";
import { LogicalSize } from "@tauri-apps/api/dpi";
import { getCurrentWindow } from "@tauri-apps/api/window";

/** The panel's width, as the window is created. */
export const PANEL_WIDTH = 320;

/** The tallest the panel grows; what does not fit scrolls inside it. */
export const PANEL_MAX_HEIGHT = 480;

/** Keeps the panel's window as tall as the content of `surface`, up to the maximum. */
export function usePanelHeight(surface: RefObject<HTMLElement | null>): void {
  useEffect(() => {
    const element = surface.current;
    if (!element) return;
    let last = 0;
    const fit = () => {
      const height = Math.min(Math.ceil(element.offsetHeight), PANEL_MAX_HEIGHT);
      if (height === 0 || height === last) return;
      last = height;
      try {
        void getCurrentWindow().setSize(new LogicalSize(PANEL_WIDTH, height)).catch(() => {});
      } catch {
        // Outside the Tauri shell there is no window to resize.
      }
    };
    const observer = new ResizeObserver(fit);
    observer.observe(element);
    fit();
    return () => observer.disconnect();
  }, [surface]);
}
