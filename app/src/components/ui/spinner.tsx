import { cn } from "@/lib/utils";

/** The turning ring shown while something loads; `className` gives its size and margin. */
export function Spinner({ className }: { className: string }) {
  return (
    <span
      className={cn(className, "animate-spin rounded-full border-[1.5px] border-tertiary border-t-muted-foreground")}
    />
  );
}
