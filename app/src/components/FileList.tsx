import { Fragment, useEffect, useRef, useState, type ReactElement, type ReactNode } from "react";
import { ChevronDown, ChevronUp } from "lucide-react";
import { useTranslation } from "react-i18next";
import EntryName from "@/components/EntryName";
import { FileIcon, SymbolIcon } from "@/components/NativeIcons";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { useWindowFocus } from "@/hooks/useWindowFocus";
import { formatFinderDate, formatSize } from "@/lib/format";
import { kindLabel } from "@/lib/kind";
import type { Sort, SortableRow, SortKey } from "@/lib/sort";
import { cn } from "@/lib/utils";

/** The height of a row in points, which the stripe fillers below the last row repeat. */
const ROW_HEIGHT = 20;

/** The grid of a row: icon, name, the upload date for archives, size and kind. */
function columns(withDate: boolean) {
  return cn(
    "grid items-center",
    withDate ? "grid-cols-[16px_minmax(0,1fr)_190px_90px_130px]" : "grid-cols-[16px_minmax(0,1fr)_90px_130px]",
  );
}

interface Props<T extends SortableRow> {
  rows: T[];
  selected: string | null;
  sort: Sort;
  /** The sortable columns after the icon, in order; archives include the upload date. */
  keys: SortKey[];
  onSort: (key: SortKey) => void;
  onSelect: (name: string | null) => void;
  /** Double-click or Enter on a row. */
  onActivate: (row: T) => void;
  /** Space on a row. */
  onSpace: (row: T) => void;
  /** Wraps a row in its right-click menu. */
  wrap: (row: T, item: ReactElement) => ReactElement;
  /** Replaces the name of a row with something else, such as the inline rename field; return null to keep the name. */
  renderName?: (row: T) => ReactNode;
}

/** The column header row of a Finder list: 28pt, a hairline under it, thin separators between columns, the sorted one in semibold. */
function ListHeader({
  keys,
  sort,
  onSort,
  scrollbar = 0,
}: {
  keys: SortKey[];
  sort?: Sort;
  onSort?: (key: SortKey) => void;
  /** The width the rows' scrollbar takes from them, left free at the header's end so its columns stay over theirs. */
  scrollbar?: number;
}) {
  const { t } = useTranslation();
  const withDate = keys.includes("uploaded");
  const cell = "relative flex h-full items-center px-2 before:absolute before:top-1/2 before:left-0 before:h-3.5 before:w-px before:-translate-y-1/2 before:bg-border";

  return (
    <div className="shrink-0 border-b px-2">
      <div role="row" className={cn(columns(withDate), "h-7 pl-2")} style={{ paddingRight: scrollbar }}>
        <span />
        {keys.map((key, index) => {
          const active = sort?.key === key;
          const label = t(`library.columns.${key}`);
          const chevron = active && (
            <SymbolIcon
              name={sort.direction === "asc" ? "chevron.up" : "chevron.down"}
              size={9}
              weight="semibold"
              fallback={sort.direction === "asc" ? <ChevronUp className="size-[9px]" strokeWidth={3} /> : <ChevronDown className="size-[9px]" strokeWidth={3} />}
            />
          );
          return (
            <div
              key={key}
              role="columnheader"
              aria-sort={active ? (sort.direction === "asc" ? "ascending" : "descending") : "none"}
              className={cn(cell, index === 0 && "pl-1.5 before:hidden")}
            >
              <Button
                variant="ghost"
                size="xs"
                disabled={!onSort}
                caption={t("library.sortBy", { column: label })}
                onClick={() => onSort?.(key)}
                className={cn(
                  "h-5 w-full rounded-md px-0 text-xs font-normal text-muted-foreground hover:bg-transparent hover:text-foreground disabled:opacity-100",
                  key === "size" ? "justify-end gap-1.5" : "justify-between",
                  active && "font-semibold text-foreground",
                )}
              >
                {key === "size" && chevron}
                {label}
                {key !== "size" && chevron}
              </Button>
            </div>
          );
        })}
        <div role="columnheader" aria-sort="none" className={cn(cell, "text-xs text-muted-foreground")}>
          {t("library.columns.kind")}
        </div>
      </div>
    </div>
  );
}

/** Measures the list area: how many extra striped rows fit below the last row, and how wide its scrollbar is. */
function useListArea(rowCount: number) {
  const ref = useRef<HTMLDivElement>(null);
  const [height, setHeight] = useState(0);
  const [scrollbar, setScrollbar] = useState(0);

  useEffect(() => {
    const element = ref.current;
    if (!element) return;
    // A scrollbar that takes room (a mouse, or "Always" in the Mac's settings) narrows the rows but not the header above them.
    const measure = () => {
      setHeight(element.clientHeight);
      setScrollbar(element.offsetWidth - element.clientWidth);
    };
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    measure();
    return () => observer.disconnect();
  }, []);

  return { ref, fillers: Math.max(0, Math.ceil(height / ROW_HEIGHT) - rowCount), scrollbar };
}

