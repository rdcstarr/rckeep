import { expect, test } from "vitest";
import { headline, type HeadlineState } from "@/lib/headline";
import { approvalRequest, progress } from "@/test/panel";

/** A quiet panel: nothing quitting, waiting, listed, and a listing that holds one archive. */
function quiet(overrides: Partial<HeadlineState> = {}): HeadlineState {
  return {
    quitting: null,
    approvals: [],
    transfers: [],
    listing: { kind: "ready", archives: [{ name: "taxes", kind: "folder", size: 10, uploaded: "2026-11-01T00:00:00Z" }] },
    ...overrides,
  };
}

test("quitting outranks everything, in both of its forms", () => {
  const busy = { approvals: [approvalRequest()], transfers: [progress({ id: "a" })] };

  expect(headline(quiet({ ...busy, quitting: "cleaning" }))).toEqual({ kind: "cleaning" });
  expect(headline(quiet({ ...busy, quitting: "finishingRename" }))).toEqual({ kind: "finishingRename" });
});

test("a new Mac that waits is named, the newest one when several wait, and a request already answered is ignored", () => {
  const older = approvalRequest({ id: "old", createdAt: "2026-12-01T10:00:00Z" });
  const newer = approvalRequest({ id: "new", createdAt: "2026-12-02T10:00:00Z" });
  const answered = approvalRequest({ id: "done", createdAt: "2026-12-03T10:00:00Z", state: "answered" });

  expect(headline(quiet({ approvals: [older, newer, answered] }))).toEqual({ kind: "approval", request: newer });
  expect(headline(quiet({ approvals: [answered] })).kind).toBe("idle");
});

test("a failed upload says the original is untouched, and a failed download does not", () => {
  const upload = headline(quiet({ transfers: [progress({ id: "a", step: "failed" })] }));
  const download = headline(quiet({ transfers: [progress({ id: "b", kind: "download", step: "failed" })] }));

  expect(upload).toEqual({ kind: "failed", count: 1, failedKind: "upload", originalUntouched: true });
  expect(download).toEqual({ kind: "failed", count: 1, failedKind: "download", originalUntouched: false });
});

test("a failed rename is a transfer, and several failures are counted", () => {
  expect(headline(quiet({ transfers: [progress({ id: "a", kind: "rename", step: "failed" })] }))).toMatchObject({ failedKind: "transfer", originalUntouched: false });
  expect(
    headline(quiet({ transfers: [progress({ id: "a", kind: "download", step: "failed" }), progress({ id: "b", step: "failed" })] })),
  ).toMatchObject({ count: 2, originalUntouched: true });
});

test("a storage out of reach is the headline only while nothing runs", () => {
  expect(headline(quiet({ listing: { kind: "unreachable" } }))).toEqual({ kind: "unreachable" });
  expect(headline(quiet({ listing: { kind: "unreachable" }, transfers: [progress({ id: "a" })] })).kind).toBe("running");
});

test("a running transfer leads over waiting ones, and the others are counted as in progress", () => {
  const waiting = progress({ id: "w", step: "queued" });
  const running = progress({ id: "r", step: "uploading", etaSeconds: 3360 });
  const downloading = progress({ id: "d", kind: "download", step: "downloading" });

  expect(headline(quiet({ transfers: [waiting, running, downloading] }))).toEqual({ kind: "running", transfer: running, others: 2, othersWaiting: false });
});

test("when everything waits, the first waiting transfer leads and the others are waiting", () => {
  const first = progress({ id: "a", step: "queued" });
  const second = progress({ id: "b", step: "queued" });

  expect(headline(quiet({ transfers: [first, second] }))).toEqual({ kind: "running", transfer: first, others: 1, othersWaiting: true });
});

test("one running upload with two waiting says two are waiting", () => {
  const running = progress({ id: "r" });
  const result = headline(quiet({ transfers: [progress({ id: "a", step: "queued" }), running, progress({ id: "b", step: "queued" })] }));

  expect(result).toEqual({ kind: "running", transfer: running, others: 2, othersWaiting: true });
});

test("the transfer that is being verified leads as it is, for the view to say it is being checked", () => {
  const verifying = progress({ id: "a", step: "verifying" });

  expect(headline(quiet({ transfers: [verifying] }))).toEqual({ kind: "running", transfer: verifying, others: 0, othersWaiting: true });
});

test("finished transfers lead with the latest one done and count the others; cancelled ones do not count", () => {
  const early = progress({ id: "a", step: "done", finishedAt: 100, seq: 3 });
  const late = progress({ id: "b", kind: "download", step: "done", finishedAt: 200, seq: 2 });
  const cancelled = progress({ id: "c", step: "cancelled", finishedAt: 300, seq: 4 });

  expect(headline(quiet({ transfers: [early, late, cancelled] }))).toEqual({ kind: "finished", transfer: late, more: 1 });
  expect(headline(quiet({ transfers: [cancelled] })).kind).toBe("idle");
});

test("an archive with nothing in it says so, and is never a zero", () => {
  expect(headline(quiet({ listing: { kind: "ready", archives: [] } }))).toEqual({ kind: "noArchives" });
});

test("with nothing to say, nothing runs, also while the storage is still being read or failed", () => {
  expect(headline(quiet())).toEqual({ kind: "idle" });
  expect(headline(quiet({ listing: { kind: "loading" } }))).toEqual({ kind: "idle" });
  expect(headline(quiet({ listing: { kind: "failed" } }))).toEqual({ kind: "idle" });
});

test("an upload runs while a new Mac waits: the headline is the Mac, and the upload stays in the list", () => {
  const upload = progress({ id: "u" });
  const request = approvalRequest();

  const result = headline(quiet({ approvals: [request], transfers: [upload] }));

  expect(result).toEqual({ kind: "approval", request });
});
