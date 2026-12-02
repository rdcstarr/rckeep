import { act, render, screen } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import App from "@/App";
import { APPROVALS_EVERY_MS } from "@/hooks/useApprovals";
import { APPROVALS_EVENT, type ApprovalRequest } from "@/lib/accountApi";
import { signedIn } from "@/test/account";
import { mockBackend, type Call } from "@/test/backend";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));

// What the Tauri window says about itself, steered by the tests.
const windowState = { visible: true, minimized: false };
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    isVisible: async () => windowState.visible,
    isMinimized: async () => windowState.minimized,
    onFocusChanged: async () => () => {},
  }),
}));

const WAITING: ApprovalRequest = {
  id: "request-1",
  name: "Ana's MacBook Air",
  createdAt: new Date().toISOString(),
  expiresAt: new Date(Date.now() + 600_000).toISOString(),
  mismatch: false,
  failedTries: 0,
  state: "waiting",
  answeredHere: false,
};

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  windowState.visible = true;
  windowState.minimized = false;
});
afterEach(() => vi.useRealTimers());

/** How many times the Mac asked for the waiting requests. */
function asked(calls: Call[]) {
  return calls.filter((call) => call.command === "account_approvals").length;
}

test("a window hidden to the menu bar or minimised does not ask, though the page still says it is visible", async () => {
  const calls = mockBackend({
    stage: () => "ready",
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => signedIn(),
    account_approvals: () => [],
  });
  render(<App />);
  await act(async () => {
    await vi.advanceTimersByTimeAsync(100);
  });
  const before = asked(calls);
  windowState.minimized = true;

  await act(async () => {
    await vi.advanceTimersByTimeAsync(APPROVALS_EVERY_MS * 3);
  });

  expect(asked(calls)).toBe(before);
  windowState.minimized = false;
  windowState.visible = false;
  await act(async () => {
    await vi.advanceTimersByTimeAsync(APPROVALS_EVERY_MS * 3);
  });
  expect(asked(calls)).toBe(before);
});

test("an answer to a poll that started before a newer event is dropped, so a request that left does not come back", async () => {
  let release: (requests: ApprovalRequest[]) => void = () => {};
  let polls = 0;
  mockBackend({
    stage: () => "ready",
    saved_connection: () => ({ address: "https://s3.example.com", bucket: "b", accessKeyId: "GK1" }),
    list_archives: () => [],
    account_state: () => signedIn(),
    account_approvals: () => {
      polls += 1;
      if (polls === 1) return [];
      return new Promise((resolve) => (release = resolve));
    },
  });
  render(<App />);
  await act(async () => {
    await vi.advanceTimersByTimeAsync(100);
  });
  // The second poll is slow and carries the old list.
  await act(async () => {
    await vi.advanceTimersByTimeAsync(APPROVALS_EVERY_MS + 100);
  });
  expect(polls).toBe(2);

  await act(async () => {
    await emit(APPROVALS_EVENT, []);
  });
  await act(async () => release([WAITING]));

  expect(screen.queryByRole("dialog")).toBeNull();
});
