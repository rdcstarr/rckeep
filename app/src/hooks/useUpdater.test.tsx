import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { CHECK_EVERY_MS, LOCK_RETRY_MS, useUpdater } from "@/hooks/useUpdater";
import { setUpdater, type UpdateEvent } from "@/lib/updater";
import { fakeUpdater } from "@/test/updater";

afterEach(() => vi.useRealTimers());

test("a newer release is offered with its version", async () => {
  fakeUpdater("0.2.1");
  const { result } = renderHook(() => useUpdater(false));

  await waitFor(() => expect(result.current.state).toEqual({ kind: "available" }));
  expect(result.current.version).toBe("0.2.1");
});

test("nothing is shown when this is the latest version", async () => {
  const fake = fakeUpdater(null);
  const { result } = renderHook(() => useUpdater(false));

  await waitFor(() => expect(fake.checks).toBe(1));
  expect(result.current.state).toEqual({ kind: "idle" });
  expect(result.current.version).toBeNull();
});

test("an unreachable release server is silent and the next check still runs", async () => {
  vi.useFakeTimers();
  const fake = fakeUpdater(new Error("network unreachable"));
  const { result } = renderHook(() => useUpdater(false));

  await act(async () => {});
  expect(fake.checks).toBe(1);
  expect(result.current.state).toEqual({ kind: "idle" });

  await act(async () => vi.advanceTimersByTimeAsync(CHECK_EVERY_MS));
  expect(fake.checks).toBe(2);
  expect(result.current.state).toEqual({ kind: "idle" });
});

test("it checks again every six hours", async () => {
  vi.useFakeTimers();
  const fake = fakeUpdater(null);
  renderHook(() => useUpdater(false));

  await act(async () => {});
  await act(async () => vi.advanceTimersByTimeAsync(CHECK_EVERY_MS * 2));

  expect(fake.checks).toBe(3);
});

test("installing is refused while a transfer is queued or running, and works once it ends", async () => {
  const fake = fakeUpdater("0.2.1");
  const { result, rerender } = renderHook(({ blocked }) => useUpdater(blocked), { initialProps: { blocked: true } });
  await waitFor(() => expect(result.current.state.kind).toBe("available"));

  await act(async () => result.current.install());
  expect(fake.installs).toBe(0);
  expect(result.current.state).toEqual({ kind: "available" });

  rerender({ blocked: false });
  await act(async () => result.current.install());
  expect(fake.installs).toBe(1);
});

test("the download reports its percent, then installs and restarts", async () => {
  let emit: (event: UpdateEvent) => void = () => {};
  let finish: () => void = () => {};
  let relaunched = 0;
  setUpdater({
    version: async () => "0.2.0",
    beginUpdate: async () => true,
    endUpdate: async () => {},
    relaunch: async () => {
      relaunched += 1;
    },
    check: async () => ({
      version: "0.2.1",
      downloadAndInstall: (onEvent) => {
        emit = onEvent;
        return new Promise<void>((resolve) => (finish = resolve));
      },
    }),
  });
  const { result } = renderHook(() => useUpdater(false));
  await waitFor(() => expect(result.current.state.kind).toBe("available"));

  act(() => void result.current.install());
  await waitFor(() => expect(result.current.state).toEqual({ kind: "downloading", percent: null }));
  act(() => emit({ event: "Started", data: { contentLength: 200 } }));
  act(() => emit({ event: "Progress", data: { chunkLength: 50 } }));
  expect(result.current.state).toEqual({ kind: "downloading", percent: 25 });
  act(() => emit({ event: "Progress", data: { chunkLength: 150 } }));
  expect(result.current.state).toEqual({ kind: "downloading", percent: 100 });

  await act(async () => finish());
  expect(result.current.state).toEqual({ kind: "installing" });
  expect(relaunched).toBe(1);
});

test("a signature failure is reported as not verified, keeps the app running and can be retried", async () => {
  const fake = fakeUpdater("0.2.1");
  fake.script.error = new Error("signature verification failed");
  const { result } = renderHook(() => useUpdater(false));
  await waitFor(() => expect(result.current.state.kind).toBe("available"));

  await act(async () => result.current.install());
  expect(result.current.state).toEqual({ kind: "failed", reason: "unverified" });
  expect(fake.relaunched).toBe(0);

  fake.script.error = undefined;
  await act(async () => result.current.install());
  expect(fake.relaunched).toBe(1);
});

test("any other failure is a plain failure", async () => {
  const fake = fakeUpdater("0.2.1");
  fake.script.error = new Error("disk full");
  const { result } = renderHook(() => useUpdater(false));
  await waitFor(() => expect(result.current.state.kind).toBe("available"));

  await act(async () => result.current.install());

  expect(result.current.state).toEqual({ kind: "failed", reason: "other" });
});

test("a manual check says what it found", async () => {
  fakeUpdater(null);
  const { result, rerender } = renderHook(() => useUpdater(false));
  expect(await act(async () => result.current.check())).toBe("upToDate");

  fakeUpdater(new Error("offline"));
  rerender();
  expect(await act(async () => result.current.check())).toBe("unreachable");

  fakeUpdater("0.2.1");
  rerender();
  expect(await act(async () => result.current.check())).toBe("available");
  expect(result.current.version).toBe("0.2.1");
});

test("the backend refusing the lock keeps the install blocked and downloads nothing", async () => {
  const fake = fakeUpdater("0.2.1");
  fake.lockRefused = true;
  const { result } = renderHook(() => useUpdater(false));
  await waitFor(() => expect(result.current.state.kind).toBe("available"));
  expect(result.current.blocked).toBe(false);

  await act(async () => result.current.install());

  expect(fake.begins).toBe(1);
  expect(fake.installs).toBe(0);
  expect(fake.relaunched).toBe(0);
  expect(result.current.state).toEqual({ kind: "available" });
  expect(result.current.blocked).toBe(true);
  // While blocked, a second click does not even ask the backend again.
  await act(async () => result.current.install());
  expect(fake.begins).toBe(1);
});

test("a refused lock is tried again after a while", async () => {
  vi.useFakeTimers();
  const fake = fakeUpdater("0.2.1");
  fake.lockRefused = true;
  const { result } = renderHook(() => useUpdater(false));
  await act(async () => {});
  await act(async () => result.current.install());
  expect(result.current.blocked).toBe(true);

  fake.lockRefused = false;
  await act(async () => vi.advanceTimersByTimeAsync(LOCK_RETRY_MS));
  expect(result.current.blocked).toBe(false);
  await act(async () => result.current.install());
  expect(fake.installs).toBe(1);
  expect(fake.relaunched).toBe(1);
});

test("a failed install releases the lock, and a retry takes it again", async () => {
  const fake = fakeUpdater("0.2.1");
  fake.script.error = new Error("disk full");
  const { result } = renderHook(() => useUpdater(false));
  await waitFor(() => expect(result.current.state.kind).toBe("available"));

  await act(async () => result.current.install());
  expect(result.current.state).toEqual({ kind: "failed", reason: "other" });
  expect(fake.begins).toBe(1);
  expect(fake.ends).toBe(1);

  fake.script.error = undefined;
  await act(async () => result.current.install());
  expect(fake.begins).toBe(2);
});

test("a successful install relaunches and keeps the lock until the app exits", async () => {
  const fake = fakeUpdater("0.2.1");
  const { result } = renderHook(() => useUpdater(false));
  await waitFor(() => expect(result.current.state.kind).toBe("available"));

  await act(async () => result.current.install());

  expect(fake.begins).toBe(1);
  expect(fake.relaunched).toBe(1);
  expect(fake.ends).toBe(0);
});
