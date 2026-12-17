import { emit } from "@tauri-apps/api/event";
import { mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { TRANSFER_EVENT, type TransferProgress } from "@/lib/api";
import { accountState } from "@/test/account";

export type Handlers = Record<string, (args: Record<string, unknown>) => unknown>;

/** One command the app sent to the fake backend. */
export interface Call {
  command: string;
  args: Record<string, unknown>;
}

/** Installs `mockIPC` answering the given commands, and returns the log of every command received; a Mac with no account answers the account commands unless a test says otherwise. */
export function mockBackend(given: Handlers): Call[] {
  // Whether the fake Mac opens Rckeep at login; a test makes the change fail with its own `set_open_at_login`.
  let openAtLogin = false;
  const handlers: Handlers = {
    account_state: () => accountState(),
    account_approvals: () => [],
    transfers: () => [],
    open_at_login: () => openAtLogin,
    set_open_at_login: (args) => (openAtLogin = Boolean(args.on)),
    // Asking the service now answers with the account as it is, which is what the test says it is.
    account_sync: (args) => (given.account_state ?? (() => accountState()))(args),
    ...given,
  };
  const calls: Call[] = [];
  mockIPC(
    (command, payload) => {
      const args = (payload ?? {}) as Record<string, unknown>;
      calls.push({ command, args });
      const handler = handlers[command];
      if (!handler) throw new Error(`No fake answer for "${command}"`);
      return handler(args);
    },
    { shouldMockEvents: true },
  );
  mockConvertFileSrc("linux");
  return calls;
}

/** The `seq` of the next progress `emitTransfer` pushes, rising as the backend's does. */
let nextSeq = 1;

/** Pushes one progress event to every transfer listener; its `seq` rises with each call unless the test gives one. */
export function emitTransfer(progress: Partial<TransferProgress> & Pick<TransferProgress, "id">) {
  return emit(TRANSFER_EVENT, {
    kind: "upload",
    name: "archive",
    step: "uploading",
    bytes: 0,
    totalBytes: 100,
    percent: 0,
    measured: true,
    cancelling: false,
    size: 100,
    etaSeconds: null,
    error: null,
    savedTo: null,
    seq: nextSeq++,
    finishedAt: null,
    ...progress,
  } satisfies TransferProgress);
}
