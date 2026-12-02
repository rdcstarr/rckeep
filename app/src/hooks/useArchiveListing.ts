import { useCallback, useEffect, useRef, useState } from "react";
import { api, WRONG_WORDS, type Archive } from "@/lib/api";
import { isUnreachable } from "@/lib/errors";

export type Listing =
  | { kind: "loading" }
  | { kind: "ready"; archives: Archive[] }
  | { kind: "unreachable" }
  | { kind: "failed" };

/** Tells whether two listings hold the same archives, so an unchanged background refresh changes nothing on screen. */
function sameArchives(a: Archive[], b: Archive[]): boolean {
  return a.length === b.length && a.every((archive, index) => {
    const other = b[index];
    return archive.name === other.name && archive.kind === other.kind && archive.size === other.size && archive.uploaded === other.uploaded;
  });
}

/**
 * The archive listing. A foreground load shows the loading view and, on failure, the unavailable view; a quiet load
 * changes nothing on screen unless the list differs, and a failed one is ignored. Only one listing is ever in flight:
 * a request made meanwhile runs once more afterwards. `onRemoved` hears the names that disappeared since the last listing.
 */
export function useArchiveListing(onRemoved: (names: Set<string>) => void, onWrongWords: () => void) {
  const [listing, setListing] = useState<Listing>({ kind: "loading" });
  const inFlight = useRef(false);
  const again = useRef<{ quiet: boolean } | null>(null);
  const shown = useRef(new Set<string>());
  const removed = useRef(onRemoved);
  removed.current = onRemoved;
  const wrongWords = useRef(onWrongWords);
  wrongWords.current = onWrongWords;

  const load = useCallback(async (quiet = false): Promise<void> => {
    if (inFlight.current) {
      // A foreground request outranks quiet ones waiting for the same slot.
      again.current = { quiet: quiet && (again.current?.quiet ?? true) };
      return;
    }
    inFlight.current = true;
    if (!quiet) setListing({ kind: "loading" });
    try {
      const archives = await api.listArchives();
      const fresh = new Set(archives.map((archive) => archive.name));
      const gone = new Set([...shown.current].filter((name) => !fresh.has(name)));
      shown.current = fresh;
      if (gone.size > 0) removed.current(gone);
      setListing((current) => (current.kind === "ready" && sameArchives(current.archives, archives) ? current : { kind: "ready", archives }));
    } catch (error) {
      // The saved words no longer open this bucket's archive: the app asks for the right ones, quietly refreshed or not.
      if (String(error) === WRONG_WORDS) wrongWords.current();
      else if (!quiet) setListing({ kind: isUnreachable(error) ? "unreachable" : "failed" });
    } finally {
      inFlight.current = false;
      const next = again.current;
      again.current = null;
      if (next) void load(next.quiet);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  return { listing, load };
}
