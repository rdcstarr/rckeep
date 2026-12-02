import { useCallback, useEffect, useMemo, useState } from "react";
import { FolderOpen, Search } from "lucide-react";
import { useTranslation } from "react-i18next";
import FileList from "@/components/FileList";
import ItemMenu from "@/components/ItemMenu";
import LibraryPlaceholder from "@/components/LibraryPlaceholder";
import ListingProblem from "@/components/ListingProblem";
import StatusBar from "@/components/StatusBar";
import { Spinner } from "@/components/ui/spinner";
import { previewApi, type ContentEntry } from "@/lib/api";
import { isUnreachable } from "@/lib/errors";
import { filterByName } from "@/lib/search";
import { nextSort, sortRows, type Sort } from "@/lib/sort";

type Listing =
  | { kind: "loading" }
  | { kind: "ready"; entries: ContentEntry[] }
  | { kind: "unreachable" }
  | { kind: "failed" };

const BROWSE_SORT: Sort = { key: "name", direction: "asc" };

interface Props {
  archive: string;
  path: string[];
  /** The search text: only entries whose name contains it are shown. */
  query: string;
  onOpenFolder: (name: string) => void;
  onPreview: (entry: ContentEntry) => void;
}

/** What is inside a folder or zip archive at one path: folders first, then files, in the same Finder table as the archive list. */
export default function BrowseView({ archive, path, query, onOpenFolder, onPreview }: Props) {
  const { t, i18n } = useTranslation();
  const [listing, setListing] = useState<Listing>({ kind: "loading" });
  const [selected, setSelected] = useState<string | null>(null);
  const [sort, setSort] = useState<Sort>(BROWSE_SORT);
  const inside = path.join("/");

  const load = useCallback(async () => {
    setListing({ kind: "loading" });
    setSelected(null);
    try {
      setListing({ kind: "ready", entries: await previewApi.listContents(archive, inside) });
    } catch (error) {
      setListing({ kind: isUnreachable(error) ? "unreachable" : "failed" });
    }
  }, [archive, inside]);

  useEffect(() => {
    void load();
  }, [load]);

  const entries = listing.kind === "ready" ? listing.entries : null;
  const rows = useMemo(() => (entries ? sortRows(filterByName(entries, query), sort, i18n.language, true) : []), [entries, query, sort, i18n.language]);

  /** Opens a folder, previews a file. */
  function activate(entry: ContentEntry) {
    if (entry.kind === "folder") onOpenFolder(entry.name);
    else onPreview(entry);
  }

  if (listing.kind === "loading") {
    return (
      <div role="status" aria-label={t("browse.loading")} className="flex flex-1 items-center justify-center">
        <Spinner className="size-4" />
      </div>
    );
  }

  if (listing.kind !== "ready") {
    return <ListingProblem kind={listing.kind} onRetry={() => void load()} />;
  }

  const total = listing.entries.length;
  const status = query.trim() === "" ? t("status.items", { count: total }) : t("status.itemsFiltered", { shown: rows.length, count: total });

  if (rows.length === 0) {
    return (
      <>
        {total === 0 ? (
          <LibraryPlaceholder icon={<FolderOpen />} title={t("browse.empty.title")} description={t("browse.empty.description")} />
        ) : (
          <LibraryPlaceholder icon={<Search />} title={t("search.noMatch", { query })} description={t("search.noMatchHint")} />
        )}
        <StatusBar text={status} />
      </>
    );
  }

  return (
    <>
      <FileList
        rows={rows}
        selected={selected}
        sort={sort}
        keys={["name", "size"]}
        onSort={(key) => setSort((current) => nextSort(current, key))}
        onSelect={setSelected}
        onActivate={activate}
        onSpace={(entry) => entry.kind === "file" && onPreview(entry)}
        wrap={(entry, item) => (
          <ItemMenu
            onSelect={() => setSelected(entry.name)}
            onOpen={entry.kind === "folder" ? () => onOpenFolder(entry.name) : undefined}
            onPreview={entry.kind === "file" ? () => onPreview(entry) : undefined}
          >
            {item}
          </ItemMenu>
        )}
      />
      <StatusBar text={status} />
    </>
  );
}
