import { act, renderHook, waitFor } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { expect, test, vi } from "vitest";
import { TRANSFERS_CLEARED_EVENT, type TransferProgress } from "@/lib/api";
import { useTransfers } from "@/hooks/useTransfers";
import { emitTransfer, mockBackend, type Call } from "@/test/backend";

/** A progress as the backend's snapshot would hold it, overridden per test. */
function progress(overrides: Partial<TransferProgress> & Pick<TransferProgress, "id">): TransferProgress {
  return {
    kind: "upload",
    name: "taxes",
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
    seq: 1,
    finishedAt: null,
    ...overrides,
  };
}

/** Waits until the hook asked for the snapshot, which it does once both listeners are attached. */
async function listening(calls: Call[]) {
  await waitFor(() => expect(calls.some((call) => call.command === "transfers")).toBe(true));
}

/** The ids shown, in order. */
function ids(transfers: TransferProgress[]) {
  return transfers.map((transfer) => transfer.id);
}

test("a row seeded from the snapshot is shown", async () => {
  mockBackend({ transfers: () => [progress({ id: "a", seq: 3 }), progress({ id: "b", seq: 4, step: "done", finishedAt: 10 })] });

  const { result } = renderHook(() => useTransfers(() => {}));

  await waitFor(() => expect(ids(result.current.transfers)).toEqual(["a", "b"]));
});

test("a finished download seeded from the snapshot does not offer to unpack again, while a later step is announced", async () => {
  mockBackend({
    transfers: () => [progress({ id: "d", kind: "download", name: "holiday.zip", step: "done", savedTo: "/tmp/holiday.zip", seq: 5, finishedAt: 10 })],
  });
  const onStep = vi.fn();
  const { result } = renderHook(() => useTransfers(onStep));
  await waitFor(() => expect(ids(result.current.transfers)).toEqual(["d"]));

  expect(onStep).not.toHaveBeenCalled();
  await act(() => emitTransfer({ id: "n", step: "queued", seq: 6 }));
  expect(onStep).toHaveBeenCalledTimes(1);
});

test("an event with a higher seq wins over an older snapshot row", async () => {
  let answer: (rows: TransferProgress[]) => void = () => {};
  const calls = mockBackend({ transfers: () => new Promise((resolve) => (answer = resolve)) });
  const { result } = renderHook(() => useTransfers(() => {}));
  await listening(calls);

  await act(() => emitTransfer({ id: "a", step: "verifying", seq: 8 }));
  await act(async () => answer([progress({ id: "a", step: "uploading", seq: 5 })]));

  expect(result.current.transfers.map((transfer) => transfer.step)).toEqual(["verifying"]);
});

test("a snapshot row with a higher seq wins over an older event", async () => {
  let answer: (rows: TransferProgress[]) => void = () => {};
  const calls = mockBackend({ transfers: () => new Promise((resolve) => (answer = resolve)) });
  const { result } = renderHook(() => useTransfers(() => {}));
  await listening(calls);

  await act(() => emitTransfer({ id: "a", step: "uploading", seq: 5 }));
  await act(async () => answer([progress({ id: "a", step: "verifying", seq: 8 })]));

  expect(result.current.transfers.map((transfer) => transfer.step)).toEqual(["verifying"]);
});

test("a clear made through one hook removes the finished rows of a second one and keeps the running ones", async () => {
  const rows = [
    progress({ id: "done", step: "done", seq: 2, finishedAt: 10 }),
    progress({ id: "failed", step: "failed", seq: 3, finishedAt: 11 }),
    progress({ id: "running", seq: 4 }),
  ];
  const calls = mockBackend({
    transfers: () => rows,
    // As the backend does: drop the finished rows and announce the highest seq.
    clear_finished_transfers: () => {
      void emit(TRANSFERS_CLEARED_EVENT, { seq: 4 });
      return null;
    },
  });
  const first = renderHook(() => useTransfers(() => {}));
  const second = renderHook(() => useTransfers(() => {}));
  await waitFor(() => expect(ids(second.result.current.transfers)).toEqual(["done", "failed", "running"]));

  act(() => first.result.current.clearFinished());

  await waitFor(() => expect(ids(second.result.current.transfers)).toEqual(["running"]));
  expect(ids(first.result.current.transfers)).toEqual(["running"]);
  expect(calls.some((call) => call.command === "clear_finished_transfers")).toBe(true);
});

test("a snapshot that answers after a clear does not bring the cleared rows back", async () => {
  let answer: (rows: TransferProgress[]) => void = () => {};
  const calls = mockBackend({ transfers: () => new Promise((resolve) => (answer = resolve)) });
  const { result } = renderHook(() => useTransfers(() => {}));
  await listening(calls);

  await act(() => emit(TRANSFERS_CLEARED_EVENT, { seq: 6 }));
  await act(async () =>
    answer([
      progress({ id: "old", step: "done", seq: 5, finishedAt: 10 }),
      progress({ id: "running", seq: 7 }),
    ]),
  );

  expect(ids(result.current.transfers)).toEqual(["running"]);
});

test("only the 20 most recently finished rows are kept", async () => {
  mockBackend({
    transfers: () => Array.from({ length: 22 }, (_, index) => progress({ id: `t${index}`, step: "done", seq: index + 1, finishedAt: 100 + index })),
  });

  const { result } = renderHook(() => useTransfers(() => {}));

  await waitFor(() => expect(result.current.transfers).toHaveLength(20));
  expect(ids(result.current.transfers)[0]).toBe("t2");
});
