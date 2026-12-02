import { useCallback, useState } from "react";
import { loadSort, nextSort, saveSort, type Sort, type SortKey } from "@/lib/sort";

/** The list's sort, remembered across launches: `choose` applies a click on a column header. */
export function useSort() {
  const [sort, setSort] = useState<Sort>(loadSort);

  const choose = useCallback((key: SortKey) => {
    setSort((current) => {
      const next = nextSort(current, key);
      saveSort(next);
      return next;
    });
  }, []);

  return { sort, choose };
}
