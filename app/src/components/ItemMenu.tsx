import { useRef, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";

interface Props {
  children: ReactNode;
  /** Called when the menu is requested, so the item under the pointer becomes the selection. */
  onSelect: () => void;
  /** Open (folder and zip archives, folders inside them). */
  onOpen?: () => void;
  /** Preview (files). */
  onPreview?: () => void;
  onDownload?: () => void;
  /** Rename… (archives). */
  onRename?: () => void;
  /** Convert to folder (zip archives). */
  onConvertToFolder?: () => void;
  /** Convert to zip (folder and non-zip file archives). */
  onConvertToZip?: () => void;
  onDelete?: () => void;
}

/** The one right-click menu of a list item: Open or Preview, Download, Rename…, Convert, then Delete after a separator; only what applies. */
export default function ItemMenu({ children, onSelect, onOpen, onPreview, onDownload, onRename, onConvertToFolder, onConvertToZip, onDelete }: Props) {
  const { t } = useTranslation();
  // Rename needs the keyboard focus, which the open menu keeps; it runs once the menu has closed.
  const afterClose = useRef<(() => void) | null>(null);

  return (
    <ContextMenu>
      <ContextMenuTrigger asChild onContextMenu={onSelect}>
        {children}
      </ContextMenuTrigger>
      <ContextMenuContent
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          const run = afterClose.current;
          afterClose.current = null;
          run?.();
        }}
      >
        {onOpen && <ContextMenuItem onSelect={onOpen}>{t("common.open")}</ContextMenuItem>}
        {onPreview && <ContextMenuItem onSelect={onPreview}>{t("common.preview")}</ContextMenuItem>}
        {onDownload && <ContextMenuItem onSelect={onDownload}>{t("common.download")}</ContextMenuItem>}
        {onRename && <ContextMenuItem onSelect={() => (afterClose.current = onRename)}>{t("menu.rename")}</ContextMenuItem>}
        {onConvertToFolder && <ContextMenuItem onSelect={onConvertToFolder}>{t("menu.convertToFolder")}</ContextMenuItem>}
        {onConvertToZip && <ContextMenuItem onSelect={onConvertToZip}>{t("menu.convertToZip")}</ContextMenuItem>}
        {onDelete && (
          <>
            <ContextMenuSeparator />
            <ContextMenuItem variant="destructive" onSelect={onDelete}>
              {t("common.delete")}
            </ContextMenuItem>
          </>
        )}
      </ContextMenuContent>
    </ContextMenu>
  );
}
