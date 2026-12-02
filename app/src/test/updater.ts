import type { UpdaterControls } from "@/hooks/useUpdater";
import { setUpdater, type PendingUpdate, type UpdateEvent, type UpdaterBackend } from "@/lib/updater";

/** Controls that show no update, for screens that only need the prop. */
export const NO_UPDATER: UpdaterControls = {
  version: null,
  state: { kind: "idle" },
  lastCheck: "upToDate",
  blocked: false,
  check: async () => "upToDate",
  install: async () => {},
};

/** The props every Library test needs besides what it is testing. */
export const LIBRARY_PROPS = { onSettings: () => {}, updater: NO_UPDATER, onBusyChange: () => {}, onWrongWords: () => {} };

/** What a fake updater records and lets a test steer. */
export interface FakeUpdater {
  backend: UpdaterBackend;
  checks: number;
  relaunched: number;
  installs: number;
  /** How many times the backend lock was taken and released. */
  begins: number;
  ends: number;
  /** Set to make the backend refuse the lock, as it does while a transfer runs. */
  lockRefused: boolean;
  /** Events the next download replays, or an error it ends with. */
  script: { events: UpdateEvent[]; error?: Error; /** When set, the download waits for it after its events. */ hold?: Promise<void> };
}

/** Installs a fake updater: `found` is the version a check returns (null for none) or an error to reject with. */
export function fakeUpdater(found: string | null | Error, version = "0.2.0"): FakeUpdater {
  const fake: FakeUpdater = {
    checks: 0,
    relaunched: 0,
    installs: 0,
    begins: 0,
    ends: 0,
    lockRefused: false,
    script: { events: [{ event: "Started", data: { contentLength: 100 } }, { event: "Progress", data: { chunkLength: 100 } }, { event: "Finished" }] },
    backend: {
      version: async () => version,
      beginUpdate: async () => {
        fake.begins += 1;
        return !fake.lockRefused;
      },
      endUpdate: async () => {
        fake.ends += 1;
      },
      relaunch: async () => {
        fake.relaunched += 1;
      },
      check: async () => {
        fake.checks += 1;
        if (found instanceof Error) throw found;
        if (found === null) return null;
        const update: PendingUpdate = {
          version: found,
          downloadAndInstall: async (onEvent) => {
            fake.installs += 1;
            for (const event of fake.script.events) onEvent(event);
            await fake.script.hold;
            if (fake.script.error) throw fake.script.error;
          },
        };
        return update;
      },
    },
  };
  setUpdater(fake.backend);
  return fake;
}
