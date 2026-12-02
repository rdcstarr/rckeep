import type { TFunction } from "i18next";
import { displayName } from "@/lib/entryName";
import { extensionOf } from "@/lib/native";

const KIND_OF_EXTENSION: Record<string, string> = {
  zip: "zip",
  pdf: "pdf",
  png: "png",
  jpg: "jpeg",
  jpeg: "jpeg",
  gif: "gif",
  webp: "webp",
  txt: "text",
  md: "text",
  log: "text",
  csv: "text",
  mov: "movie",
  mp4: "movie",
  m4v: "movie",
  mp3: "audio",
  m4a: "audio",
  wav: "audio",
};

/** The most code points of an extension the kind text names before it is cut. */
const EXTENSION_LIMIT = 12;

/** Finder's "Kind" text for an item: Folder, ZIP archive, PDF document and so on, the extension for a type that is not known, "Document" with none. */
export function kindLabel(kind: "file" | "folder", name: string, t: TFunction): string {
  if (kind === "folder") return t("kind.folder");
  const extension = extensionOf(name);
  const known = KIND_OF_EXTENSION[extension];
  if (known) return t(`kind.${known}`);
  if (extension === "") return t("kind.document");

  const points = Array.from(displayName(extension.toUpperCase()));
  const shown = points.length > EXTENSION_LIMIT ? `${points.slice(0, EXTENSION_LIMIT).join("")}…` : points.join("");
  return t("kind.other", { extension: shown });
}
