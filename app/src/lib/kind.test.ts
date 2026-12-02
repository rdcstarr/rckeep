import i18n from "i18next";
import { expect, test } from "vitest";
import { kindLabel } from "@/lib/kind";

const ro = i18n.getFixedT("ro");
const en = i18n.getFixedT("en");

test("Finder's kind text by type, in both languages", () => {
  expect(kindLabel("folder", "facturi", ro)).toBe("Folder");
  expect(kindLabel("file", "poze.zip", ro)).toBe("Arhivă ZIP");
  expect(kindLabel("file", "contract.PDF", ro)).toBe("Document PDF");
  expect(kindLabel("file", "plaja.png", ro)).toBe("Imagine PNG");
  expect(kindLabel("file", "plaja.JPG", ro)).toBe("Imagine JPEG");
  expect(kindLabel("file", "notite.txt", ro)).toBe("Text");
  expect(kindLabel("file", "film.mov", ro)).toBe("Film");
  expect(kindLabel("file", "cantec.mp3", ro)).toBe("Audio");
  expect(kindLabel("file", "plaja.png", en)).toBe("PNG image");
  expect(kindLabel("file", "film.mov", en)).toBe("Movie");
});

test("a file of no known type names its extension in capitals, a file with none is a Document", () => {
  expect(kindLabel("file", "backup.tar", ro)).toBe("Fișier TAR");
  expect(kindLabel("file", "backup.Tar", en)).toBe("TAR file");
  expect(kindLabel("file", "README", ro)).toBe("Document");
  expect(kindLabel("file", ".hidden", en)).toBe("Document");
  expect(kindLabel("file", "trailing.", en)).toBe("Document");
});

test("an extension that is disguised or long is shown as a mark and cut", () => {
  expect(kindLabel("file", "invoice.te\u202Est", en)).toBe("TE\uFFFDST file");
  expect(kindLabel("file", "invoice.abcdefghijkl", en)).toBe("ABCDEFGHIJKL file");
  expect(kindLabel("file", "invoice.abcdefghijklm", en)).toBe("ABCDEFGHIJKL… file");
  expect(kindLabel("file", `invoice.${"😀".repeat(30)}`, en)).toBe(`${"😀".repeat(12)}… file`);
});
