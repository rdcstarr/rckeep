import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

/** Where the app stands on this Mac, which decides the screen shown at launch; only "connect" is possible without an account. */
export type Stage =
  | "connect" // signed out, or signed in with no storage yet
  | "create" // connected, bucket holds no archive yet
  | "join" // connected, bucket holds an archive this Mac cannot open yet
  | "ready"; // connected and unlocked

/** The four values a connection is made from. */
export interface ConnectionInput {
  address: string;
  bucket: string;
  accessKeyId: string;
  secretKey: string;
}

/** One of the two legal pages of rckeep.com that the app links. */
export type LegalPage = "terms" | "privacy";

/** The saved connection without its secret, for pre-filling settings. */
export interface SavedConnection {
  address: string;
  bucket: string;
  accessKeyId: string;
  /** True while the address is http to somewhere other than this Mac, so what the storage answers cannot be relied on. */
  plainHttp: boolean;
  /** True while this Mac keeps words the storage had before others took their place. */
  formerWords: boolean;
}

/** The field a failed connection test points at. */
export type ConnectionField = "address" | "keys" | "bucket";

/** Why a connection test failed. */
export type ConnectionReason =
  | "unreachable" // address cannot be reached
  | "refused" // key id or secret rejected
  | "readOnly" // key may read but not write
  | "notFound" // bucket does not exist
  | "other";

/** The outcome of testing a connection, which saves nothing. */
export type TestResult =
  | { ok: true }
  | { ok: false; field: ConnectionField; reason: ConnectionReason; detail: string };

/** One answer when retyping recovery words: `index` is 0-based in the 24 words. */
export interface WordAnswer {
  index: number;
  word: string;
}

/** The outcome of retyping recovery words: the indexes typed wrong. */
export type ConfirmResult = { ok: true } | { ok: false; wrong: number[] };

/** The outcome of pasting a recovery text on a joining Mac. */
export type JoinResult = { ok: true } | { ok: false; reason: "invalid" | "mismatch" };

/** One archive as listed in the library. */
export interface Archive {
  name: string;
  kind: "file" | "folder";
  size: number; // bytes
  uploaded: string; // RFC 3339
}

/** What a dropped Finder item is, and what the app proposes for it. */
export interface DropItem {
  path: string;
  kind: "file" | "folder";
  proposedName: string;
  size: number; // bytes
  canZip: boolean; // false when free disk space is below the folder's size
}

/** Whether a typed archive name follows the rule and whether it, or its zip twin, is already taken. */
export interface NameCheck {
  /** Whether the name follows the rule, for this mode (a zip's name has no dot). */
  valid: boolean;
  /** Whether the name clashes: it, or its zip twin, is taken (`poze` and `poze.zip` are one name to the owner). */
  exists: boolean;
  /** The archive name that takes it: the final name (with `.zip` in zip mode) or its twin; null when free. */
  takenBy: string | null;
  /** Whether an archive is listed under exactly the final name, so it may be replaced. */
  replaceable: boolean;
}

/** What a name that could not be checked counts as: not usable, and not replaceable. */
export const UNCHECKED: NameCheck = { valid: false, exists: false, takenBy: null, replaceable: false };

/** One queued upload. */
export interface UploadRequest {
  path: string;
  name: string; // final name; `.zip` is appended by the backend when `zip` is true
  zip: boolean;
  replace: boolean; // owner confirmed replacing an existing archive
}

/** The step a transfer is in. */
export type TransferStep =
  | "queued"
  | "preparing" // rclone reads and encrypts a file before it sends its first byte
  | "moving" // rename: server-side move
  | "zipping"
  | "uploading"
  | "verifying"
  | "downloading"
  | "unpacking"
  | "done"
  | "failed"
  | "cancelled";

/** Tells whether a transfer has ended, one way or another, and will not change again. */
export function isFinished(step: TransferStep): boolean {
  return ["done", "failed", "cancelled"].includes(step);
}

