import { beforeEach, expect, test } from "vitest";
import type { Archive } from "@/lib/api";
import { DEFAULT_SORT, loadSort, nextSort, saveSort, sortRows, type Sort } from "@/lib/sort";

const ARCHIVES: Archive[] = [
  { name: "scans-10", kind: "folder", size: 300, uploaded: "2026-01-02T00:00:00Z" },
  { name: "scans-2", kind: "folder", size: 100, uploaded: "2026-03-01T00:00:00Z" },
  { name: "Backup", kind: "file", size: 200, uploaded: "2026-02-01T00:00:00Z" },
];

/** The names in the order a sort gives them. */
function order(sort: Sort) {
  return sortRows(ARCHIVES, sort, "en").map((archive) => archive.name);
}

beforeEach(() => localStorage.clear());

test("by name, numbers count as numbers and case is ignored", () => {
  expect(order({ key: "name", direction: "asc" })).toEqual(["Backup", "scans-2", "scans-10"]);
  expect(order({ key: "name", direction: "desc" })).toEqual(["scans-10", "scans-2", "Backup"]);
});

test("by size, smallest first and then largest first", () => {
  expect(order({ key: "size", direction: "asc" })).toEqual(["scans-2", "Backup", "scans-10"]);
  expect(order({ key: "size", direction: "desc" })).toEqual(["scans-10", "Backup", "scans-2"]);
});

test("by upload date, oldest first and then newest first", () => {
  expect(order({ key: "uploaded", direction: "asc" })).toEqual(["scans-10", "Backup", "scans-2"]);
  expect(order({ key: "uploaded", direction: "desc" })).toEqual(["scans-2", "Backup", "scans-10"]);
});

test("the default is upload date, newest first", () => {
  expect(DEFAULT_SORT).toEqual({ key: "uploaded", direction: "desc" });
  expect(loadSort()).toEqual(DEFAULT_SORT);
});

test("a new column starts ascending and the same column flips", () => {
  const size = nextSort(DEFAULT_SORT, "size");
  expect(size).toEqual({ key: "size", direction: "asc" });
  expect(nextSort(size, "size")).toEqual({ key: "size", direction: "desc" });
  expect(nextSort({ key: "size", direction: "desc" }, "size")).toEqual({ key: "size", direction: "asc" });
});

test("the choice is kept, and a damaged value falls back to the default", () => {
  saveSort({ key: "name", direction: "desc" });
  expect(loadSort()).toEqual({ key: "name", direction: "desc" });

  localStorage.setItem("rckeep.sort", "{not json");
  expect(loadSort()).toEqual(DEFAULT_SORT);
  localStorage.setItem("rckeep.sort", JSON.stringify({ key: "colour", direction: "asc" }));
  expect(loadSort()).toEqual(DEFAULT_SORT);
});

test("folders can be kept before files whatever the direction", () => {
  const rows = [
    { name: "b.txt", kind: "file" as const, size: 5 },
    { name: "z-folder", kind: "folder" as const, size: 0 },
    { name: "a.txt", kind: "file" as const, size: 9 },
  ];

  expect(sortRows(rows, { key: "name", direction: "asc" }, "en", true).map((row) => row.name)).toEqual(["z-folder", "a.txt", "b.txt"]);
  expect(sortRows(rows, { key: "name", direction: "desc" }, "en", true).map((row) => row.name)).toEqual(["z-folder", "b.txt", "a.txt"]);
});
