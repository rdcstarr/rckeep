import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import TransfersPopover from "@/components/TransfersPopover";
import type { TransferProgress } from "@/lib/api";
import { mockBackend } from "@/test/backend";

/** A transfer with sensible defaults, overridden per test. */
function transfer(overrides: Partial<TransferProgress>): TransferProgress {
  return {
    id: "t1",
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

/** Renders the popover already open. */
function open(transfers: TransferProgress[], onClear = () => {}) {
  return render(<TransfersPopover transfers={transfers} open onOpenChange={() => {}} onClear={onClear} />);
}

test("a running transfer shows its sizes, time left and a progress bar", () => {
  open([transfer({ bytes: 1_200_000_000, totalBytes: 4_800_000_000, percent: 25, etaSeconds: 3360 })]);

  expect(screen.getByText("taxes-2024")).toBeTruthy();
  expect(screen.getByText("1.2 GB of 4.8 GB — 56 min left")).toBeTruthy();
  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("25");
});

/** The toolbar ring's filled share, 0 to 100, read off its dash offset. */
function ringPercent(): number {
  const ring = screen.getByRole("button", { name: "Transfers" }).querySelectorAll("circle")[1];
  return Math.round((1 - Number(ring.getAttribute("stroke-dashoffset")) / Number(ring.getAttribute("stroke-dasharray"))) * 100);
}

test("the bar is the same element and does not go back when the transfer moves from uploading to verifying", () => {
  const { rerender } = open([transfer({ step: "uploading", percent: 50 })]);
  const bar = screen.getByRole("progressbar");
  expect(bar.getAttribute("aria-valuenow")).toBe("50");

  rerender(<TransfersPopover transfers={[transfer({ step: "verifying", percent: 50, measured: false })]} open onOpenChange={() => {}} onClear={() => {}} />);

  expect(screen.getByRole("progressbar")).toBe(bar);
  expect(bar.getAttribute("aria-valuenow")).toBe("50");
});

test("a pass without a reading pulses the bar and a measured one does not", () => {
  const { rerender } = open([transfer({ step: "verifying", percent: 60, measured: false })]);
  expect(screen.getByRole("progressbar").className).toContain("motion-safe:animate-pulse");

  rerender(<TransfersPopover transfers={[transfer({ step: "verifying", percent: 70, measured: true })]} open onOpenChange={() => {}} onClear={() => {}} />);
  expect(screen.getByRole("progressbar").className).not.toContain("animate-pulse");
});

test("the ring weights each running transfer by its size, and a waiting one adds nothing", () => {
  open([
    transfer({ id: "big", percent: 50, size: 40_000_000_000 }),
    transfer({ id: "small", percent: 25, size: 10_000_000_000 }),
    transfer({ id: "waiting", step: "queued", percent: 0, size: 50_000_000_000 }),
  ]);

  expect(ringPercent()).toBe(45);
});

test("there is no ring while every transfer waits", () => {
  open([transfer({ step: "queued", percent: 0 })]);

  expect(screen.getByRole("button", { name: "Transfers" }).querySelectorAll("circle")).toHaveLength(0);
});

test("a waiting transfer shows an empty bar", () => {
  open([transfer({ step: "queued", bytes: 0, totalBytes: 0 })]);

  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("0");
});

test("a transfer that is preparing says so, and so does a conversion", () => {
  const { rerender } = open([transfer({ step: "preparing" })]);
  expect(screen.getByText("Preparing")).toBeTruthy();

  rerender(<TransfersPopover transfers={[transfer({ kind: "convert", step: "preparing" })]} open onOpenChange={() => {}} onClear={() => {}} />);
  expect(screen.getByText("Converting: preparing")).toBeTruthy();
});

test("a verified upload says so", () => {
  open([transfer({ step: "done", bytes: 100 })]);

  expect(screen.getByText("Uploaded and verified")).toBeTruthy();
  expect(screen.queryByRole("progressbar")).toBeNull();
  expect(screen.queryByRole("button", { name: "Cancel" })).toBeNull();
});

test("a failed transfer shows its error", () => {
  open([transfer({ step: "failed", error: "The stored copy does not match the original." })]);

  expect(screen.getByText("Failed: The stored copy does not match the original.")).toBeTruthy();
});

test("the stop button cancels the running transfer", () => {
  const calls = mockBackend({ cancel_transfer: () => null });
  open([transfer({ id: "abc", bytes: 10 })]);

  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));

  expect(calls.find((call) => call.command === "cancel_transfer")?.args).toEqual({ id: "abc" });
});

