import type { ApprovalRequest } from "@/lib/accountApi";
import type { TransferProgress } from "@/lib/api";

/** A transfer as the backend lists it, running an upload unless a test says otherwise. */
export function progress(overrides: Partial<TransferProgress> & Pick<TransferProgress, "id">): TransferProgress {
  return {
    kind: "upload",
    name: "taxes-2024",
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

/** A new Mac waiting to be approved, asked a minute ago. */
export function approvalRequest(overrides: Partial<ApprovalRequest> = {}): ApprovalRequest {
  return {
    id: "request-1",
    name: "Ana's MacBook Air",
    createdAt: new Date(Date.now() - 60_000).toISOString(),
    expiresAt: new Date(Date.now() + 600_000).toISOString(),
    mismatch: false,
    failedTries: 0,
    state: "waiting",
    answeredHere: false,
    ...overrides,
  };
}
