import { render, waitFor } from "@testing-library/react";
import { beforeEach, expect, test } from "vitest";
import { FileIcon, SymbolIcon } from "@/components/NativeIcons";
import { clearNativeCache } from "@/lib/native";
import { mockBackend } from "@/test/backend";

beforeEach(() => clearNativeCache());

test("a file icon falls back to the flat SVG when macOS has no artwork", async () => {
  const calls = mockBackend({ file_icon: () => null });
  const { container } = render(<FileIcon kind="file" name="plan.pdf" />);

  await waitFor(() => expect(calls.some((call) => call.command === "file_icon")).toBe(true));
  expect(container.querySelector("svg")).not.toBeNull();
  expect(container.querySelector("img")).toBeNull();
});

test("a file icon also falls back when the request fails", async () => {
  mockBackend({
    file_icon: () => {
      throw new Error("no AppKit");
    },
  });
  const { container } = render(<FileIcon kind="folder" name="facturi" />);

  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(container.querySelector("svg")).not.toBeNull();
});

test("a file icon asks for the folder or the extension and shows the picture it gets", async () => {
  const calls = mockBackend({ file_icon: (args) => `data:image/png;base64,${args.kind}` });
  const { container } = render(
    <>
      <FileIcon kind="folder" name="facturi" size={16} />
      <FileIcon kind="file" name="Plan.PDF" size={32} />
    </>,
  );

  await waitFor(() => expect(container.querySelectorAll("img")).toHaveLength(2));
  const images = [...container.querySelectorAll("img")];
  expect(images.map((image) => image.getAttribute("src"))).toEqual(["data:image/png;base64,folder", "data:image/png;base64,pdf"]);
  expect(images[1].getAttribute("width")).toBe("32");
  expect(calls.filter((call) => call.command === "file_icon").map((call) => call.args)).toEqual([
    { kind: "folder", size: 16 },
    { kind: "pdf", size: 32 },
  ]);
});

test("the same artwork is requested once however many rows use it", async () => {
  const calls = mockBackend({ file_icon: () => "data:image/png;base64,x" });
  const { container } = render(
    <>
      <FileIcon kind="file" name="a.pdf" />
      <FileIcon kind="file" name="b.pdf" />
      <FileIcon kind="file" name="c.pdf" />
    </>,
  );

  await waitFor(() => expect(container.querySelectorAll("img")).toHaveLength(3));
  expect(calls.filter((call) => call.command === "file_icon")).toHaveLength(1);
});

test("a symbol shows its fallback when macOS has none, and a coloured mask when it has", async () => {
  mockBackend({ symbol: () => null });
  const fallback = render(<SymbolIcon name="trash" fallback={<i data-testid="fallback" />} />);
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(fallback.getByTestId("fallback")).toBeTruthy();
  fallback.unmount();

  clearNativeCache();
  const calls = mockBackend({ symbol: () => "data:image/png;base64,sym" });
  const masked = render(<SymbolIcon name="trash" size={17} weight="medium" fallback={<i data-testid="fallback" />} />);

  await waitFor(() => expect(masked.container.querySelector("[data-symbol=trash]")).not.toBeNull());
  const span = masked.container.querySelector("[data-symbol=trash]") as HTMLElement;
  expect(span.style.maskImage).toContain("data:image/png;base64,sym");
  expect(span.className).toContain("bg-current");
  expect(masked.queryByTestId("fallback")).toBeNull();
  expect(calls.find((call) => call.command === "symbol")?.args).toEqual({ name: "trash", size: 17, weight: "medium" });
});
