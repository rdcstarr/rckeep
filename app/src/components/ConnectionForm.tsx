import { useEffect, useRef, useState, type ReactNode } from "react";
import { CircleAlert, CircleCheck, Eye, EyeOff, LockOpen } from "lucide-react";
import { useTranslation } from "react-i18next";
import { FormGroup, FormRow, ROW_INPUT } from "@/components/FormGroup";
import MacAlert from "@/components/MacAlert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Spinner } from "@/components/ui/spinner";
import { accountErrorText, toAccountError } from "@/lib/accountErrors";
import type { AccountError } from "@/lib/accountApi";
import {
  api,
  BUSY,
  PLAIN_HTTP,
  type ConnectionField,
  type ConnectionInput,
  type SavedConnection,
  type Stage,
  type TestResult,
  UPDATING,
} from "@/lib/api";
import { cn } from "@/lib/utils";

/** How long the fields stay unchanged before the connection is tested. */
export const CONNECT_DEBOUNCE_MS = 600;

/** How long "connected" stays on screen before the app moves on. */
const OK_PAUSE_MS = 900;

type FieldName = keyof ConnectionInput;

type Status =
  | { kind: "idle" }
  | { kind: "testing" }
  | { kind: "tested" }
  | { kind: "saving" }
  | { kind: "ok" }
  | { kind: "account"; error: AccountError }
  | { kind: "failed"; result: Extract<TestResult, { ok: false }> }
  | { kind: "refused"; reason: Refusal }
  | { kind: "error" };

/** Why the backend refused to save values that work: transfers running, an update installing, or the account already keeping its one storage. */
type Refusal = "busy" | "updating" | "account";

const REFUSALS: Record<string, Refusal> = {
  [BUSY]: "busy",
  [UPDATING]: "updating",
};

const FIELDS_OF: Record<ConnectionField, FieldName[]> = {
  address: ["address"],
  keys: ["accessKeyId", "secretKey"],
  bucket: ["bucket"],
};

interface Props {
  initial?: SavedConnection | null;
  /** True while a transfer is queued or running: a save refused for it is tried again once it ends. */
  transfersBusy?: boolean;
  /** Locks the address and bucket of the saved connection, so only the keys are edited. */
  locked?: boolean;
  /** Drawn at the left of Save's row, which is then there from the start, with Save waiting for values that work. */
  leading?: ReactNode;
  /** Focuses the first editable row when the form appears. */
  autoFocus?: boolean;
  /** Called when another Mac changed the storage first, so the owner's screen can show the current values. */
  onConflict?: () => void;
  onConnected: (stage: Stage) => void;
}

