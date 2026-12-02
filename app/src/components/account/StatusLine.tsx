import type { ReactNode } from "react";
import { CircleAlert, CircleCheck } from "lucide-react";
import { Spinner } from "@/components/ui/spinner";
import { cn } from "@/lib/utils";

interface Props {
  /** A spinner while something is sent, a red problem, a green confirmation, or a plain note. */
  kind: "busy" | "error" | "ok" | "note";
  children: ReactNode;
  /** Leaves out the line's own role, for a line inside a region that is announced as a whole. */
  silent?: boolean;
  /** Centres the line and its text as a whole. */
  centered?: boolean;
  className?: string;
}

/** One status line under a form, in the same 11px form the connection screen uses; an error is announced as an alert, and a confirmation keeps its text in the label colour with only its icon green. */
export function StatusLine({ kind, children, silent, centered, className }: Props) {
  return (
    <p
      role={silent ? undefined : kind === "error" ? "alert" : kind === "note" ? undefined : "status"}
      className={cn(
        "flex items-start gap-1.5 px-1 text-xs",
        kind === "error" && "text-destructive",
        (kind === "busy" || kind === "note") && "text-muted-foreground",
        centered && "justify-center",
        className,
      )}
    >
      {kind === "busy" && (
        <Spinner className="mt-0.5 size-3 shrink-0" />
      )}
      {kind === "ok" && <CircleCheck className="mt-0.5 size-3.5 shrink-0 text-success" />}
      {kind === "error" && <CircleAlert className="mt-0.5 size-3.5 shrink-0" />}
      <span className={cn("min-w-0 break-words", centered ? "text-center" : "flex-1")}>{children}</span>
    </p>
  );
}
