import { useEffect, useRef, useState } from "react";
import { convertFileSrc } from "@tauri-apps/api/core";
import { CircleAlert, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import EntryName from "@/components/EntryName";
import { FileIcon, SymbolIcon } from "@/components/NativeIcons";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Spinner } from "@/components/ui/spinner";
import { previewApi, type PreviewResult } from "@/lib/api";
import { displayName } from "@/lib/entryName";
import { formatSize } from "@/lib/format";

/** The most of a text file the preview shows. */
export const TEXT_LIMIT = 1_048_576;

/** One file asked for a preview: the id is the frontend's, so closing can cancel the fetch. */
export interface PreviewRequest {
  id: string;
  archive: string;
  /** The file inside the archive, or null when the archive itself is the file. */
  path: string | null;
  name: string;
}

type State = { kind: "loading" } | { kind: "ready"; result: Extract<PreviewResult, { ok: true }> } | { kind: "failed"; reason: string };

interface Props {
  request: PreviewRequest | null;
  onClose: () => void;
  /** Downloads the whole archive; offered only when the previewed file is the archive itself. */
  onDownload: () => void;
}

/** A Quick Look-like panel over a dimmed window: the file name and size, an always-visible "open with the default app" button, a close button and the file by kind. */
export default function PreviewPanel({ request, onClose, onDownload }: Props) {
  return (
    <Dialog open={request !== null} onOpenChange={(open) => !open && onClose()}>
      {request && <PreviewContent key={request.id} request={request} onClose={onClose} onDownload={onDownload} />}
    </Dialog>
  );
}

/** The panel for one request: fetches the copy, then draws it. */
function PreviewContent({ request, onClose, onDownload }: Props & { request: PreviewRequest }) {
  const { t, i18n } = useTranslation();
  const [state, setState] = useState<State>({ kind: "loading" });
  const started = useRef<string | null>(null);
  const alive = useRef(true);
  const panel = useRef<HTMLDivElement>(null);

  useEffect(() => {
    alive.current = true;
    // React's dev double-run must not fetch twice under one id.
    if (started.current !== request.id) {
      started.current = request.id;
      previewApi
        .preparePreview(request.id, request.archive, request.path)
        .then((result) => alive.current && setState(result.ok ? { kind: "ready", result } : { kind: "failed", reason: result.reason }))
        .catch(() => alive.current && setState({ kind: "failed", reason: "other" }));
    }
    return () => {
      alive.current = false;
    };
  }, [request]);

  const ready = state.kind === "ready" ? state.result : null;
  const size = ready ? formatSize(ready.size, i18n.language) : null;

  /** Opens the decrypted copy in the Mac's default app. */
  function openExternally() {
    if (ready) void previewApi.openPreviewExternally(ready.id);
  }

  return (
    <DialogContent
      ref={panel}
      overlayClassName="bg-black/50"
      className="h-[85%] w-[85%] max-w-none grid-rows-[auto_minmax(0,1fr)] gap-0 overflow-hidden rounded-[16px] p-0"
      onOpenAutoFocus={(event) => {
        event.preventDefault();
        panel.current?.focus();
      }}
      onKeyDown={(event) => {
        // Space closes, as in Quick Look, unless a control inside the panel is the one focused.
        if (event.key === " " && event.target === event.currentTarget) {
          event.preventDefault();
          onClose();
        }
      }}
    >
      <header className="flex items-center gap-3 border-b px-4 py-2.5">
        <div className="flex min-w-0 flex-1 flex-col">
          <DialogTitle>
            <EntryName name={request.name} />
          </DialogTitle>
          <DialogDescription className="tabular-nums">{size ?? "…"}</DialogDescription>
        </div>
        <Button variant="outline" disabled={!ready} onClick={openExternally}>
          {t("preview.open")}
        </Button>
        <Button variant="ghost" size="icon" aria-label={t("common.close")} onClick={onClose}>
          <SymbolIcon name="xmark" fallback={<X />} />
        </Button>
      </header>
      <div className="flex min-h-0 items-center justify-center overflow-hidden bg-alt-row">
        {state.kind === "loading" && (
          <p role="status" className="flex items-center gap-2 text-muted-foreground">
            <Spinner className="size-3.5" />
            {t("preview.loading", { name: displayName(request.name) })}
          </p>
        )}
        {state.kind === "failed" && (
          <Failure reason={state.reason} whole={request.path === null} onDownload={onDownload} />
        )}
        {ready && <Body result={ready} onOpen={openExternally} />}
      </div>
    </DialogContent>
  );
}

