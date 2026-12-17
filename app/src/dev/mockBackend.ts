import { emit } from "@tauri-apps/api/event";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { setUpdater, type UpdateEvent } from "@/lib/updater";
import { createMockAccount, NOT_AN_ACCOUNT_COMMAND } from "./mockAccount";
import pdfUrl from "./assets/sample.pdf?url";
import pngUrl from "./assets/sample.png?url";
import txtUrl from "./assets/sample.txt?url";
import {
  BUSY,
  NAME_EXISTS,
  NO_SPACE,
  PLAIN_HTTP,
  TRANSFER_EVENT,
  TRANSFERS_CLEARED_EVENT,
  UNREACHABLE,
  isFinished,
  type Archive,
  type ContentEntry,
  type PreviewKind,
  type ConnectionInput,
  type DropItem,
  type Stage,
  type TransferProgress,
  type UploadRequest,
} from "@/lib/api";

type Scenario = "connect" | "create" | "join" | "ready" | "empty" | "unreachable" | "transfers";

const LONG_BUCKET = "rckeep-family-archive-production-eu-central-with-a-very-long-bucket-name";

/** The storage a Mac of the demo has saved, except in the `connect` scenario and after logging out. */
const SAVED = { address: "https://s3.example.com", bucket: LONG_BUCKET, accessKeyId: "GK1234567890abcdef", plainHttp: false, formerWords: true };

const ARCHIVES: Archive[] = [
  { name: "proiecte-vechi-2019", kind: "folder", size: 482_000_000_000, uploaded: "2026-11-20T09:14:00Z" },
  { name: "poze-vacanta-grecia-2023.zip", kind: "file", size: 12_400_000_000, uploaded: "2026-11-02T18:40:00Z" },
  { name: "contracte-si-acte-scanate-pentru-contabilitate-exercitiul-financiar-2024-versiunea-finala-semnata-de-toate-partile", kind: "folder", size: 3_100_000_000, uploaded: "2026-10-14T07:02:00Z" },
  { name: "backup-telefon.tar", kind: "file", size: 58_000_000, uploaded: "2026-09-30T12:00:00Z" },
  { name: "facturi-2022", kind: "folder", size: 920_000, uploaded: "2026-08-01T10:30:00Z" },
];

/** What a folder or zip archive holds, by path; every demo archive shows the same tree. */
const TREE: Record<string, ContentEntry[]> = {
  "": [
    { name: "poze", kind: "folder", size: 0 },
    { name: "documente", kind: "folder", size: 0 },
    { name: "citeste-ma.txt", kind: "file", size: 323 },
    { name: "export-baza-date.bin", kind: "file", size: 3_400_000 },
    { name: "Raport anual.pdf", kind: "file", size: 660 },
  ],
  poze: [
    { name: "2023", kind: "folder", size: 0 },
    { name: "gol", kind: "folder", size: 0 },
    { name: "coperta.png", kind: "file", size: 1303 },
  ],
  "poze/2023": [
    { name: "apus-la-mare.png", kind: "file", size: 1303 },
    { name: "film-nunta-necomprimat.mov", kind: "file", size: 2_400_000_000 },
    { name: "lista-poze.txt", kind: "file", size: 323 },
    { name: "plaja-01.png", kind: "file", size: 1303 },
  ],
  documente: [{ name: "contract.pdf", kind: "file", size: 660 }],
  "poze/gol": [],
};

const PREVIEW_LIMIT = 500_000_000;

/** The file name each prepared preview was made for, by preview id, so its address can serve a sample of the right kind. */
const PREVIEW_FILES = new Map<string, string>();

/** Guesses how a file is previewed from its extension, as the backend does. */
function kindOfFile(name: string): PreviewKind {
  const extension = name.split(".").pop()?.toLowerCase() ?? "";
  if (["png", "jpg", "jpeg", "gif", "webp"].includes(extension)) return "image";
  if (extension === "pdf") return "pdf";
  if (["txt", "md", "log", "csv"].includes(extension)) return "text";
  if (["mp3", "m4a", "wav"].includes(extension)) return "audio";
  if (["mp4", "mov", "m4v"].includes(extension)) return "video";
  return "other";
}

