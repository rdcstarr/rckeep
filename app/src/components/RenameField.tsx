import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Input } from "@/components/ui/input";
import { api, UNCHECKED, type Archive, type NameCheck } from "@/lib/api";

/** How long the name stays unchanged before it is checked against the rule and the bucket. */
export const RENAME_DEBOUNCE_MS = 250;

interface Props {
  archive: Archive;
  /** Called with the new name when Return confirms a valid, free, changed name. */
  onSubmit: (newName: string) => void;
  /** Called when Escape, losing focus or an unchanged name ends the edit without a rename. */
  onCancel: () => void;
}

/** Finder-style inline rename: the name cell as a text field with the name selected and a file's extension fixed after it, live rule and clash check, Return to confirm, Escape or blur to cancel. */
export default function RenameField({ archive, onSubmit, onCancel }: Props) {
  const { t } = useTranslation();
  // A file archive keeps its extension: only the part before it is edited.
  const dot = archive.kind === "file" ? archive.name.lastIndexOf(".") : -1;
  const extension = dot > 0 ? archive.name.slice(dot) : "";
  const [value, setValue] = useState(dot > 0 ? archive.name.slice(0, dot) : archive.name);
  const [check, setCheck] = useState<(NameCheck & { name: string }) | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const ended = useRef(false);

  const name = value + extension;
  const unchanged = name === archive.name;
  const settled = !unchanged && check?.name === name ? check : null;
  const invalid = settled !== null && !settled.valid;
  const taken = settled !== null && settled.valid && settled.exists;

  // A layout effect, so the field is focused and selected in the same commit that shows it: no frame, and no keystroke,
  // can land on an unselected field before a passive effect would have run.
  useLayoutEffect(() => {
    const field = input.current;
    if (!field) return;
    field.focus();
    field.select();
    // Only a different archive restarts the selection, never a refresh of the same one.
  }, [archive.name, archive.kind]);

  useEffect(() => {
    if (unchanged || value.trim() === "") return;
    let stale = false;
    const timer = setTimeout(() => {
      api
        .checkName(name, false)
        .then((result) => !stale && setCheck({ ...result, name }))
        .catch(() => !stale && setCheck({ ...UNCHECKED, name }));
    }, RENAME_DEBOUNCE_MS);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  }, [name, value, unchanged]);

  /** Ends the edit once, whichever way it ends. */
  function end(finish: () => void) {
    if (ended.current) return;
    ended.current = true;
    finish();
  }

  /** Return: nothing changes for the same name; otherwise the name must pass the rule and be free. */
  async function confirm() {
    if (unchanged || value.trim() === "") return end(onCancel);
    let result = settled;
    if (!result) {
      try {
        result = { ...(await api.checkName(name, false)), name };
      } catch {
        result = { ...UNCHECKED, name };
      }
      setCheck(result);
    }
    if (result.valid && !result.exists) end(() => onSubmit(name));
  }

  return (
    <span
      className="relative flex min-w-0 items-center pl-1.5"
      // A press on the extension beside the field would move focus to the row, and the blur would drop the typed name.
      onMouseDown={(event) => {
        if (event.target !== input.current) event.preventDefault();
      }}
      onClick={(event) => event.stopPropagation()}
      onDoubleClick={(event) => event.stopPropagation()}
    >
      {/* An invisible copy of the text, padded like the field, sizes it to its text as in Finder, so the extension follows the name. */}
      <span
        data-value={`${value} `}
        className="-ml-1.5 grid min-w-0 grid-cols-[minmax(0,auto)] after:invisible after:col-start-1 after:row-start-1 after:overflow-hidden after:border-[0.5px] after:px-1.5 after:text-sm after:whitespace-pre after:content-[attr(data-value)]"
      >
        <Input
          ref={input}
          value={value}
          onChange={(event) => setValue(event.target.value)}
          onBlur={() => end(onCancel)}
          onKeyDown={(event) => {
            // The list behind must not also react: Space would preview and Enter would open.
            event.stopPropagation();
            if (event.key === "Enter") {
              event.preventDefault();
              void confirm();
            }
            if (event.key === "Escape") {
              event.preventDefault();
              end(onCancel);
            }
          }}
          aria-label={t("menu.rename")}
          aria-invalid={invalid || taken || undefined}
          aria-describedby={invalid || taken ? "rename-problem" : undefined}
          autoComplete="off"
          autoCapitalize="off"
          spellCheck={false}
          size={1}
          className="col-start-1 row-start-1 h-[18px] rounded-[4px] bg-background px-1.5 text-foreground dark:bg-background"
        />
      </span>
      {/* Dimmed from the row's own colour, which turns white on the selection, where grey would not read. */}
      {extension && <span className="shrink-0 pl-0.5 opacity-70">{extension}</span>}
      {(invalid || taken) && (
        <span
          id="rename-problem"
          role="alert"
          className="absolute top-[calc(100%+4px)] left-0 z-20 w-max max-w-xs rounded-md bg-popover px-2 py-1 text-xs text-destructive shadow-pop"
        >
          {t(invalid ? "upload.nameRule" : "rename.taken")}
        </span>
      )}
    </span>
  );
}