test("a transfer being cancelled says so, greys and pulses its bar and cannot be stopped again", () => {
  open([transfer({ bytes: 10, percent: 40, cancelling: true })]);

  expect(screen.getByText("Cancelling…")).toBeTruthy();
  expect(screen.queryByText("Uploading")).toBeNull();
  expect((screen.getByRole("button", { name: "Cancel" }) as HTMLButtonElement).disabled).toBe(true);
  const bar = screen.getByRole("progressbar");
  expect(bar.getAttribute("aria-valuenow")).toBe("40");
  expect(bar.className).toContain("motion-safe:animate-pulse");
  expect(bar.querySelector("[data-slot=progress-indicator]")?.className).toContain("bg-muted-foreground");
});

test("pressing the stop button disables it, and only the backend's event says Cancelling", async () => {
  const cancelled = vi.fn(() => null);
  mockBackend({ cancel_transfer: cancelled });
  open([transfer({ id: "abc", bytes: 10 })]);

  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));

  await waitFor(() => expect(cancelled).toHaveBeenCalled());
  expect((screen.getByRole("button", { name: "Cancel" }) as HTMLButtonElement).disabled).toBe(true);
  // A transfer past the point where a cancel is heeded never says so, so the press alone does not either.
  expect(screen.queryByText("Cancelling…")).toBeNull();
});

test("a finished cancelled transfer says Cancelled even if its event still says cancelling", () => {
  open([transfer({ step: "cancelled", cancelling: true })]);

  expect(screen.getByText("Cancelled")).toBeTruthy();
  expect(screen.queryByText("Cancelling…")).toBeNull();
});

test("Clear list appears once something finished and clears it", () => {
  const onClear = vi.fn();
  open([transfer({ id: "a", step: "cancelled" }), transfer({ id: "b", bytes: 10 })], onClear);

  expect(screen.getByText("Cancelled")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Clear list" }));

  expect(onClear).toHaveBeenCalled();
});

test("without a finished transfer there is no Clear list", () => {
  open([transfer({ bytes: 10 })]);

  expect(screen.queryByRole("button", { name: "Clear list" })).toBeNull();
});

test("the toolbar button is absent without transfers", () => {
  render(<TransfersPopover transfers={[]} open={false} onOpenChange={() => {}} onClear={() => {}} />);

  expect(screen.queryByRole("button", { name: "Transfers" })).toBeNull();
});

test("a rename shows its step and then that it is renamed", () => {
  const { rerender } = open([transfer({ kind: "rename", name: "facturi-firma", step: "moving" })]);
  expect(screen.getByText("Renaming…")).toBeTruthy();

  rerender(<TransfersPopover transfers={[transfer({ kind: "rename", name: "facturi-firma", step: "done" })]} open onOpenChange={() => {}} onClear={() => {}} />);
  expect(screen.getByText("Renamed")).toBeTruthy();
});

test("an upload that replaces an archive says so while the new one takes the old one's place", () => {
  open([transfer({ kind: "upload", name: "poze", step: "moving" })]);

  expect(screen.getByText("Replacing…")).toBeTruthy();
  expect(screen.queryByText("Renaming…")).toBeNull();
});

test.each([
  ["downloading", "Converting: downloading"],
  ["zipping", "Converting: zipping"],
  ["unpacking", "Converting: unpacking"],
  ["uploading", "Converting: uploading"],
  ["verifying", "Converting: verifying"],
] as const)("a conversion in its %s step says %s", (step, text) => {
  open([transfer({ kind: "convert", name: "poze.zip", step, totalBytes: 0 })]);

  expect(screen.getByText(text)).toBeTruthy();
});

test("a conversion that moves data also shows the sizes, and a finished one says converted and verified", () => {
  const { rerender } = open([transfer({ kind: "convert", step: "uploading", bytes: 1_200_000_000, totalBytes: 4_800_000_000, etaSeconds: 60 })]);
  expect(screen.getByText("Converting: uploading — 1.2 GB of 4.8 GB — 1 min left")).toBeTruthy();

  rerender(<TransfersPopover transfers={[transfer({ kind: "convert", step: "done" })]} open onOpenChange={() => {}} onClear={() => {}} />);
  expect(screen.getByText("Converted and verified")).toBeTruthy();
});
