/** Lower-cases text and strips its diacritics, so "Grecia" finds "grécia" and "ăâîșț" match "aaist". */
export function normalizeForSearch(text: string): string {
  return text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
}

/** Keeps the rows whose name contains the query, ignoring case and diacritics; an empty query keeps them all. */
export function filterByName<T extends { name: string }>(rows: T[], query: string): T[] {
  const needle = normalizeForSearch(query.trim());
  if (needle === "") return rows;
  return rows.filter((row) => normalizeForSearch(row.name).includes(needle));
}
