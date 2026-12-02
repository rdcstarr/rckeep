import { describe, expect, test } from "vitest";
import { displayName, splitName } from "@/lib/entryName";

const MARK = "\uFFFD";

describe("displayName", () => {
  test("a character that reverses the writing is shown as a mark", () => {
    expect(displayName("invoice-\u202Efdp.terminal")).toBe(`invoice-${MARK}fdp.terminal`);
    expect(displayName("\u2066..\u2069")).toBe(`${MARK}..${MARK}`);
  });

  test.each([
    ["a control character", "a\u0007b"],
    ["a zero-width space", "a\u200Bb"],
    ["a soft hyphen", "a\u00ADb"],
    ["a byte order mark", "a\uFEFFb"],
    ["a line separator", "a\u2028b"],
    ["a paragraph separator", "a\u2029b"],
    ["a Hangul filler", "a\u115Fb"],
    ["a Hangul jungseong filler", "a\u1160b"],
    ["a Hangul letter filler", "a\u3164b"],
    ["a halfwidth Hangul filler", "a\uFFA0b"],
    ["a braille blank", "a\u2800b"],
    ["a tag character", "a\u{E0041}b"],
  ])("%s is shown as a mark", (_, name) => {
    expect(displayName(name)).toBe(`a${MARK}b`);
  });

  test.each([
    ["Romanian letters", "Ștefan-țară-înșiră.pdf"],
    ["Hebrew letters", "שלום עולם.txt"],
    ["Persian text with a zero-width non-joiner", "می\u200Cخواهم.txt"],
    ["an emoji joined with a zero-width joiner", "family-👨\u200D👩\u200D👧.png"],
    ["spaces", "  two  spaces  .txt"],
    ["an empty name", ""],
  ])("%s stays unchanged", (_, name) => {
    expect(displayName(name)).toBe(name);
  });
});

describe("splitName", () => {
  test("a name of 24 code points or less is all head", () => {
    expect(splitName("notes.txt")).toEqual({ head: "notes.txt", tail: "" });
    expect(splitName("a".repeat(24))).toEqual({ head: "a".repeat(24), tail: "" });
    expect(splitName("😀".repeat(24))).toEqual({ head: "😀".repeat(24), tail: "" });
  });

  test("a long name keeps its extension and four code points before it", () => {
    const name = `${"a".repeat(300 - 9)}.terminal`;

    const { head, tail } = splitName(name);

    expect(tail).toBe("aaaa.terminal");
    expect(head).toBe("a".repeat(300 - 9 - 4));
    expect(head + tail).toBe(name);
  });

  test("a tail is never longer than 16 code points", () => {
    expect(splitName(`${"a".repeat(40)}.verylongext`).tail).toBe("aaaa.verylongext");
    expect(splitName(`${"a".repeat(40)}.extensionthatislong`).tail).toBe("ensionthatislong");
  });

  test("an extension of 200 characters is cut to the last 16 code points of the name", () => {
    const name = `report.${"x".repeat(199)}`;

    const { head, tail } = splitName(name);

    expect(tail).toBe("x".repeat(16));
    expect(head + tail).toBe(name);
  });

  test("a long name with no extension keeps its last 8 code points", () => {
    for (const name of ["b".repeat(40), `.${"b".repeat(40)}`, `${"b".repeat(40)}.`]) {
      const { head, tail } = splitName(name);

      expect(Array.from(tail)).toHaveLength(8);
      expect(head + tail).toBe(name);
    }
  });

  test("an emoji is never cut in two, at the end or before the extension", () => {
    for (const name of ["😀".repeat(30), `${"😀".repeat(30)}.png`, `${"😀".repeat(30)}.p😀g`]) {
      const { head, tail } = splitName(name);

      expect(head + tail).toBe(name);
      expect(head).toBe(Array.from(head).join(""));
      expect(tail).toBe(Array.from(tail).join(""));
      expect(head).not.toMatch(/[\uD800-\uDBFF]$/);
      expect(tail).not.toMatch(/^[\uDC00-\uDFFF]/);
    }
    expect(splitName(`${"😀".repeat(30)}.png`).tail).toBe("😀😀😀😀.png");
  });
});
