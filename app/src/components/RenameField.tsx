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

/** Finder-style inline rename: the name cell as a text field with the name selected (the extension of a file left out), live rule and clash check, Return to confirm, Escape or blur to cancel. */
export default function RenameField({ archive, onSubmit, onCancel }: Props) {
  const { t } = useTranslation();
  const [value, setValue] = useState(archive.name);
  const [check, setCheck] = useState<(NameCheck & { name: string }) | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const ended = useRef(false);

  const unchanged = value === archive.name;
  const settled = !unchanged && check?.name === value ? check : null;
  const invalid = settled !== null && !settled.valid;
  const taken = settled !== null && settled.valid && settled.exists;

  // A layout effect, so the field is focused and selected in the same commit that shows it: no frame, and no keystroke,
  // can land on an unselected field before a passive effect would have run.
  useLayoutEffect(() => {
    const field = input.current;
    if (!field) return;
    // The extension of a file archive stays out of the selection, as in Finder.
    const dot = archive.kind === "file" ? archive.name.lastIndexOf(".") : -1;
    field.focus();
    field.setSelectionRange(0, dot > 0 ? dot : archive.name.length);
    // Only a different archive restarts the selection, never a refresh of the same one.
  }, [archive.name, archive.kind]);

  useEffect(() => {
    if (unchanged || value.trim() === "") return;
    let stale = false;
    const timer = setTimeout(() => {
      api
        .checkName(value, false)
        .then((result) => !stale && setCheck({ ...result, name: value }))
        .catch(() => !stale && setCheck({ ...UNCHECKED, name: value }));
    }, RENAME_DEBOUNCE_MS);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  }, [value, unchanged]);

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
        result = { ...(await api.checkName(value, false)), name: value };
      } catch {
        result = { ...UNCHECKED, name: value };
      }
      setCheck(result);
    }
    if (result.valid && !result.exists) end(() => onSubmit(value));
  }

  return (
    <span className="relative min-w-0 pl-1.5" onClick={(event) => event.stopPropagation()} onDoubleClick={(event) => event.stopPropagation()}>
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
        className="h-[18px] -ml-1.5 w-full rounded-[4px] bg-background px-1.5 text-foreground dark:bg-background"
      />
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