/** Rows in the manner of Finder's list view: 20pt rows, stripes and selection that share one inset rounded shape, stripes down to the bottom. */
export default function FileList<T extends SortableRow>({ rows, selected, sort, keys, onSort, onSelect, onActivate, onSpace, wrap, renderName }: Props<T>) {
  const { t, i18n } = useTranslation();
  const windowFocused = useWindowFocus();
  const withDate = keys.includes("uploaded");
  const { ref, fillers, scrollbar } = useListArea(rows.length);

  /** Arrows move the selection, Enter activates and Space previews the focused row. */
  function onKeyDown(event: React.KeyboardEvent<HTMLElement>, row: T) {
    if (event.key === "Enter") {
      event.preventDefault();
      onActivate(row);
      return;
    }
    if (event.key === " ") {
      event.preventDefault();
      onSpace(row);
      return;
    }
    const target =
      event.key === "ArrowDown"
        ? event.currentTarget.nextElementSibling
        : event.key === "ArrowUp"
          ? event.currentTarget.previousElementSibling
          : null;
    if (target instanceof HTMLElement) {
      event.preventDefault();
      target.focus();
    }
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <ListHeader keys={keys} sort={sort} onSort={onSort} scrollbar={scrollbar} />
      <div
        ref={ref}
        className="flex min-h-0 flex-1 flex-col overflow-y-auto pt-1"
        // A press on the empty space below the rows, or Escape inside the list, clears the selection.
        onClick={(event) => event.target === event.currentTarget && onSelect(null)}
        onKeyDown={(event) => {
          if (event.key === "Escape" && event.currentTarget.contains(event.target as Node)) onSelect(null);
        }}
      >
        <ul role="listbox" aria-label={t("library.list")} className="shrink-0">
          {rows.map((row, index) => {
            const isSelected = row.name === selected;
            const active = isSelected && windowFocused;
            return (
              <Fragment key={row.name}>
                {wrap(
                  row,
                  <li
                    role="option"
                    aria-selected={isSelected}
                    tabIndex={isSelected || (selected === null && index === 0) ? 0 : -1}
                    onClick={() => onSelect(row.name)}
                    onDoubleClick={() => onActivate(row)}
                    onFocus={() => onSelect(row.name)}
                    onKeyDown={(event) => onKeyDown(event, row)}
                    className="h-5 px-2 text-sm outline-none"
                  >
                    <div
                      className={cn(
                        columns(withDate),
                        "h-full rounded-[5px] pl-2",
                        index % 2 === 1 && "bg-alt-row",
                        isSelected && (windowFocused ? "bg-selection text-white" : "bg-selected-inactive"),
                      )}
                    >
                      <FileIcon kind={row.kind} name={row.name} onAccent={active} />
                      {renderName?.(row) ?? <EntryName name={row.name} className="pl-1.5" />}
                      {withDate && (
                        <span className={cn("truncate px-2 tabular-nums", !active && "text-muted-foreground")}>
                          {row.uploaded && formatFinderDate(row.uploaded, t, i18n.language)}
                        </span>
                      )}
                      <span className={cn("px-2 text-right tabular-nums", !active && "text-muted-foreground")}>
                        {row.kind === "folder" && row.size === 0 && !withDate ? "—" : formatSize(row.size, i18n.language)}
                      </span>
                      <span className={cn("truncate px-2", !active && "text-muted-foreground")}>{kindLabel(row.kind, row.name, t)}</span>
                    </div>
                  </li>,
                )}
              </Fragment>
            );
          })}
        </ul>
        {/* The fillers take only the space left under the rows and cut the last stripe, so they never make the list scroll. */}
        <div aria-hidden className="pointer-events-none min-h-0 flex-1 overflow-hidden">
          {Array.from({ length: fillers }, (_, index) => (
            <div key={index} className="h-5 px-2">
              <div className={cn("h-full rounded-[5px]", (rows.length + index) % 2 === 1 && "bg-alt-row")} />
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}

/** Placeholder rows shown while a list loads. */
export function FileListSkeleton({ withDate = true }: { withDate?: boolean }) {
  const { t } = useTranslation();

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <ListHeader keys={withDate ? ["name", "uploaded", "size"] : ["name", "size"]} />
      <ul aria-busy="true" aria-label={t("library.list")} className="pt-1">
        {Array.from({ length: 8 }, (_, index) => (
          <li key={index} className="h-5 px-2">
            <div className={cn(columns(withDate), "h-full rounded-[5px] pl-2", index % 2 === 1 && "bg-alt-row")}>
              <Skeleton className="size-3.5" />
              <Skeleton className="ml-1.5 h-2.5 w-2/5" />
              {withDate && <Skeleton className="mx-2 h-2.5 w-24" />}
              <Skeleton className="mx-2 ml-auto h-2.5 w-10" />
              <Skeleton className="mx-2 h-2.5 w-16" />
            </div>
          </li>
        ))}
      </ul>
    </div>
  );
}
