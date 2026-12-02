import { expect, test } from "vitest";
import { BIP39_WORDS } from "@/lib/wordlist";
import { firstUnknownWord, parseWords } from "@/lib/words";

test("the bundled word list is the 2048 words of BIP39 and nothing else", () => {
  expect(BIP39_WORDS).toHaveLength(2048);
  expect(new Set(BIP39_WORDS).size).toBe(2048);
  expect(BIP39_WORDS.slice(0, 3)).toEqual(["abandon", "ability", "able"]);
  expect(BIP39_WORDS[BIP39_WORDS.length - 1]).toBe("zoo");
  // The official list is in alphabetical order and no word is longer than eight letters.
  expect([...BIP39_WORDS].sort()).toEqual([...BIP39_WORDS]);
  expect(Math.max(...BIP39_WORDS.map((word) => word.length))).toBe(8);
});

test("words are split on spaces, commas and line breaks and folded to lower case", () => {
  expect(parseWords("Ocean,  MAPLE\nriver\t candle,forest ,anchor\n")).toEqual([
    "ocean",
    "maple",
    "river",
    "candle",
    "forest",
    "anchor",
  ]);
  expect(parseWords("  \n ")).toEqual([]);
});

test("the first word that is not on the list is named by its 1-based position", () => {
  expect(firstUnknownWord(["ocean", "maple", "rivar", "candle"])).toBe(3);
  expect(firstUnknownWord(["abandon", "zoo"])).toBeNull();
  expect(firstUnknownWord([])).toBeNull();
});