/** The weighted progress of the transfers that are running, or null when none is: a waiting one counts nothing, in the numerator or the denominator. */
export function overallPercent(transfers: TransferProgress[]): number | null {
  const counted = transfers.filter((transfer) => !isFinished(transfer.step) && transfer.step !== "queued");
  if (counted.length === 0) return null;
  const weight = (transfer: TransferProgress) => Math.max(transfer.size, 1);
  const done = counted.reduce((sum, transfer) => sum + transfer.percent * weight(transfer), 0);
  return Math.floor(done / counted.reduce((sum, transfer) => sum + weight(transfer), 0));
}

/** Progress of one transfer, emitted on `TRANSFER_EVENT` whenever it changes. */
export interface TransferProgress {
  id: string;
  kind: "upload" | "download" | "unzip" | "rename" | "convert";
  name: string;
  step: TransferStep;
  bytes: number;
  totalBytes: number;
  /** The whole transfer's progress across all its steps, 0 to 100; it never decreases and is 100 once done. */
  percent: number;
  /** False while the current pass gives no reading of how far it has got, so the bar keeps its value and pulses. */
  measured: boolean;
  /** Whether the owner has asked it to stop and it is stopping. */
  cancelling: boolean;
  /** Bytes of the item the transfer moves, which weights it against the others in the toolbar ring. */
  size: number;
  etaSeconds: number | null;
  error: string | null; // set when step is "failed"
  savedTo: string | null; // set when a download or unzip is done
  /** Rises with every progress event of any transfer, so of two copies of one transfer the higher is the newer. */
  seq: number;
  /** Unix seconds at which the step became done, failed or cancelled; null while it runs. */
  finishedAt: number | null;
}

/** The event every transfer's progress is emitted on. */
export const TRANSFER_EVENT = "transfer://progress";

/** The event emitted when the finished transfers were cleared; its payload carries the highest `seq` stamped so far. */
export const TRANSFERS_CLEARED_EVENT = "transfer://cleared";

/** What the app is doing once Quit was confirmed: cleaning up, or waiting for a rename to finish. */
export type Quitting = "cleaning" | "finishingRename";

/** The event emitted when Quit was confirmed; its payload is a `Quitting`. */
export const QUITTING_EVENT = "app://quitting";

/** Error code a command rejects with when the storage cannot be reached. */
export const UNREACHABLE = "unreachable";

