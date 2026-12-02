import { useState } from "react";
import { LockKeyhole } from "lucide-react";
import { useTranslation } from "react-i18next";
import Screen from "@/components/Screen";
import PasswordFields from "@/components/account/PasswordFields";
import { StatusLine } from "@/components/account/StatusLine";
import { Button } from "@/components/ui/button";
import { accountApi, type AccountError, type AccountStep } from "@/lib/accountApi";
import { accountErrorText, isFloorRefusal, toAccountError } from "@/lib/accountErrors";

interface Props {
  email: string;
  /** True for an account that has no password yet, where the screen says Set instead of Choose a new one. */
  setting: boolean;
  onStep: (step: AccountStep) => void;
  onBack: () => void;
  /** Called with a refusal that ends this step, such as a code whose step is over. */
  onEnded: (error: AccountError) => void;
}

/** The last step of recovering an account: a new password asked twice, checked against the floor before it is sent. */
export default function NewPasswordStep({ email, setting, onStep, onBack, onEnded }: Props) {
  const { t } = useTranslation();
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [busy, setBusy] = useState(false);
  const [floor, setFloor] = useState<string | null>(null);
  const [failure, setFailure] = useState<string | null>(null);

  /** Checks the floor, then sets the password; the password is forgotten as soon as the step ends. */
  async function submit(event: React.FormEvent) {
    event.preventDefault();
    setBusy(true);
    setFloor(null);
    setFailure(null);
    try {
      const refusal = await accountApi.checkPassword(password, email);
      if (refusal) {
        setFloor(accountErrorText(t, { code: refusal }));
        return;
      }
      onStep(await accountApi.finishRecovery(password));
    } catch (error) {
      const refused = toAccountError(error);
      if (refused.code === "code_expired" || refused.code === "session_ended") onEnded(refused);
      else if (isFloorRefusal(refused.code))
        setFloor(accountErrorText(t, refused));
      else setFailure(accountErrorText(t, refused));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Screen
      icon={<LockKeyhole />}
      title={t(setting ? "account.newPassword.titleSet" : "account.newPassword.title")}
      description={t("account.newPassword.description")}
    >
      <form onSubmit={submit} className="flex flex-col gap-5">
        <div className="flex flex-col gap-2">
          {!setting && <StatusLine kind="note">{t("account.newPassword.googleDisconnected")}</StatusLine>}
          <PasswordFields
            email={email}
            password={password}
            repeat={repeat}
            onChange={(next, again) => {
              setPassword(next);
              setRepeat(again);
              setFloor(null);
              setFailure(null);
            }}
            choosing
            busy={busy}
            problem={floor}
            autoFocus
          />
          {busy && <StatusLine kind="busy">{t("account.newPassword.saving")}</StatusLine>}
          {failure && <StatusLine kind="error">{failure}</StatusLine>}
        </div>
        <div className="flex items-center justify-between gap-3">
          <Button type="button" variant="outline" onClick={onBack} disabled={busy}>
            {t("common.cancel")}
          </Button>
          <Button type="submit" disabled={password === "" || repeat !== password || busy}>
            {t(setting ? "account.newPassword.submitSet" : "account.newPassword.submit")}
          </Button>
        </div>
      </form>
    </Screen>
  );
}
