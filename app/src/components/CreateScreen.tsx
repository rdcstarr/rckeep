import { useCallback, useEffect, useRef, useState } from "react";
import { CircleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import LeaveButton, { type LeaveProps } from "@/components/LeaveButton";
import Screen from "@/components/Screen";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { api } from "@/lib/api";
import { failureText } from "@/lib/errors";

interface Props extends LeaveProps {
  onDone: () => void;
  /** Told whether the account may take the window elsewhere: true only on the failure, never while the archive is being made. */
  onFollowable?: (followable: boolean) => void;
}

/** Makes the archive with the account's words, so there is nothing to show or to check, and opens the library; a failure leaves Log out beside Try again. */
export default function CreateScreen({ onDone, onFollowable, ...leave }: Props) {
  const { t } = useTranslation();
  const [failure, setFailure] = useState<string | null>(null);
  const onDoneRef = useRef(onDone);
  onDoneRef.current = onDone;

  const load = useCallback(async () => {
    setFailure(null);
    try {
      await api.createArchive();
      onDoneRef.current();
    } catch (error) {
      setFailure(failureText(t, error));
    }
  }, [t]);

  useEffect(() => {
    onFollowable?.(failure !== null);
    return () => onFollowable?.(false);
  }, [failure, onFollowable]);

  useEffect(() => {
    void load();
  }, [load]);

  if (failure) {
    return (
      <Screen>
        <p role="alert" className="flex items-start justify-center gap-2 text-center text-sm">
          <CircleAlert className="mt-0.5 size-4 shrink-0 text-destructive" />
          {failure}
        </p>
        <div className="flex items-center justify-center gap-2">
          <LeaveButton {...leave} />
          <Button variant="outline" onClick={() => void load()}>
            {t("common.retry")}
          </Button>
        </div>
      </Screen>
    );
  }

  return (
    <Screen>
      <p role="status" className="flex items-center justify-center gap-2 text-sm text-muted-foreground">
        <Spinner className="size-3.5" />
        {t("create.preparing")}
      </p>
    </Screen>
  );
}