/** Typed wrappers over the Rust commands; command names match `src-tauri/src/commands.rs`. */
export const api = {
  /** Reads where this Mac stands, at launch. */
  stage: () => invoke<Stage>("stage"),
  /** Reads the saved connection without its secret. */
  savedConnection: () => invoke<SavedConnection | null>("saved_connection"),
  /** Tests the four values and saves nothing. */
  testConnection: (input: ConnectionInput) => invoke<TestResult>("test_connection", { input }),
  /** Saves the four values that passed the test, in the account first, and resolves to where the app goes next; rejects with `BUSY` while a transfer runs, `UPDATING` while an update installs, and `PLAIN_HTTP` for an address that is not encrypted unless `plainHttpAgreed` says the owner agreed to it; what the account refuses (`conflict`, `unreachable`, `session_ended`, `too_many_attempts` with `retryAfter`...) rejects as `{ code, retryAfter? }` instead of text. */
  saveConnection: (input: ConnectionInput, plainHttpAgreed = false) =>
    invoke<Stage>("save_connection", { input, plainHttpAgreed }),
  /** Creates the archive with the account's words, so there are none to show; it may be pressed again until it works. Rejects like `saveConnection`: text for the storage, `{ code, retryAfter? }` for the account. */
  createArchive: () => invoke<void>("create_archive"),
  /** Opens an existing archive with a pasted recovery text. Rejects like `saveConnection`: text for the storage, `{ code, retryAfter? }` for the account. */
  joinArchive: (text: string) => invoke<JoinResult>("join_archive", { text }),
  /** Opens the existing archive with words this Mac had for it before others took their place, saving them in the account; rejects like `saveConnection`. */
  joinFormerWords: () => invoke<JoinResult>("join_former_words"),
  /** Lists the verified archives, newest upload first. */
  listArchives: () => invoke<Archive[]>("list_archives"),
  /** Deletes an archive's data and manifest. */
  deleteArchive: (name: string) => invoke<void>("delete_archive", { name }),
  /** Describes dropped Finder paths and proposes a name for each. */
  inspectDrop: (paths: string[]) => invoke<DropItem[]>("inspect_drop", { paths }),
  /** Checks a typed archive name against the rule and the bucket; `zip` is true when the folder is to be zipped under it. */
  checkName: (name: string, zip: boolean) => invoke<NameCheck>("check_name", { name, zip }),
  /** Queues an upload and returns its transfer id. */
  startUpload: (request: UploadRequest) => invoke<string>("start_upload", { request }),
  /** Starts downloading an archive into a folder and returns its transfer id. */
  startDownload: (name: string, destination: string) =>
    invoke<string>("start_download", { name, destination }),
  /** Starts unpacking a downloaded zip next to it and returns its transfer id. */
  startUnzip: (path: string) => invoke<string>("start_unzip", { path }),
  /** Queues renaming an archive on the storage and returns its transfer id. */
  startRename: (name: string, newName: string) => invoke<string>("start_rename", { name, newName }),
  /** Queues turning a zip archive into a folder archive, or a folder/file archive into `<name>.zip`, and returns its transfer id. */
  startConvert: (name: string) => invoke<string>("start_convert", { name }),
  /** Cancels a queued or running transfer. */
  cancelTransfer: (id: string) => invoke<void>("cancel_transfer", { id }),
  /** Reads every transfer of this launch that was not cleared, in order of first appearance. */
  transfers: () => invoke<TransferProgress[]>("transfers"),
  /** Removes the finished transfers from the backend's list and tells every window with `TRANSFERS_CLEARED_EVENT`. */
  clearFinishedTransfers: () => invoke<null>("clear_finished_transfers"),
  /** Reads whether Quit was confirmed and what the app is doing about it; null while it is not quitting. */
  quitting: () => invoke<Quitting | null>("quitting"),
  /** Hides the menu bar panel. */
  hidePanel: () => invoke<null>("hide_panel"),
  /** Shows and focuses the main window. */
  openMainWindow: () => invoke<null>("open_main_window"),
  /** Opens the Terms of Use or the Privacy Policy of rckeep.com in the browser; it works before sign-in. */
  openLegalPage: (page: LegalPage) => invoke<void>("open_legal_page", { page }),
};

/** One entry inside a folder or zip archive, one level at a time. */
export interface ContentEntry {
  name: string;
  kind: "folder" | "file";
  size: number; // bytes; 0 for folders
}

/** How a previewed file is shown; "other" means the app offers the Mac's default app instead. */
export type PreviewKind = "image" | "pdf" | "text" | "audio" | "video" | "other";

/** The outcome of fetching one file for a preview. */
export type PreviewResult =
  | {
      ok: true;
      id: string; // the id the frontend chose in preparePreview
      kind: PreviewKind;
      fileName: string;
      size: number; // bytes
    }
  | { ok: false; reason: "tooLarge" | "notFound" | "unreachable" | "other"; detail: string };

/** Typed wrappers over the preview commands; names match `src-tauri/src/commands.rs`. */
export const previewApi = {
  /** Lists one level inside a folder or zip archive; `path` is "" for its top, "a/b" below it. */
  listContents: (name: string, path: string) => invoke<ContentEntry[]>("list_contents", { name, path }),
  /** Fetches and decrypts one file for a preview (the archive itself when `path` is null) under an id the frontend chose, so closePreview can cancel it mid-fetch. */
  preparePreview: (id: string, name: string, path: string | null) =>
    invoke<PreviewResult>("prepare_preview", { id, name, path }),
  /** Deletes a preview's decrypted copy, or cancels its fetch if still running. */
  closePreview: (id: string) => invoke<void>("close_preview", { id }),
  /** Opens a preview's decrypted copy in the Mac's default app for its type. */
  openPreviewExternally: (id: string) => invoke<void>("open_preview_externally", { id }),
};

