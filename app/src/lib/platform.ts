import { platform } from "@tauri-apps/plugin-os";

/** Tells whether the window runs on macOS, where the traffic lights sit over the top bar. */
export function isMacOS(): boolean {
  try {
    return platform() === "macos";
  } catch {
    // Outside the Tauri shell (browser preview, tests) there is no OS plugin to ask.
    return false;
  }
}
