import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { FormGroup } from "@/components/FormGroup";
import { Switch } from "@/components/ui/switch";
import { appApi } from "@/lib/api";

/** The settings line with the Open at login switch, which shows what is really set on this Mac and says when it could not be changed. */
export default function LoginRow() {
  const { t } = useTranslation();
  const id = useId();
  // Null until the first answer; the switch keeps its place and cannot be pressed meanwhile.
  const [on, setOn] = useState<boolean | null>(null);
  const [changing, setChanging] = useState(false);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    appApi.openAtLogin().then(setOn).catch(() => setOn(null));
  }, []);

  /** Sets the login item and shows what the Mac says is set; after a refusal it reads that again. */
  async function change(next: boolean) {
    setChanging(true);
    try {
      setOn(await appApi.setOpenAtLogin(next));
      setFailed(false);
    } catch {
      setFailed(true);
      await appApi.openAtLogin().then(setOn).catch(() => {});
    } finally {
      setChanging(false);
    }
  }

  return (
    <FormGroup className="mt-3">
      <div className="flex min-h-11 items-center gap-3 px-3 py-2">
        <div className="flex min-w-0 flex-1 flex-col">
          <label htmlFor={id}>{t("login.label")}</label>
          <span id={`${id}-hint`} className="text-xs text-muted-foreground">
            {t("login.hint")}
          </span>
          <span role="status" className="text-xs text-destructive">
            {failed && t("login.failed")}
          </span>
        </div>
        <Switch
          id={id}
          aria-describedby={`${id}-hint`}
          checked={on === true}
          disabled={on === null || changing}
          onCheckedChange={(next) => void change(next)}
        />
      </div>
    </FormGroup>
  );
}