/** The states `?panel=` puts the menu bar panel in; no value is a quiet day. */
type PanelState = "running" | "verifying" | "failed" | "approval" | "unreachable" | "empty" | "quitting" | "renaming" | "longname" | "finished";

/** A transfer of the panel's fake list, with the plain values the panel states share. */
function fake(overrides: Partial<TransferProgress> & Pick<TransferProgress, "id" | "name">): Omit<TransferProgress, "seq" | "finishedAt"> {
  return {
    kind: "upload",
    step: "uploading",
    bytes: 1_200_000_000,
    totalBytes: 4_800_000_000,
    percent: 31,
    measured: true,
    cancelling: false,
    size: 4_800_000_000,
    etaSeconds: 3360,
    error: null,
    savedTo: null,
    ...overrides,
  };
}

/** The transfers the panel already holds when it opens in each state, as the backend would answer `transfers`. */
const PANEL_TRANSFERS: Record<PanelState, Array<ReturnType<typeof fake>>> = {
  running: [
    fake({ id: "u1", name: "proiecte-vechi-2019" }),
    fake({ id: "u2", name: "poze-vacanta-grecia-2023.zip", step: "queued", bytes: 0, totalBytes: 0, percent: 0, etaSeconds: null }),
    fake({ id: "u3", name: "facturi-2022", step: "queued", bytes: 0, totalBytes: 0, percent: 0, etaSeconds: null }),
  ],
  verifying: [fake({ id: "u1", name: "proiecte-vechi-2019", step: "verifying", bytes: 0, percent: 50, measured: false, etaSeconds: null })],
  failed: [
    fake({ id: "u1", name: "facturi-2022", step: "failed", etaSeconds: null, error: "Storage answered 503 while sending part 12." }),
    fake({ id: "d1", kind: "download", name: "backup-telefon.tar", step: "done", bytes: 58_000_000, totalBytes: 58_000_000, percent: 100, size: 58_000_000, etaSeconds: null, savedTo: "/Users/me/Downloads/backup-telefon.tar" }),
  ],
  approval: [fake({ id: "u1", name: "proiecte-vechi-2019" })],
  unreachable: [],
  empty: [],
  quitting: [],
  renaming: [],
  longname: [fake({ id: "u1", name: ARCHIVES[2].name }), fake({ id: "d1", kind: "download", name: "export-baza-date-cu-un-nume-foarte-lung-care-nu-incape-pe-un-singur-rand.zip", step: "done", percent: 100, etaSeconds: null })],
  finished: [
    fake({ id: "u1", name: "proiecte-vechi-2019", step: "done", bytes: 4_800_000_000, percent: 100, etaSeconds: null }),
    fake({ id: "d1", kind: "download", name: "backup-telefon.tar", step: "done", bytes: 58_000_000, totalBytes: 58_000_000, percent: 100, size: 58_000_000, etaSeconds: null, savedTo: "/Users/me/Downloads/backup-telefon.tar" }),
  ],
};

/** Reads a URL parameter of the preview page. */
function param(name: string): string | null {
  return new URLSearchParams(window.location.search).get(name);
}

/** Folds a dropped name into the archive-name form the rule asks for. */
function slug(name: string): string {
  return name
    .normalize("NFD")
    .replace(/[̀-ͯ]/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "");
}

/** The fake transfers of this page load, by id in order of first appearance, as the backend's list holds them. */
const TRANSFER_LIST = new Map<string, TransferProgress>();

/** The `seq` stamped on the last progress, which rises with every one. */
let lastSeq = 0;

/** How many finished transfers the fake list keeps, as the backend does. */
const KEPT_FINISHED = 20;

