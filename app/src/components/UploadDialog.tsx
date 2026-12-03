import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { FormGroup, FormRow, ROW_INPUT } from "@/components/FormGroup";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import { api, UNCHECKED, UPDATING, WRONG_WORDS, type DropItem, type NameCheck } from "@/lib/api";
import { formatSize } from "@/lib/format";
import { cn } from "@/lib/utils";

/** How long the name stays unchanged before it is checked against the rule and the bucket. */
export const NAME_DEBOUNCE_MS = 250;

/** Splits a file's proposed name into the part the owner edits and the extension kept after it; a folder's name is edited whole. */
function splitExtension(item: DropItem): { stem: string; extension: string } {
  const dot = item.proposedName.lastIndexOf(".");
  if (item.kind === "folder" || dot <= 0) return { stem: item.proposedName, extension: "" };
  return { stem: item.proposedName.slice(0, dot), extension: item.proposedName.slice(dot) };
}

interface Props {
  item: DropItem;
  position: { current: number; total: number };
  onDone: () => void;
  /** Told when the saved recovery words do not open the bucket's archive. */
  onWrongWords?: () => void;
}

/** The dialog with the name, zip and replace questions for one dropped item, ending in a queued upload or a skip. */
export default function UploadDialog({ item, position, onDone, onWrongWords }: Props) {
  const { t, i18n } = useTranslation();
  const { stem, extension } = splitExtension(item);
  const [name, setName] = useState(stem);
  const [mode, setMode] = useState<"zip" | "asIs">(item.kind === "folder" && item.canZip ? "zip" : "asIs");
  const [check, setCheck] = useState<(NameCheck & { name: string; zip: boolean }) | null>(null);
  const [starting, setStarting] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);

  const zip = item.kind === "folder" && mode === "zip";
  // What the owner typed with the file's extension, as the archive is checked and stored; a folder's zip suffix is added by the backend.
  const fullName = name + extension;
  const suffix = zip ? ".zip" : extension;
  const checking = check === null || check.name !== fullName || check.zip !== zip;
  const invalid = check !== null && !checking && !check.valid;
  const taken = check !== null && !checking && check.valid && check.exists;
  // Only an archive of exactly this name may be replaced; a name taken by its twin alone must be changed.
  const replaceable = taken && check.replaceable;
  const twinOnly = taken && !check.replaceable;

  useEffect(() => {
    if (name.trim() === "") {
      setCheck({ ...UNCHECKED, name: fullName, zip });
      return;
    }
    let stale = false;
    const timer = setTimeout(() => {
      api
        .checkName(fullName, zip)
        .then((result) => !stale && setCheck({ ...result, name: fullName, zip }))
        .catch(() => !stale && setCheck({ ...UNCHECKED, name: fullName, zip }));
    }, NAME_DEBOUNCE_MS);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  }, [name, fullName, zip]);

  /** Queues the upload; replacing an existing archive happens only through the explicit button. */
  async function upload() {
    setStarting(true);
    setFailure(null);
    try {
      await api.startUpload({ path: item.path, name: fullName, zip, replace: replaceable });
      onDone();
    } catch (error) {
      if (String(error) === WRONG_WORDS && onWrongWords) return onWrongWords();
      setFailure(String(error) === UPDATING ? "update.blockedStart" : "upload.failed");
      setStarting(false);
    }
  }

  return (
    <Dialog open onOpenChange={(open) => !open && !starting && onDone()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t(item.kind === "folder" ? "upload.titleFolder" : "upload.titleFile")}</DialogTitle>
          <DialogDescription className="flex items-center gap-1.5">
            <span className="min-w-0 truncate" title={item.path}>
              {item.path.split("/").filter(Boolean).pop()}
            </span>
            <span className="shrink-0 tabular-nums">· {formatSize(item.size, i18n.language)}</span>
            {position.total > 1 && (
              <span className="ml-auto shrink-0 tabular-nums">
                {t("upload.queue", { current: position.current, total: position.total })}
              </span>
            )}
          </DialogDescription>
        </DialogHeader>

        <div className="flex flex-col gap-1.5">
          <FormGroup>
            <FormRow
              label={t("upload.nameLabel")}
              invalid={invalid || taken}
              trailing={suffix && <span className="shrink-0 text-muted-foreground">{suffix}</span>}
            >
              <Input
                id="upload-name"
                value={name}
                onChange={(event) => setName(event.target.value)}
                aria-invalid={invalid || taken || undefined}
                aria-describedby="upload-name-help"
                autoComplete="off"
                autoCapitalize="off"
                spellCheck={false}
                autoFocus
                className={cn(ROW_INPUT, "text-right")}
              />
            </FormRow>
          </FormGroup>
          <p id="upload-name-help" className={invalid ? "px-1 text-xs text-destructive" : "min-h-4 px-1 text-xs text-muted-foreground"}>
            {invalid ? t("upload.nameRule") : checking ? t("upload.checking") : null}
          </p>
          {taken && (
            <p role="alert" className="px-1 text-xs break-words text-destructive">
              {t(replaceable ? "upload.exists" : "upload.taken", { name: check.takenBy })}
            </p>
          )}
        </div>

        {item.kind === "folder" && (
          <div className="flex flex-col gap-1.5">
            <p className="px-1 text-xs font-semibold">{t("upload.folder.question")}</p>
            {item.canZip ? (
              <FormGroup>
                <RadioGroup value={mode} onValueChange={(value) => setMode(value as "zip" | "asIs")} className="gap-0 divide-y">
                  {(["zip", "asIs"] as const).map((option) => (
                    <Label key={option} htmlFor={`upload-mode-${option}`} className="items-start gap-3 px-3 py-2 font-normal">
                      <RadioGroupItem id={`upload-mode-${option}`} value={option} className="mt-0.5" />
                      <span className="flex flex-col gap-0.5">
                        <span>{t(`upload.folder.${option}`)}</span>
                        <span className="text-xs text-muted-foreground">
                          {t(`upload.folder.${option}Hint`, { name: name || "…" })}
                        </span>
                      </span>
                    </Label>
                  ))}
                </RadioGroup>
              </FormGroup>
            ) : (
              <p className="px-1 text-xs text-pretty text-muted-foreground">{t("upload.folder.noSpace")}</p>
            )}
          </div>
        )}

        {failure && (
          <p role="alert" className="px-1 text-xs text-destructive">
            {t(failure)}
          </p>
        )}

        <DialogFooter>
          <Button variant="outline" onClick={onDone} disabled={starting}>
            {t("upload.skip")}
          </Button>
          <Button
            variant={replaceable ? "destructive" : "default"}
            disabled={checking || invalid || twinOnly || starting}
            onClick={() => void upload()}
          >
            {t(replaceable ? "upload.replace" : "upload.submit")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
