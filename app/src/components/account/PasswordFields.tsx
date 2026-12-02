import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { Eye, EyeOff } from "lucide-react";
import { useTranslation } from "react-i18next";
import { FormGroup, FormRow, ROW_INPUT } from "@/components/FormGroup";
import { StatusLine } from "@/components/account/StatusLine";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { accountApi } from "@/lib/accountApi";
import { accountErrorText, toAccountError } from "@/lib/accountErrors";
import { copySecret } from "@/lib/copySecret";

interface Props {
  /** The account's address, which the service counts as guessable when the passphrase is made. */
  email: string;
  password: string;
  repeat: string;
  onChange: (password: string, repeat: string) => void;
  /** True when a new password is being chosen: it is asked twice and a passphrase can be generated. */
  choosing: boolean;
  label?: string;
  repeatLabel?: string;
  /** The floor's refusal, shown in red under the fields. */
  problem?: string | null;
  /** Marks the password row as the wrong one, for a refusal that is about it; when choosing, the floor's problem marks it as well. */
  invalid?: boolean;
  /** True while the form is being sent: the fields and Generate wait. */
  busy?: boolean;
  autoFocus?: boolean;
  /** Rows drawn above the password in the same box, such as the email. */
  children?: ReactNode;
}

/** The password rows of a grouped box with show/hide; when choosing, a repeat row, the floor in words and a generated passphrase shown once. */
export default function PasswordFields({
  email,
  password,
  repeat,
  onChange,
  choosing,
  label,
  repeatLabel,
  problem,
  invalid,
  busy = false,
  autoFocus,
  children,
}: Props) {
  const { t } = useTranslation();
  const problemId = useId();
  const [shown, setShown] = useState(false);
  const [generated, setGenerated] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [repeatLeft, setRepeatLeft] = useState(false);
  // Which asking for a passphrase counts: a typing or leaving the screen makes the answer of an earlier one stale.
  const run = useRef(0);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  // A repeat shorter than the password is only called different once the field is left, so typing it is not nagged.
  const mismatch = choosing && repeat !== "" && repeat !== password && (repeat.length >= password.length || repeatLeft);
  const passwordInvalid = invalid ?? (choosing && Boolean(problem));
  const hasProblemLine = choosing || Boolean(problem);

  /** Asks the Mac for a passphrase that passes the floor and fills both fields with it. */
  async function generate() {
    setFailure(null);
    const mine = ++run.current;
    try {
      const passphrase = await accountApi.generatePassphrase(email);
      if (!mounted.current || mine !== run.current) return;
      setGenerated(passphrase);
      setCopied(false);
      onChange(passphrase, passphrase);
    } catch (error) {
      if (mounted.current && mine === run.current) setFailure(accountErrorText(t, toAccountError(error)));
    }
  }

  /** Copies the generated passphrase as a secret the clipboard gives up after a minute. */
  async function copy() {
    try {
      await copySecret(generated ?? "");
    } catch {
      setFailure(t("create.copyFailed"));
      return;
    }
    setFailure(null);
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  }

  /** Types into one of the fields; a hand-made password replaces the generated one on screen. */
  function type(nextPassword: string, nextRepeat: string) {
    run.current += 1;
    setFailure(null);
    setGenerated(null);
    onChange(nextPassword, nextRepeat);
  }

  return (
    <div className="flex flex-col gap-2">
      <FormGroup>
        {children}
        <FormRow
          label={label ?? t("account.password.label")}
          invalid={passwordInvalid}
          trailing={
            <Button
              type="button"
              variant="toolbar"
              size="icon-xs"
              aria-label={t(shown ? "account.password.hide" : "account.password.show")}
              aria-pressed={shown}
              onClick={() => setShown(!shown)}
              className="-mr-1"
            >
              {shown ? <EyeOff /> : <Eye />}
            </Button>
          }
        >
          <Input
            type={shown ? "text" : "password"}
            value={password}
            onChange={(event) => type(event.target.value, repeat)}
            autoFocus={autoFocus}
            readOnly={busy}
            aria-invalid={passwordInvalid || undefined}
            aria-describedby={hasProblemLine ? problemId : undefined}
            autoComplete={choosing ? "new-password" : "current-password"}
            autoCapitalize="off"
            spellCheck={false}
            className={ROW_INPUT}
          />
        </FormRow>
        {choosing && (
          <FormRow label={repeatLabel ?? t("account.password.repeat")} invalid={mismatch}>
            <Input
              type={shown ? "text" : "password"}
              value={repeat}
              onChange={(event) => {
                setRepeatLeft(false);
                type(password, event.target.value);
              }}
              onBlur={() => setRepeatLeft(true)}
              readOnly={busy}
              aria-invalid={mismatch || undefined}
              aria-describedby={problemId}
              autoComplete="new-password"
              autoCapitalize="off"
              spellCheck={false}
              className={ROW_INPUT}
            />
          </FormRow>
        )}
      </FormGroup>
      {choosing && (
        <>
          <div id={problemId}>
            {problem && <StatusLine kind="error">{problem}</StatusLine>}
            {!problem && mismatch && <StatusLine kind="error">{t("account.password.mismatch")}</StatusLine>}
            {!problem && !mismatch && <StatusLine kind="note">{t("account.password.floor")}</StatusLine>}
            {failure && <StatusLine kind="error">{failure}</StatusLine>}
          </div>
          <div className="flex">
            <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => void generate()}>
              {t("account.password.generate")}
            </Button>
          </div>
          {generated && (
            <div className="flex flex-col gap-1.5 rounded-[10px] border bg-alt-row px-3 py-2">
              <p className="text-xs text-muted-foreground">{t("account.password.generated")}</p>
              <p data-selectable className="font-medium break-words">
                {generated}
              </p>
              <div className="flex">
                <Button type="button" variant="outline" size="sm" onClick={() => void copy()}>
                  {copied ? t("create.copied") : t("account.password.copy")}
                </Button>
              </div>
            </div>
          )}
        </>
      )}
      {!choosing && problem && (
        <div id={problemId}>
          <StatusLine kind="error">{problem}</StatusLine>
        </div>
      )}
    </div>
  );
}
