import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

/** A System Settings grouped box: a rounded 10px container whose rows are separated by hairlines and share one label column, as wide as the longest label. */
export function FormGroup({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <div
      className={cn(
        "grid grid-cols-[fit-content(45%)_minmax(0,1fr)_auto] divide-y overflow-hidden rounded-[10px] border bg-alt-row *:col-span-full",
        className,
      )}
    >
      {children}
    </div>
  );
}

interface RowProps {
  label: string;
  /** Turns the label red, as the failed rows of a form are. */
  invalid?: boolean;
  /** Something drawn after the field that is not part of the label, such as a suffix or a button. */
  trailing?: ReactNode;
  children: ReactNode;
}

/** One row of a grouped box: a label that wraps its field, so a click anywhere on the row focuses it. */
export function FormRow({ label, invalid, trailing, children }: RowProps) {
  return (
    <div className="grid min-h-9 grid-cols-subgrid items-center">
      <label
        className={cn(
          "grid min-h-9 cursor-text grid-cols-subgrid items-center pl-3",
          trailing ? "col-span-2" : "col-span-full pr-3 [&>:last-child]:col-[2/-1]",
        )}
      >
        <span className={cn("pr-3 wrap-anywhere", invalid && "text-destructive")}>{label}</span>
        {children}
      </label>
      {trailing && <div className="flex items-center justify-end pr-3">{trailing}</div>}
    </div>
  );
}

/** The class of a text field inside a grouped row: borderless, left-aligned, filling the rest of the row, no ring of its own. */
export const ROW_INPUT =
  "h-auto min-w-0 flex-1 border-0 bg-transparent px-0 shadow-none focus-visible:ring-0 aria-invalid:ring-0 dark:bg-transparent";
