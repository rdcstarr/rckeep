import { collator } from "@/lib/intl";

/** What the sortable lists need of a row: archives and the entries inside them both fit. */
export interface SortableRow {
  name: string;
  kind: "file" | "folder";
  size: number;
  uploaded?: string;
}

export type SortKey = "name" | "size" | "uploaded";
export type SortDirection = "asc" | "desc";

/** The column the list is ordered by and which way. */
export interface Sort {
  key: SortKey;
  direction: SortDirection;
}

/** The order before the owner ever chooses one: upload date, newest first. */
export const DEFAULT_SORT: Sort = { key: "uploaded", direction: "desc" };

/** Where the chosen sort is kept in the window's local storage. */
const STORAGE_KEY = "rckeep.sort";

/** Gives the sort after a click on a header: a new column starts ascending, the same column flips. */
export function nextSort(current: Sort, key: SortKey): Sort {
  if (current.key !== key) return { key, direction: "asc" };
  return { key, direction: current.direction === "asc" ? "desc" : "asc" };
}

/** Orders rows by the sort; names compare as numbers-aware text in the interface language, and folders can be kept first. */
export function sortRows<T extends SortableRow>(rows: T[], sort: Sort, language: string, foldersFirst = false): T[] {
  const names = collator(language, { numeric: true, sensitivity: "base" });
  const sign = sort.direction === "asc" ? 1 : -1;
  const compare = {
    name: (a: T, b: T) => names.compare(a.name, b.name),
    size: (a: T, b: T) => a.size - b.size,
    uploaded: (a: T, b: T) => Date.parse(a.uploaded ?? "") - Date.parse(b.uploaded ?? ""),
  }[sort.key];
  const group = (row: T) => (foldersFirst && row.kind === "file" ? 1 : 0);

  return [...rows].sort((a, b) => group(a) - group(b) || sign * compare(a, b) || names.compare(a.name, b.name));
}

/** Reads the remembered sort, falling back to the default when nothing valid is stored. */
export function loadSort(): Sort {
  try {
    const stored = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null");
    const keyOk = ["name", "size", "uploaded"].includes(stored?.key);
    const directionOk = ["asc", "desc"].includes(stored?.direction);
    return keyOk && directionOk ? { key: stored.key, direction: stored.direction } : DEFAULT_SORT;
  } catch {
    return DEFAULT_SORT;
  }
}

/** Remembers the sort across launches. */
export function saveSort(sort: Sort): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(sort));
  } catch {
    // Storage can be unavailable; the sort then only lasts for this launch.
  }
}
