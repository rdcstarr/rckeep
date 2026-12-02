import { expect, test } from "vitest";
import { filterByName, normalizeForSearch } from "@/lib/search";

const ROWS = [{ name: "Poze-Vacanță-Grecia" }, { name: "facturi-2022" }, { name: "Școala" }];

test("case and diacritics are ignored on both sides", () => {
  expect(normalizeForSearch("ȘcoalăÎn")).toBe("scoalain");
  expect(filterByName(ROWS, "grecia").map((row) => row.name)).toEqual(["Poze-Vacanță-Grecia"]);
  expect(filterByName(ROWS, "VACANTA").map((row) => row.name)).toEqual(["Poze-Vacanță-Grecia"]);
  expect(filterByName(ROWS, "scoala").map((row) => row.name)).toEqual(["Școala"]);
});

test("the name only needs to contain the text, and an empty search keeps everything", () => {
  expect(filterByName(ROWS, "20").map((row) => row.name)).toEqual(["facturi-2022"]);
  expect(filterByName(ROWS, "  ")).toBe(ROWS);
  expect(filterByName(ROWS, "zzz")).toEqual([]);
});