/** Stamps a progress with the next `seq` and, once it ends, its `finishedAt`, and files it in the list. */
function file(progress: Omit<TransferProgress, "seq" | "finishedAt">): TransferProgress {
  const stamped: TransferProgress = {
    ...progress,
    seq: ++lastSeq,
    finishedAt: isFinished(progress.step) ? (TRANSFER_LIST.get(progress.id)?.finishedAt ?? Math.floor(Date.now() / 1000)) : null,
  };
  TRANSFER_LIST.set(stamped.id, stamped);
  const finished = [...TRANSFER_LIST.values()].filter((transfer) => isFinished(transfer.step));
  for (const old of finished.slice(0, Math.max(0, finished.length - KEPT_FINISHED))) TRANSFER_LIST.delete(old.id);
  return stamped;
}

/** Files a progress in the list and emits it. */
function publish(progress: Omit<TransferProgress, "seq" | "finishedAt">) {
  void emit(TRANSFER_EVENT, file(progress));
}

/** Removes the finished fake transfers and emits the clear with the highest `seq` stamped so far. */
function clearFinishedTransfers() {
  for (const transfer of [...TRANSFER_LIST.values()]) if (isFinished(transfer.step)) TRANSFER_LIST.delete(transfer.id);
  void emit(TRANSFERS_CLEARED_EVENT, { seq: lastSeq });
}

/** The timer of each fake transfer still replaying, by id, so a cancel can stop it. */
const TIMERS = new Map<string, ReturnType<typeof setInterval>>();

/** How long a fake transfer takes to stop once it was asked to, as a real one does while it undoes what it stored. */
const CANCEL_DELAY = 1500;

/** Stops a fake transfer: it shows it is cancelling at once and ends cancelled once the delay has passed. */
function cancelSimulated(id: string) {
  const last = TRANSFER_LIST.get(id);
  if (!last || isFinished(last.step) || last.cancelling) return;
  clearInterval(TIMERS.get(id));
  TIMERS.delete(id);
  publish({ ...last, cancelling: true });
  setTimeout(() => publish({ ...last, step: "cancelled", cancelling: true, etaSeconds: null }), CANCEL_DELAY);
}

/** Replays a fake upload, download or unzip through the transfer event, ending in `last`. */
function simulate(kind: TransferProgress["kind"], name: string, last: "done" | "failed" = "done") {
  const id = `${kind}-${name}-${Math.random().toString(36).slice(2, 8)}`;
  const total = 4_000_000_000;
  const phases: TransferProgress["step"][] =
    kind === "upload"
      ? ["preparing", "uploading", "verifying"]
      : kind === "rename"
        ? ["moving"]
        : kind === "convert"
          ? ["downloading", name.endsWith(".zip") ? "zipping" : "unpacking", "preparing", "uploading", "verifying"]
          : [kind === "unzip" ? "unpacking" : "downloading"];
  // A plain upload is four equal shares: preparing a quarter, uploading a quarter, the check's two reads a half.
  const shares = kind === "upload" ? [25, 25, 50] : phases.map(() => 100 / phases.length);
  const ticksPerPhase = 6;
  const send = (step: TransferProgress["step"], bytes: number, reached: number, measured = true) =>
    publish({
      id,
      kind,
      name,
      step,
      bytes,
      totalBytes: total,
      percent: Math.floor(reached),
      measured,
      cancelling: false,
      size: total,
      etaSeconds: step === "done" || step === "failed" || step === "queued" ? null : Math.round(((total - bytes) / total) * 5000),
      error: step === "failed" ? "Storage answered 503 while sending part 12." : null,
      savedTo: step === "done" && kind !== "upload" ? `/Users/me/Downloads/${name}` : null,
    });

  send(kind === "upload" || kind === "convert" ? "queued" : phases[0], 0, 0);
  let tick = 0;
  let percent = 0;
  const timer = setInterval(() => {
    const phase = Math.floor(tick / ticksPerPhase);
    if (phase >= phases.length) {
      clearInterval(timer);
      TIMERS.delete(id);
      send(last, total, last === "done" ? 100 : percent);
      return;
    }
    tick += 1;
    const within = (((tick - 1) % ticksPerPhase) + 1) / ticksPerPhase;
    const before = shares.slice(0, phase).reduce((sum, share) => sum + share, 0);
    // The check's first read gives no reading, so the bar keeps its value and pulses.
    const unmeasured = phases[phase] === "verifying" && within <= 0.5;
    percent = unmeasured ? before : before + shares[phase] * within;
    send(phases[phase], within * total, percent, !unmeasured);
  }, 700);
  TIMERS.set(id, timer);
  return id;
}

