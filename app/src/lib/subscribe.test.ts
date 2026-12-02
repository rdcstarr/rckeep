import { describe, expect, it, vi } from "vitest";
import { subscribe } from "@/lib/subscribe";

describe("subscribe", () => {
  it("stops the listener when the cleanup runs after it attached", async () => {
    const stop = vi.fn();
    const cleanup = subscribe(Promise.resolve(stop));
    await Promise.resolve();
    expect(stop).not.toHaveBeenCalled();
    cleanup();
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("stops the listener as soon as it attaches when the cleanup ran first", async () => {
    const stop = vi.fn();
    let attach: (stop: () => void) => void = () => {};
    const cleanup = subscribe(new Promise<() => void>((resolve) => (attach = resolve)));
    cleanup();
    expect(stop).not.toHaveBeenCalled();
    attach(stop);
    await Promise.resolve();
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("swallows a listener that could not attach", async () => {
    const cleanup = subscribe(Promise.reject(new Error("no event bus")));
    await Promise.resolve();
    expect(cleanup).not.toThrow();
  });
});
