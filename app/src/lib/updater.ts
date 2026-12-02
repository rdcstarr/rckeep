import { getVersion } from "@tauri-apps/api/app";
import { relaunch } from "@tauri-apps/plugin-process";
import { check } from "@tauri-apps/plugin-updater";
import { updateLockApi } from "@/lib/api";

/** A step of an update download, as the updater plugin reports it. */
export type UpdateEvent =
  | { event: "Started"; data: { contentLength?: number } }
  | { event: "Progress"; data: { chunkLength: number } }
  | { event: "Finished" };

/** A newer release found by a check. */
export interface PendingUpdate {
  version: string;
  /** Downloads the release, verifies its signature against the key built into the app and installs it. */
  downloadAndInstall: (onEvent: (event: UpdateEvent) => void) => Promise<void>;
}

/** What the app needs from the updater, so tests and the browser preview can stand in for Tauri. */
export interface UpdaterBackend {
  /** Looks for a newer release; null when this one is the latest. Rejects when the server cannot be reached. */
  check: () => Promise<PendingUpdate | null>;
  /** Restarts the app into the freshly installed version. */
  relaunch: () => Promise<void>;
  /** The installed version. */
  version: () => Promise<string>;
  /** Takes the backend's update lock unless a transfer is queued or running; resolves to whether it was taken. */
  beginUpdate: () => Promise<boolean>;
  /** Releases the update lock after a failed install. */
  endUpdate: () => Promise<void>;
}

const tauriUpdater: UpdaterBackend = {
  check: () => check(),
  relaunch: () => relaunch(),
  version: () => getVersion(),
  beginUpdate: () => updateLockApi.beginUpdate(),
  endUpdate: () => updateLockApi.endUpdate(),
};

let backend: UpdaterBackend = tauriUpdater;

/** Swaps the updater for a fake one (tests, browser preview). */
export function setUpdater(replacement: UpdaterBackend): void {
  backend = replacement;
}

/** The updater the app uses: Tauri's plugins unless a fake was set. */
export const updater: UpdaterBackend = {
  check: () => backend.check(),
  relaunch: () => backend.relaunch(),
  version: () => backend.version(),
  beginUpdate: () => backend.beginUpdate(),
  endUpdate: () => backend.endUpdate(),
};