/** The message for a preview that could not be prepared; a file too large offers its download, or the whole archive's when it is inside one. */
function Failure({ reason, whole, onDownload }: { reason: string; whole: boolean; onDownload: () => void }) {
  const { t } = useTranslation();
  const message =
    reason === "tooLarge"
      ? t("preview.tooLarge")
      : reason === "notFound"
        ? t("preview.notFound")
        : reason === "unreachable"
          ? t("errors.unreachable")
          : t("preview.failed");

  return (
    <div role="alert" className="flex max-w-sm flex-col items-center gap-3 px-6 text-center">
      <CircleAlert className="size-10 stroke-[1.25] text-tertiary" />
      <p className="text-pretty">{message}</p>
      {reason === "tooLarge" && <Button onClick={onDownload}>{t(whole ? "common.download" : "preview.downloadArchive")}</Button>}
    </div>
  );
}

/** The decrypted copy drawn by its kind. */
function Body({ result, onOpen }: { result: Extract<PreviewResult, { ok: true }>; onOpen: () => void }) {
  const { t } = useTranslation();
  const src = convertFileSrc(result.id, "preview");

  switch (result.kind) {
    case "image":
      return <img src={src} alt={displayName(result.fileName)} className="max-h-full max-w-full object-contain" />;
    case "pdf":
      return <iframe src={src} title={displayName(result.fileName)} className="size-full border-0 bg-white" />;
    case "text":
      return <TextBody src={src} />;
    case "audio":
      return <audio controls src={src} className="w-3/4" />;
    case "video":
      return <video controls src={src} className="max-h-full max-w-full" />;
    default:
      return (
        <div className="flex max-w-sm flex-col items-center gap-3 px-6 text-center">
          <FileIcon kind="file" name={result.fileName} size={96} />
          <p className="text-pretty text-muted-foreground">{t("preview.unsupported")}</p>
          <Button onClick={onOpen}>{t("preview.open")}</Button>
        </div>
      );
  }
}

/** Reads the first megabyte of a text file and shows it monospaced, without wrapping. */
function TextBody({ src }: { src: string }) {
  const { t } = useTranslation();
  const [text, setText] = useState<{ value: string; truncated: boolean } | "failed" | null>(null);

  useEffect(() => {
    let alive = true;
    (async () => {
      const response = await fetch(src);
      const reader = response.body?.getReader();
      if (!reader) throw new Error("no body");
      const chunks: Uint8Array[] = [];
      let total = 0;
      let truncated = false;
      while (total < TEXT_LIMIT) {
        const { done, value } = await reader.read();
        if (done) break;
        chunks.push(value);
        total += value.length;
      }
      if (total >= TEXT_LIMIT) {
        truncated = true;
        await reader.cancel();
      }
      const bytes = new Uint8Array(total);
      let offset = 0;
      for (const chunk of chunks) {
        bytes.set(chunk, offset);
        offset += chunk.length;
      }
      if (alive) setText({ value: new TextDecoder().decode(bytes.slice(0, TEXT_LIMIT)), truncated });
    })().catch(() => alive && setText("failed"));
    return () => {
      alive = false;
    };
  }, [src]);

  if (text === null) {
    return <Spinner className="size-3.5" />;
  }
  if (text === "failed") return <p className="text-muted-foreground">{t("preview.failed")}</p>;

  return (
    <div className="flex size-full flex-col">
      <pre data-selectable className="min-h-0 flex-1 overflow-auto p-4 font-mono text-xs leading-5">
        {text.value}
      </pre>
      {text.truncated && <p className="border-t px-4 py-1.5 text-xs text-muted-foreground">{t("preview.truncated")}</p>}
    </div>
  );
}
