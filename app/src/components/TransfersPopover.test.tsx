import { fireEvent, render, screen } from "@testing-library/react";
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
  open([transfer({ bytes: 1_200_000_000, totalBytes: 4_800_000_000, etaSeconds: 3360 })]);

  expect(screen.getByText("taxes-2024")).toBeTruthy();
  expect(screen.getByText("1.2 GB of 4.8 GB — 56 min left")).toBeTruthy();
  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("25");
});

test("the check keeps the bar full instead of emptying it, in the row and in the toolbar ring", () => {
  open([transfer({ step: "verifying", bytes: 0, totalBytes: 4_800_000_000 })]);

  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("100");
  const ring = screen.getByRole("button", { name: "Transfers" }).querySelectorAll("circle")[1];
  expect(Number(ring.getAttribute("stroke-dashoffset"))).toBe(0);
});

test("a waiting transfer shows an empty bar", () => {
  open([transfer({ step: "queued", bytes: 0, totalBytes: 0 })]);

  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("0");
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
