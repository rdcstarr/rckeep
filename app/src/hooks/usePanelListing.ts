import { useCallback, useEffect, useRef, useState } from "react";
import type { Listing } from "@/hooks/useArchiveListing";
import { api } from "@/lib/api";
import { isUnreachable } from "@/lib/errors";

/** The archive listing the panel summarises: read once each time the panel is opened, and again on `load`; the last answer stays on screen while a new one is read. */
export function usePanelListing(opened: number) {
  const [listing, setListing] = useState<Listing>({ kind: "loading" });
  // Only the answer of the latest request counts.
  const latest = useRef(0);

  const load = useCallback(async (showLoading = false) => {
    const mine = ++latest.current;
    if (showLoading) setListing({ kind: "loading" });
    try {
      const archives = await api.listArchives();
      if (mine === latest.current) setListing({ kind: "ready", archives });
    } catch (error) {
      if (mine === latest.current) setListing({ kind: isUnreachable(error) ? "unreachable" : "failed" });
    }
  }, []);

  useEffect(() => {
    if (opened > 0) void load();
  }, [opened, load]);

  return { listing, load };
}
