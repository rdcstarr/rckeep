import { displayName, splitName } from "@/lib/entryName";
import { cn } from "@/lib/utils";

interface Props {
  name: string;
  className?: string;
}

/** A name from inside an archive on one left-to-right line, its disguising characters shown as marks and its end always visible. */
export default function EntryName({ name, className }: Props) {
  const shown = displayName(name);
  const { head, tail } = splitName(shown);

  return (
    // Spaces stay as typed, so a run of them cannot push the end of the name out of sight.
    <span dir="ltr" title={shown} className={cn("flex min-w-0 whitespace-pre", className)}>
      <bdi className="min-w-0 overflow-hidden text-ellipsis">{head}</bdi>
      {tail && <bdi className="shrink-0">{tail}</bdi>}
    </span>
  );
}
