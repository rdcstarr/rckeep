import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { ChevronLeft, Download, Inbox, Search, Settings, Trash2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import BrowseView from "@/components/BrowseView";
import ConvertDialog, { isZipArchive } from "@/components/ConvertDialog";
import DeleteDialog from "@/components/DeleteDialog";
import DropOverlay from "@/components/DropOverlay";
import FileList, { FileListSkeleton } from "@/components/FileList";
import ItemMenu from "@/components/ItemMenu";
import { SymbolIcon } from "@/components/NativeIcons";
import SearchField from "@/components/SearchField";
import StatusBar from "@/components/StatusBar";
import LibraryPlaceholder from "@/components/LibraryPlaceholder";
import ListingProblem from "@/components/ListingProblem";
import Notice from "@/components/Notice";
import PreviewPanel, { type PreviewRequest } from "@/components/PreviewPanel";
import RenameField from "@/components/RenameField";
import ToolbarGroup from "@/components/ToolbarGroup";
import TopBar from "@/components/TopBar";
import TransfersPopover from "@/components/TransfersPopover";
import UpdateButton from "@/components/UpdateButton";
import UnzipOffer from "@/components/UnzipOffer";
import UploadDialog from "@/components/UploadDialog";
import { Button } from "@/components/ui/button";
import { useArchiveListing } from "@/hooks/useArchiveListing";
import { useFileDrop } from "@/hooks/useFileDrop";
import { useListRefresh } from "@/hooks/useListRefresh";
import type { UpdaterControls } from "@/hooks/useUpdater";
import { useSort } from "@/hooks/useSort";
import { useTransfers } from "@/hooks/useTransfers";
import { useUploadQueue } from "@/hooks/useUploadQueue";
import { api, isFinished, NAME_EXISTS, previewApi, UPDATING, WRONG_WORDS, type Archive, type ContentEntry, type TransferProgress } from "@/lib/api";
import { displayName } from "@/lib/entryName";
import { formatSize } from "@/lib/format";
import { filterByName } from "@/lib/search";
import { sortRows } from "@/lib/sort";

interface Props {
  onSettings: () => void;
  updater: UpdaterControls;
  /** Told whenever a transfer starts or the last one ends. */
  onBusyChange: (busy: boolean) => void;
  /** Told when the backend says the words saved on this Mac do not open the bucket's archive. */
  onWrongWords: () => void;
  /** True while another screen lies over the library: drops, shortcuts and refreshes are ignored and dialogs wait, but transfers are still followed. */
  covered?: boolean;
}

/** The archive being browsed and where inside it. */
interface Browsing {
  archive: Archive;
  path: string[];
}

/** Tells whether an archive can be opened to show its contents: a folder or a zip. */
function isContainer(archive: Archive): boolean {
  return archive.kind === "folder" || isZipArchive(archive);
}

/** The main window once connected: the toolbar, the archive list, the drop highlight, the upload dialogs and the transfers popover. */
export default function Library({ onSettings, updater, onBusyChange, onWrongWords, covered = false }: Props) {
  const { t, i18n } = useTranslation();
  const [selected, setSelected] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [converting, setConverting] = useState<Archive | null>(null);
  const [unzipOffer, setUnzipOffer] = useState<TransferProgress | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [popoverOpen, setPopoverOpen] = useState(false);
  const [query, setQuery] = useState("");
  const searchRef = useRef<HTMLInputElement>(null);
  const [browsing, setBrowsing] = useState<Browsing | null>(null);
  const [preview, setPreview] = useState<PreviewRequest | null>(null);
  const previewId = useRef<string | null>(null);
  const queue = useUploadQueue();
  const { sort, choose } = useSort();

  // The selection follows an archive by name and goes when that archive is gone.
  const dropSelection = useCallback((gone: Set<string>) => setSelected((current) => (current && gone.has(current) ? null : current)), []);
  const { listing, load } = useArchiveListing(dropSelection, onWrongWords);

  const { transfers, clearFinished } = useTransfers((transfer) => {
    // A transfer starting opens the popover so the owner sees it; the ones already listed when the screen opens do not.
    if (transfer.step === "queued") setPopoverOpen(true);
    if (transfer.kind === "upload" && transfer.step === "done") void load(true);
    // A rename or conversion that fails or is cancelled may still have changed what is listed (a rollback, a half-made copy), so it reloads too.
    if (["rename", "convert"].includes(transfer.kind) && isFinished(transfer.step)) void load(true);
    if (transfer.kind === "download" && transfer.step === "done" && transfer.name.endsWith(".zip") && transfer.savedTo) {
      setUnzipOffer(transfer);
    }
  });

  const busy = transfers.some((transfer) => !isFinished(transfer.step));
  useEffect(() => {
    onBusyChange(busy);
    return () => onBusyChange(false);
  }, [busy, onBusyChange]);

  useEffect(() => {
    if (transfers.length === 0) setPopoverOpen(false);
  }, [transfers.length]);

  // Like any macOS popover it closes when the window loses focus, which hiding the window does too.
  useEffect(() => {
    const close = () => setPopoverOpen(false);
    window.addEventListener("blur", close);
    return () => window.removeEventListener("blur", close);
  }, []);

  const dragging = useFileDrop(async (paths) => {
    if (covered) return;
    try {
      queue.enqueue(await api.inspectDrop(paths));
    } catch {
      setNotice(t("upload.failed"));
    }
  });

  // The list follows other Macs: every 30 s and on coming back to the front, quietly, never inside an archive and
  // never while a rename, a dialog or the preview has the screen.
  useListRefresh(
    () => load(true),
    browsing === null,
    () =>
      !covered &&
      renaming === null &&
      preview === null &&
      queue.current === null &&
      document.querySelector('[role="dialog"]:not([data-slot="popover-content"]), [role="alertdialog"]') === null,
  );

  /** Asks where to save the archive, then starts the download. */
  async function download(archive: Archive) {
    try {
      const destination = await open({ directory: true, title: archive.name });
      if (typeof destination === "string") await api.startDownload(archive.name, destination);
    } catch (error) {
      if (String(error) === WRONG_WORDS) return onWrongWords();
      setNotice(String(error) === UPDATING ? t("update.blockedStart") : t("library.downloadFailed", { name: archive.name }));
    }
  }

  /** Opens a preview of one file, closing any preview that is already open so there is only ever one. */
  function openPreview(archive: Archive, path: string | null, name: string) {
    if (previewId.current) void previewApi.closePreview(previewId.current).catch(() => {});
    const id = crypto.randomUUID();
    previewId.current = id;
    setPreview({ id, archive: archive.name, path, name });
  }

  /** Closes the preview, deleting its decrypted copy or cancelling the fetch if it is still running. */
  function closePreview() {
    if (previewId.current) void previewApi.closePreview(previewId.current).catch(() => {});
    previewId.current = null;
    setPreview(null);
  }

  // Leaving the library while a preview is open must not leave its decrypted copy behind.
  useEffect(
    () => () => {
      if (previewId.current) void previewApi.closePreview(previewId.current).catch(() => {});
    },
    [],
  );

  /** Goes one level up inside the archive, or back to the archive list from its top. */
  const goBack = useCallback(() => {
    setBrowsing((current) => (current && current.path.length > 0 ? { ...current, path: current.path.slice(0, -1) } : null));
  }, []);

  // Backspace and Cmd+[ go back while browsing, unless a field, a dialog or the preview has the keys.
  useEffect(() => {
    if (!browsing || preview || covered) return;
    const onKeyDown = (event: KeyboardEvent) => {
      const typing = event.target instanceof HTMLElement && ["INPUT", "TEXTAREA"].includes(event.target.tagName);
      const dialogOpen = document.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"]');
      if (typing || dialogOpen) return;
      if (event.key === "Backspace" || (event.metaKey && event.key === "[")) {
        event.preventDefault();
        goBack();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [browsing, preview, covered, goBack]);

  // Entering or leaving an archive, or one of its folders, starts with an empty search.
  const where = browsing ? `${browsing.archive.name}/${browsing.path.join("/")}` : null;
  useEffect(() => setQuery(""), [where]);

  // Cmd+F jumps to the search field.
  useEffect(() => {
    if (covered) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key === "f") {
        event.preventDefault();
        searchRef.current?.focus();
        searchRef.current?.select();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [covered]);

  /** Double-click or Enter on an archive: containers open, files preview. */
  function activateArchive(archive: Archive) {
    if (isContainer(archive)) setBrowsing({ archive, path: [] });
    else openPreview(archive, null, archive.name);
  }

  /** Queues renaming an archive; a refusal becomes a notice because the field is already gone. */
  async function rename(archive: Archive, newName: string) {
    setRenaming(null);
    try {
      await api.startRename(archive.name, newName);
      setSelected(newName);
    } catch (error) {
      const code = String(error);
      if (code === WRONG_WORDS) return onWrongWords();
      setNotice(
        code === NAME_EXISTS
          ? t("rename.existsNotice", { name: newName })
          : code === UPDATING
            ? t("update.blockedStart")
            : t("rename.failed", { name: archive.name }),
      );
    }
  }

  /** Starts unpacking a downloaded zip next to itself. */
  async function unpack(download: TransferProgress) {
    try {
      await api.startUnzip(download.savedTo ?? "");
    } catch (error) {
      if (String(error) === WRONG_WORDS) return onWrongWords();
      setNotice(String(error) === UPDATING ? t("update.blockedStart") : t("transfer.unzip.failed", { name: download.name }));
    }
  }

  const loaded = listing.kind === "ready" ? listing.archives : [];
  const archives = useMemo(() => sortRows(loaded, sort, i18n.language), [loaded, sort, i18n.language]);
  const chosen = archives.find((archive) => archive.name === selected) ?? null;
  const inBrowse = browsing !== null;
  const visible = useMemo(() => filterByName(archives, query), [archives, query]);
  const showList = listing.kind === "loading" || (listing.kind === "ready" && visible.length > 0);
  const searching = query.trim() !== "";
  const status =
    listing.kind === "ready"
      ? searching
        ? t("status.archivesFiltered", { shown: visible.length, count: archives.length })
        : t("status.archives", {
            count: archives.length,
            size: formatSize(
              archives.reduce((sum, archive) => sum + archive.size, 0),
              i18n.language,
            ),
          })
      : null;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <TopBar
        title={browsing ? browsing.archive.name : t("library.list")}
        titleSuffix={browsing ? displayName(`/${browsing.path.join("/")}`) : undefined}
        leading={
          browsing && (
            <ToolbarGroup>
              <Button variant="toolbar" size="icon" aria-label={t("common.back")} onClick={goBack}>
                <SymbolIcon name="chevron.left" fallback={<ChevronLeft />} />
              </Button>
            </ToolbarGroup>
          )
        }
      >
        <UpdateButton updater={updater} />
        {!inBrowse && (
          <ToolbarGroup>
            <Button variant="toolbar" size="icon" aria-label={t("common.download")} disabled={!chosen} onClick={() => chosen && void download(chosen)}>
              <SymbolIcon name="square.and.arrow.down" fallback={<Download />} />
            </Button>
            <Button variant="toolbar" size="icon" aria-label={t("common.delete")} disabled={!chosen} onClick={() => chosen && setDeleting(chosen.name)}>
              <SymbolIcon name="trash" fallback={<Trash2 />} />
            </Button>
          </ToolbarGroup>
        )}
        <TransfersPopover transfers={transfers} open={popoverOpen} onOpenChange={setPopoverOpen} onClear={clearFinished} />
        <ToolbarGroup>
          <Button variant="toolbar" size="icon" aria-label={t("settings.open")} onClick={onSettings}>
            <SymbolIcon name="gearshape" fallback={<Settings />} />
          </Button>
        </ToolbarGroup>
        <SearchField value={query} onChange={setQuery} inputRef={searchRef} />
      </TopBar>

      <div className="relative flex min-h-0 flex-1 flex-col">
        {notice && (
          <div className="px-2 pt-2">
            <Notice message={notice} onDismiss={() => setNotice(null)} />
          </div>
        )}
        {browsing && (
          <BrowseView
            key={`${browsing.archive.name}/${browsing.path.join("/")}`}
            archive={browsing.archive.name}
            path={browsing.path}
            query={query}
            onOpenFolder={(name) => setBrowsing({ ...browsing, path: [...browsing.path, name] })}
            onPreview={(entry: ContentEntry) => openPreview(browsing.archive, [...browsing.path, entry.name].join("/"), entry.name)}
          />
        )}
        {!browsing && listing.kind === "ready" && archives.length === 0 && (
          <LibraryPlaceholder
            icon={<Inbox />}
            title={t("library.empty.title")}
            description={t("library.empty.description")}
          />
        )}
        {!browsing && listing.kind === "ready" && archives.length > 0 && visible.length === 0 && (
          <LibraryPlaceholder icon={<Search />} title={t("search.noMatch", { query })} description={t("search.noMatchHint")} />
        )}
        {!browsing && (listing.kind === "unreachable" || listing.kind === "failed") && (
          <ListingProblem kind={listing.kind} onRetry={() => void load()} />
        )}
        {!browsing &&
          showList &&
          (listing.kind === "loading" ? (
            <FileListSkeleton />
          ) : (
            <FileList
              rows={visible}
              selected={selected}
              sort={sort}
              keys={["name", "uploaded", "size"]}
              onSort={choose}
              onSelect={setSelected}
              onActivate={activateArchive}
              onSpace={(archive) => !isContainer(archive) && openPreview(archive, null, archive.name)}
              renderName={(archive) =>
                archive.name === renaming ? (
                  <RenameField archive={archive} onSubmit={(newName) => void rename(archive, newName)} onCancel={() => setRenaming(null)} />
                ) : null
              }
              wrap={(archive, item) => (
                <ItemMenu
                  onSelect={() => setSelected(archive.name)}
                  onOpen={isContainer(archive) ? () => activateArchive(archive) : undefined}
                  onPreview={isContainer(archive) ? undefined : () => openPreview(archive, null, archive.name)}
                  onDownload={() => void download(archive)}
                  onRename={() => setRenaming(archive.name)}
                  onConvertToFolder={isZipArchive(archive) ? () => setConverting(archive) : undefined}
                  onConvertToZip={isZipArchive(archive) ? undefined : () => setConverting(archive)}
                  onDelete={() => setDeleting(archive.name)}
                >
                  {item}
                </ItemMenu>
              )}
            />
          ))}
        {!browsing && status && <StatusBar text={status} />}
        {dragging && !covered && <DropOverlay />}
      </div>

      {!covered && queue.current && <UploadDialog key={queue.current.id} item={queue.current} position={queue.position} onDone={queue.finish} onWrongWords={onWrongWords} />}
      <ConvertDialog archive={covered ? null : converting} onClose={() => setConverting(null)} onWrongWords={onWrongWords} />
      <DeleteDialog
        archive={covered ? null : deleting}
        onWrongWords={onWrongWords}
        onClose={(deleted) => {
          if (deleted) {
            setSelected(null);
            void load(true);
          }
          setDeleting(null);
        }}
      />
      <PreviewPanel
        request={preview}
        onClose={closePreview}
        onDownload={() => {
          const archive = loaded.find((candidate) => candidate.name === preview?.archive);
          closePreview();
          if (archive) void download(archive);
        }}
      />
      <UnzipOffer download={covered ? null : unzipOffer} onUnpack={(item) => void unpack(item)} onClose={() => setUnzipOffer(null)} />
    </div>
  );
}
