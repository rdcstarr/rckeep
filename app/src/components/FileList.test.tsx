import { render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import FileList from "@/components/FileList";

afterEach(() => vi.restoreAllMocks());

/** Renders a one-row archive list with the date column. */
function list() {
  return render(
    <FileList
      rows={[{ name: "coded-by-ema.zip", kind: "file", size: 3600, uploaded: "2026-12-03T10:06:00Z" }]}
      selected={null}
      sort={{ key: "uploaded", direction: "desc" }}
      keys={["name", "uploaded", "size"]}
      onSort={() => {}}
      onSelect={() => {}}
      onActivate={() => {}}
      onSpace={() => {}}
      wrap={(_, item) => item}
    />,
  );
}

test("the header leaves free the width the rows' scrollbar takes, so its columns stay over theirs", () => {
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(960);
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(947);
  list();

  const header = screen.getAllByRole("row")[0] as HTMLElement;
  expect(header.style.paddingRight).toBe("13px");
});

test("with a scrollbar that takes no room the header ends where the rows do", () => {
  list();

  const header = screen.getAllByRole("row")[0] as HTMLElement;
  expect(header.style.paddingRight).toBe("0px");
});
