import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import MacAlert from "@/components/MacAlert";
import { Button } from "@/components/ui/button";

interface Props {
  open: boolean;
  icon: ReactNode;
  title: string;
  description: string;
  /** The words on the red button that does it. */
  confirm: string;
  /** Does the thing and then tells the screen; a rejection keeps the alert open with `errorText` of it. */
  run: () => Promise<void>;
  /** The red line a failure of `run` is told in. */
  errorText: (failure: unknown) => string;
  /** Called when the alert is dismissed: Cancel, Escape or a click outside, none of which work while `run` is in flight. */
  onClose: () => void;
  /** Told when `run` starts and when it ends, so the screen can leave its reply to decide while it is in flight. */
  onWorkingChange?: (working: boolean) => void;
}

/** The alert before something that cannot be taken back: a red confirm button, Cancel as the default, and the reason when `run` fails. */
export default function ConfirmAlert({
  open,
  icon,
  title,
  description,
  confirm,
  run,
  errorText,
  onClose,
  onWorkingChange,
}: Props) {
  const { t } = useTranslation();
  const [working, setWorking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  /** Runs the action, keeping the alert open with the reason when it fails. */
  async function confirmed() {
    setWorking(true);
    setError(null);
    onWorkingChange?.(true);
    try {
      await run();
    } catch (failure) {
      setError(errorText(failure));
    } finally {
      setWorking(false);
      onWorkingChange?.(false);
    }
  }

  /** Dismisses the alert and forgets the red line, so it does not greet the next opening. */
  function dismiss() {
    setError(null);
    onClose();
  }

  return (
    <MacAlert
      open={open}
      onOpenChange={(next) => {
        if (!next && !working) dismiss();
      }}
      icon={icon}
      title={title}
      description={description}
      error={error}
    >
      <Button variant="destructive" disabled={working} onClick={() => void confirmed()}>
        {confirm}
      </Button>
      <Button disabled={working} autoFocus className="focus-visible:ring-0" onClick={dismiss}>
        {t("common.cancel")}
      </Button>
    </MacAlert>
  );
}