/** Native artwork rendered by AppKit; every call resolves to null off macOS, where the SVG fallbacks are used. */
export const nativeApi = {
  /** Finder's icon for a folder (`"folder"`) or a file extension (`"pdf"`, `"zip"`, `""` for none), as a PNG data URL at `size` points (rendered @2x). */
  fileIcon: (kind: string, size: number) => invoke<string | null>("file_icon", { kind, size }),
  /** An SF Symbol (e.g. `"trash"`, `"square.and.arrow.down"`) as a black-on-transparent PNG data URL at `size` points (@2x), meant for a CSS mask so it takes the text colour. */
  symbol: (name: string, size: number, weight: "regular" | "medium" | "semibold") =>
    invoke<string | null>("symbol", { name, size, weight }),
  /** Puts a secret on the clipboard where histories and other devices do not get it, and takes it back after a minute; false when this Mac cannot, which is a development build off macOS. */
  copySecret: (text: string) => invoke<boolean>("copy_secret", { text }),
};

/** Error code listing and transfers reject with when this Mac's saved words do not open the bucket's archive: show the join screen. */
export const WRONG_WORDS = "wrong words";

/** Error code `saveConnection` rejects with while a transfer is queued or running. */
export const BUSY = "busy";

/** Error code a start rejects with when the target archive name is already taken. */
export const NAME_EXISTS = "name exists";

/** Error code a conversion rejects with when the Mac lacks the free space it needs. */
export const NO_SPACE = "no space";

/** Error code a transfer start rejects with while an update is being installed. */
export const UPDATING = "updating";

/** Error code `saveConnection` rejects with for an address that is not encrypted and was not agreed to. */
export const PLAIN_HTTP = "plain http";

/** The update lock: while held, no transfer may start, so a restart never cuts one short. */
export const updateLockApi = {
  /** Takes the lock unless a transfer is queued or running; resolves to whether it was taken. */
  beginUpdate: () => invoke<boolean>("begin_update"),
  /** Releases the lock after a failed or abandoned install. */
  endUpdate: () => invoke<void>("end_update"),
};

/** The app's own life on this Mac: restarting it and opening it at login. */
export const appApi = {
  /** Restarts the app into the freshly installed version; never resolves. */
  relaunch: () => invoke<void>("relaunch"),
  /** Whether Rckeep opens at login on this Mac. */
  openAtLogin: () => invoke<boolean>("open_at_login"),
  /** Turns opening at login on or off; resolves to what is really set afterwards, rejects when the Mac refuses. */
  setOpenAtLogin: (on: boolean) => invoke<boolean>("set_open_at_login", { on }),
};

/** Subscribes to transfer progress; resolves to the function that unsubscribes. */
export function onTransferProgress(handler: (progress: TransferProgress) => void): Promise<UnlistenFn> {
  return listen<TransferProgress>(TRANSFER_EVENT, (event) => handler(event.payload));
}

/** Subscribes to the clearing of finished transfers; resolves to the function that unsubscribes. */
export function onTransfersCleared(handler: (cleared: { seq: number }) => void): Promise<UnlistenFn> {
  return listen<{ seq: number }>(TRANSFERS_CLEARED_EVENT, (event) => handler(event.payload));
}

/** Subscribes to Quit being confirmed; resolves to the function that unsubscribes. */
export function onQuitting(handler: (quitting: Quitting) => void): Promise<UnlistenFn> {
  return listen<Quitting>(QUITTING_EVENT, (event) => handler(event.payload));
}
