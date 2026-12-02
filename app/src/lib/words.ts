import { BIP39_WORDS } from "@/lib/wordlist";

const WORD_SET: ReadonlySet<string> = new Set(BIP39_WORDS);

/** Splits typed or pasted words on spaces, commas and line breaks and folds them to lower case. */
export function parseWords(text: string): string[] {
  return text
    .toLowerCase()
    .split(/[\s,]+/)
    .filter((word) => word !== "");
}

/** The 1-based position of the first word that is not on the BIP39 list, or null when every word is. */
export function firstUnknownWord(words: string[]): number | null {
  const index = words.findIndex((word) => !WORD_SET.has(word));
  return index === -1 ? null : index + 1;
}