/** The four connection rows in a grouped box, the single status line under them and a Save button once the values work. */
export default function ConnectionForm({
  initial,
  transfersBusy = false,
  locked = false,
  leading,
  autoFocus = false,
  onConflict,
  onConnected,
}: Props) {
  const { t } = useTranslation();
  const [values, setValues] = useState<ConnectionInput>({
    address: initial?.address ?? "",
    bucket: initial?.bucket ?? "",
    accessKeyId: initial?.accessKeyId ?? "",
    secretKey: "",
  });
  const [status, setStatus] = useState<Status>({ kind: "idle" });
  const [attempt, setAttempt] = useState(0);
  const [secretShown, setSecretShown] = useState(false);
  // The question about an address that is not encrypted; the yes is sent with the save it is asked for and kept nowhere.
  const [askingPlainHttp, setAskingPlainHttp] = useState(false);
  const onConnectedRef = useRef(onConnected);
  onConnectedRef.current = onConnected;
  const onConflictRef = useRef(onConflict);
  onConflictRef.current = onConflict;
  const proceed = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  // Set once the values tested well and cleared as soon as they change: that is when Save is offered.
  const [canSave, setCanSave] = useState(false);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      clearTimeout(proceed.current);
    };
  }, []);
  // A refusal for the transfers is retried by itself once per time the queue empties, so a refusal that persists cannot loop.
  const retried = useRef(false);

  /** Saves values that passed the test and moves on after a pause; a form that is gone drops the answer. */
  async function save(current: ConnectionInput, plainHttpAgreed = false) {
    try {
      const stage = await api.saveConnection(current, plainHttpAgreed);
      if (!mounted.current) return;
      setStatus({ kind: "ok" });
      proceed.current = setTimeout(() => onConnectedRef.current(stage), OK_PAUSE_MS);
    } catch (failure) {
      if (!mounted.current) return;
      if (String(failure) === PLAIN_HTTP) {
        setStatus({ kind: "tested" });
        setAskingPlainHttp(true);
        return;
      }
      // Only a refusal the account service itself gave is told in its words; the storage's own are text.
      const error = typeof failure === "object" ? toAccountError(failure) : { code: "other" as const };
      const reason = error.code === "conflict" ? "account" : REFUSALS[String(failure)];
      if (reason) setStatus({ kind: "refused", reason });
      else if (error.code !== "other") setStatus({ kind: "account", error });
      else setStatus({ kind: "error" });
      if (error.code === "conflict") onConflictRef.current?.();
    }
  }

  useEffect(() => {
    setCanSave(false);
    setAskingPlainHttp(false);
    if (Object.values(values).some((value) => value.trim() === "")) {
      setStatus({ kind: "idle" });
      return;
    }

    let stale = false;
    const test = setTimeout(async () => {
      setStatus({ kind: "testing" });
      try {
        const result = await api.testConnection(values);
        if (stale) return;
        if (!result.ok) {
          setStatus({ kind: "failed", result });
          return;
        }
        setStatus({ kind: "tested" });
        setCanSave(true);
      } catch {
        if (!stale) setStatus({ kind: "error" });
      }
    }, CONNECT_DEBOUNCE_MS);

    return () => {
      stale = true;
      clearTimeout(test);
      clearTimeout(proceed.current);
    };
  }, [values, attempt]);

  useEffect(() => {
    if (transfersBusy) {
      retried.current = false;
    } else if (status.kind === "refused" && status.reason === "busy" && !retried.current) {
      retried.current = true;
      setAttempt((count) => count + 1);
    }
  }, [transfersBusy, status]);

  const saveable = canSave && status.kind !== "saving" && status.kind !== "ok";
  const marked = status.kind === "failed" ? FIELDS_OF[status.result.field] : [];

  /** Renders one labelled row, its label red when the failed test points at it. */
  function row(
    name: FieldName,
    label: string,
    extra: React.ComponentProps<typeof Input> = {},
    trailing?: React.ReactNode,
  ) {
    const fixed = locked && (name === "address" || name === "bucket");
    return (
      <FormRow label={label} invalid={marked.includes(name)} trailing={trailing}>
        <Input
          id={`connection-${name}`}
          value={values[name]}
          onChange={(event) => setValues({ ...values, [name]: event.target.value })}
          aria-invalid={marked.includes(name) || undefined}
          aria-describedby="connection-result"
          autoComplete="off"
          autoCapitalize="off"
          spellCheck={false}
          readOnly={fixed || status.kind === "saving"}
          autoFocus={autoFocus && name === (locked ? "accessKeyId" : "address")}
          className={cn(ROW_INPUT, fixed && "truncate text-muted-foreground")}
          {...extra}
        />
      </FormRow>
    );
  }

  return (
    <div className="flex flex-col gap-2">
      <FormGroup>
        {row(
          "address",
          t("connect.fields.address"),
          { placeholder: t("connect.fields.addressPlaceholder"), inputMode: "url" },
          // Only a locked address is still the saved one, which is what the warning is about.
          locked && initial?.plainHttp && (
            <span className="shrink-0 text-xs text-muted-foreground">{t("connect.fields.notEncrypted")}</span>
          ),
        )}
        {row("bucket", t("connect.fields.bucket"), { placeholder: t("connect.fields.bucketPlaceholder") })}
        {row("accessKeyId", t("connect.fields.accessKeyId"))}
        {row(
          "secretKey",
          t("connect.fields.secretKey"),
          { type: secretShown ? "text" : "password" },
          <Button
            type="button"
            variant="toolbar"
            size="icon-xs"
            aria-label={t(secretShown ? "connect.fields.hideSecret" : "connect.fields.showSecret")}
            onClick={() => setSecretShown(!secretShown)}
            className="-mr-1"
          >
            {secretShown ? <EyeOff /> : <Eye />}
          </Button>,
        )}
      </FormGroup>
      <StatusLine status={status} keysOnly={locked} onRetry={() => setAttempt((count) => count + 1)} />
      {(leading || saveable) && (
        <div className="flex items-center justify-between gap-3">
          {leading}
          <Button
            type="button"
            className="ml-auto"
            disabled={!saveable}
            onClick={() => {
              setStatus({ kind: "saving" });
              void save(values);
            }}
          >
            {t("connect.save")}
          </Button>
        </div>
      )}
      <MacAlert
        open={askingPlainHttp}
        onOpenChange={setAskingPlainHttp}
        icon={<LockOpen />}
        title={t("connect.plainHttp.title")}
        description={t("connect.plainHttp.description")}
      >
        <Button
          variant="outline"
          onClick={() => {
            setAskingPlainHttp(false);
            setStatus({ kind: "saving" });
            void save(values, true);
          }}
        >
          {t("connect.plainHttp.confirm")}
        </Button>
        <Button autoFocus className="focus-visible:ring-0" onClick={() => setAskingPlainHttp(false)}>
          {t("common.cancel")}
        </Button>
      </MacAlert>
    </div>
  );
}

