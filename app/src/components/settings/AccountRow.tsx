import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

interface Props {
  title: string;
  /** What is true about this row, in the 11px line under its title. */
  status?: ReactNode;
  /** Draws the status in red, for a state that needs the owner. */
  problem?: boolean;
  /** The row's one button. */
  action?: ReactNode;
  /** The full text of a title the row cuts, shown as a native caption. */
  caption?: string;
}

/** One row of a settings group: a title with a status line under it and, at the right, the button that changes it. */
export default function AccountRow({ title, status, problem, action, caption }: Props) {
  return (
    <div className="flex min-h-11 items-center gap-3 px-3 py-2">
      <div className="flex min-w-0 flex-1 flex-col">
        <span className="truncate" title={caption}>
          {title}
        </span>
        {status && (
          <span className={cn("text-xs break-words", problem ? "text-destructive" : "text-muted-foreground")}>
            {status}
          </span>
        )}
      </div>
      {action}
    </div>
  );
}