/** Stands in for the updater plugin, as `?update=available|downloading|failed|blocked|none` asks. */
function installMockUpdater() {
  const mode = param("update") ?? "none";
  const found = mode !== "none";
  setUpdater({
    version: async () => "0.2.0",
    relaunch: async () => {},
    // `?update=blocked` plays a transfer the window cannot see: the backend refuses the lock.
    beginUpdate: async () => mode !== "blocked",
    endUpdate: async () => {},
    check: async () =>
      found
        ? {
            version: "0.2.1",
            downloadAndInstall: (onEvent: (event: UpdateEvent) => void) =>
              new Promise<void>((resolve, reject) => {
                if (mode === "failed") return setTimeout(() => reject(new Error("signature verification failed")), 400);
                onEvent({ event: "Started", data: { contentLength: 100 } });
                let done = 0;
                const timer = setInterval(() => {
                  // The "downloading" preview stalls halfway so it can be looked at.
                  if (mode === "downloading" && done >= 42) return;
                  done += 6;
                  onEvent({ event: "Progress", data: { chunkLength: 6 } });
                  if (done >= 100) {
                    clearInterval(timer);
                    onEvent({ event: "Finished" });
                    resolve();
                  }
                }, 300);
              }),
          }
        : null,
  });
}

/** Whether the fake Mac opens Rckeep at login, kept for the life of the page. */
let openAtLogin = false;