/** The one line under the box: idle hint, "Testing…", a green "Connected", or the problem in red. */
function StatusLine({ status, keysOnly, onRetry }: { status: Status; keysOnly: boolean; onRetry: () => void }) {
  const { t } = useTranslation();
  const failure = status.kind === "failed" ? status.result : null;
  const problem = failure || status.kind === "refused" || status.kind === "error" || status.kind === "account";

  return (
    <div
      id="connection-result"
      role="status"
      aria-live="polite"
      className={cn(
        "flex min-h-8 items-start gap-1.5 px-1 text-xs",
        status.kind === "ok" && "text-success",
        problem && "text-destructive",
        (status.kind === "idle" || status.kind === "testing" || status.kind === "saving" || status.kind === "tested") &&
          "text-muted-foreground",
      )}
    >
      {(status.kind === "testing" || status.kind === "saving") && (
        <Spinner className="mt-0.5 size-3 shrink-0" />
      )}
      {status.kind === "ok" && <CircleCheck className="mt-0.5 size-3.5 shrink-0" />}
      {problem && <CircleAlert className="mt-0.5 size-3.5 shrink-0" />}
      <div className="min-w-0 flex-1">
        {/* The page that locks the address already tells how the keys are tested, above the box. */}
        {status.kind === "idle" && !keysOnly && t("connect.status.idle")}
        {status.kind === "testing" && t("connect.status.testing")}
        {status.kind === "saving" && t("connect.status.saving")}
        {status.kind === "tested" && t("connect.status.tested")}
        {status.kind === "account" && accountErrorText(t, status.error, "storage")}
        {status.kind === "ok" && t("connect.status.ok")}
        {status.kind === "refused" && (
          <>
            <p>{t(`connect.failure.${status.reason}`)}</p>
            {(status.reason === "busy" || status.reason === "updating") && (
              <Button type="button" variant="outline" size="sm" className="mt-1" onClick={onRetry}>
                {t("common.retry")}
              </Button>
            )}
          </>
        )}
        {status.kind === "error" && t("connect.failure.request")}
        {failure && (
          <>
            <p>{t(`connect.failure.${failure.reason}`)}</p>
            {failure.reason === "other" && failure.detail && (
              <p className="mt-0.5 break-words text-muted-foreground" data-selectable>
                {failure.detail}
              </p>
            )}
          </>
        )}
      </div>
    </div>
  );
}