/** Installs Tauri's `mockIPC` with a fake backend chosen by `?scenario=`, for the browser preview only. */
export function installMockBackend() {
  const scenario = (param("scenario") ?? "ready") as Scenario;
  const language = param("lang") ?? "en-US";
  const stage: Stage = scenario === "connect" || scenario === "create" || scenario === "join" ? scenario : "ready";
  const panel = param("panel") as PanelState | null;
  const search = new URLSearchParams(window.location.search);
  // A waiting Mac is the account's own fake request.
  if (panel === "approval") search.set("account", [search.get("account"), "approval"].filter(Boolean).join(","));
  const account = createMockAccount(search, scenario);
  for (const progress of (panel && PANEL_TRANSFERS[panel]) || []) file(progress);
  const taken = ARCHIVES.map((archive) => archive.name);

  if (param("platform") === "macos") {
    (window as unknown as Record<string, unknown>).__TAURI_OS_PLUGIN_INTERNALS__ = { platform: "macos" };
    // Three fake traffic lights where `trafficLightPosition` ({ x: 20, y: 38 } in tauri.conf.json) puts the real ones.
    const lights = document.createElement("div");
    lights.style.cssText = "position:fixed;left:20px;top:19px;display:flex;gap:8px;z-index:9999;pointer-events:none";
    for (const colour of ["#ff5f57", "#febc2e", "#28c840"]) {
      const light = document.createElement("span");
      light.style.cssText = `width:14px;height:14px;border-radius:50%;background:${colour}`;
      lights.append(light);
    }
    document.body.append(lights);
  }

  mockIPC(
    (command, payload) => {
      const args = (payload ?? {}) as Record<string, unknown>;
      const answered = account.handleAccount(command, args);
      if (answered !== NOT_AN_ACCOUNT_COMMAND) return answered;
      switch (command) {
        case "plugin:os|locale":
          return language;
        // The window is shown and not minimised, so the polls that wait for that run.
        case "plugin:window|is_visible":
          return true;
        case "plugin:window|is_minimized":
          return false;
        case "plugin:dialog|open":
          return "/Users/me/Downloads";
        case "stage":
          // Logging out forgets the storage with the account.
          return account.signedIn() ? stage : "connect";
        case "saved_connection":
          return scenario === "connect" || !account.signedIn() ? null : SAVED;
        case "test_connection": {
          const input = args.input as ConnectionInput;
          if (input.address.includes("down")) return { ok: false, field: "address", reason: "unreachable", detail: "dns error" };
          if (input.accessKeyId.includes("bad")) return { ok: false, field: "keys", reason: "refused", detail: "403" };
          if (input.accessKeyId.includes("ro")) return { ok: false, field: "keys", reason: "readOnly", detail: "403" };
          if (input.bucket.includes("missing")) return { ok: false, field: "bucket", reason: "notFound", detail: "404" };
          if (input.bucket.includes("odd")) return { ok: false, field: "address", reason: "other", detail: "tls: handshake failure" };
          return new Promise((resolve) => setTimeout(() => resolve({ ok: true }), 800));
        }
        case "save_connection": {
          if (scenario === "transfers") throw BUSY;
          const input = args.input as ConnectionInput;
          // As the backend does: an address that is not encrypted and not this Mac's own is saved only once the owner agreed.
          if (/^http:\/\/(?!localhost|127\.0\.0\.1)/i.test(input.address) && !args.plainHttpAgreed) throw PLAIN_HTTP;
          return "ready";
        }
        case "create_archive":
          // The archive uses the account's words: there are none to show.
          return null;
        case "join_archive": {
          if (account.sessionEnded()) throw { code: "session_ended" };
          const text = String(args.text);
          if (text.trim().split(/\s+/).length !== 24) return { ok: false, reason: "invalid" };
          return text.includes("wrong") ? { ok: false, reason: "mismatch" } : { ok: true };
        }
        case "join_former_words":
          return { ok: false, reason: "mismatch" };
        case "list_archives":
          if (scenario === "unreachable" || panel === "unreachable") throw UNREACHABLE;
          return scenario === "empty" || panel === "empty" ? [] : ARCHIVES;
        case "delete_archive":
          return null;
        case "inspect_drop":
          return (args.paths as string[]).map((path): DropItem => {
            const base = path.split("/").filter(Boolean).pop() ?? path;
            const isFile = base.includes(".");
            return { path, kind: isFile ? "file" : "folder", proposedName: slug(base), size: isFile ? 2_300_000 : 41_000_000_000, canZip: !path.includes("nospace") };
          });
        case "check_name": {
          const name = String(args.name);
          const final = args.zip ? `${name}.zip` : name;
          // `poze` and `poze.zip` are one name: either one being listed takes both.
          const twin = final.endsWith(".zip") ? final.slice(0, -4) : `${final}.zip`;
          const takenBy = [final, twin].find((candidate) => taken.includes(candidate)) ?? null;
          return { valid: /^[a-z0-9]+(-[a-z0-9]+)*$/.test(name), exists: takenBy !== null, takenBy, replaceable: taken.includes(final) };
        }
        case "start_upload":
          return simulate("upload", (args.request as UploadRequest).name);
        case "start_download":
          return simulate("download", String(args.name));
        case "start_unzip":
          return simulate("unzip", String(args.path).split("/").pop() ?? "archive.zip");
        case "start_rename": {
          const newName = String(args.newName);
          if (taken.includes(newName)) throw NAME_EXISTS;
          const archive = ARCHIVES.find((candidate) => candidate.name === args.name);
          const id = simulate("rename", newName);
          // The list shows the new name once the move would have finished.
          setTimeout(() => archive && (archive.name = newName), 2500);
          return id;
        }
        case "start_convert": {
          const archive = ARCHIVES.find((candidate) => candidate.name === args.name);
          // A very large demo archive stands in for a Mac without enough free space.
          if (archive && archive.size > 400_000_000_000) throw NO_SPACE;
          const target = String(args.name).endsWith(".zip") ? String(args.name).slice(0, -4) : `${args.name}.zip`;
          if (taken.includes(target)) throw NAME_EXISTS;
          return simulate("convert", String(args.name));
        }
        case "cancel_transfer":
          cancelSimulated(String(args.id));
          return null;
        case "transfers":
          return [...TRANSFER_LIST.values()];
        case "clear_finished_transfers":
          clearFinishedTransfers();
          return null;
        case "quitting":
          return panel === "quitting" ? "cleaning" : panel === "renaming" ? "finishingRename" : null;
        // There is no panel or second window in the browser to hide or show.
        case "hide_panel":
        case "open_main_window":
          return null;
        case "list_contents":
          if (scenario === "unreachable") throw UNREACHABLE;
          return new Promise((resolve) => setTimeout(() => resolve(TREE[String(args.path)] ?? []), 300));
        case "prepare_preview": {
          const id = String(args.id);
          const path = args.path === null ? null : String(args.path);
          const archive = ARCHIVES.find((candidate) => candidate.name === args.name);
          const fileName = (path ?? String(args.name)).split("/").pop() ?? "";
          const folder = path?.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "";
          const size = path === null ? (archive?.size ?? 0) : (TREE[folder]?.find((entry) => entry.name === fileName)?.size ?? -1);
          if (size < 0) return { ok: false, reason: "notFound", detail: "" };
          if (size > PREVIEW_LIMIT) return { ok: false, reason: "tooLarge", detail: "" };
          return new Promise((resolve) =>
            setTimeout(() => {
              PREVIEW_FILES.set(id, fileName);
              resolve({ ok: true, id, kind: kindOfFile(fileName), fileName, size });
            }, 900),
          );
        }
        case "file_icon":
        case "symbol":
          // No AppKit in the browser: the SVG and lucide fallbacks draw instead.
          return null;
        case "copy_secret":
          // No pasteboard of its own in the browser: the screen copies as plain text.
          return false;
        case "close_preview":
          PREVIEW_FILES.delete(String(args.id));
          return null;
        case "open_preview_externally":
          return null;
        case "open_legal_page":
          window.open(`https://rckeep.com/${args.page}`, "_blank", "noopener");
          return null;
        case "open_at_login":
          return openAtLogin;
        case "set_open_at_login":
          // `?login=refused` plays a Mac that refuses to change its login items.
          if (param("login") === "refused") throw "The login item could not be changed.";
          openAtLogin = Boolean(args.on);
          return openAtLogin;
        case "relaunch":
          return null;
        case "begin_update":
          return true;
        case "end_update":
          return null;
      }
    },
    { shouldMockEvents: true },
  );
  // `?window=panel` plays the menu bar panel's window; main.tsx reads the label from here as it would from Tauri.
  mockWindows(param("window") === "panel" ? "panel" : "main");
  installMockUpdater();
  // The preview protocol has no browser equivalent: point each preview at a tiny sample of the kind of file its id was prepared for.
  const samples: Record<string, string> = { png: pngUrl, pdf: pdfUrl, txt: txtUrl };
  (window as unknown as { __TAURI_INTERNALS__: { convertFileSrc: (id: string, protocol: string) => string } }).__TAURI_INTERNALS__.convertFileSrc = (id) =>
    samples[(PREVIEW_FILES.get(id) ?? "").split(".").pop() ?? ""] ?? pngUrl;

  if (scenario === "transfers") {
    setTimeout(() => {
      simulate("upload", "proiecte-vechi-2019");
      simulate("upload", "poze-vacanta-grecia-2023.zip");
      simulate("download", "backup-telefon.tar");
      simulate("upload", "facturi-2022", "failed");
    }, 600);
  }

  // Lets the preview fake a Finder drop: `__rckeepDrop(["/Users/me/Proiecte Vechi 2019"])` in the console.
  (window as unknown as Record<string, unknown>).__rckeepDrop = (paths: string[]) =>
    emit("tauri://drag-drop", { paths, position: { x: 0, y: 0 } });
}
