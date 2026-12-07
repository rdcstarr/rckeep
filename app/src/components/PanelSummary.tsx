import { useTranslation } from "react-i18next";
import type { Listing } from "@/hooks/useArchiveListing";
import { formatFinderDate, formatSize } from "@/lib/format";

/** The archive in two lines, "23 archives, 498 GB" and the newest one; while the storage answers it keeps the same two lines in muted text, and it says nothing when there is nothing to sum up. */
export default function PanelSummary({ listing }: { listing: Listing }) {
  const { t, i18n } = useTranslation();

  if (listing.kind === "loading") {
    return (
      <div className="flex h-8 flex-col border-t px-4 py-2.5 box-content text-[13px] leading-4 text-muted-foreground">
        <span>{t("panel.summary.loading")}</span>
      </div>
    );
  }
  if (listing.kind !== "ready" || listing.archives.length === 0) return null;

  const { archives } = listing;
  const newest = archives.reduce((latest, archive) => (Date.parse(archive.uploaded) > Date.parse(latest.uploaded) ? archive : latest));
  const total = archives.reduce((sum, archive) => sum + archive.size, 0);
  const newestName = t("panel.summary.newest", { name: newest.name });
  const newestDate = t("panel.summary.newestDate", { date: formatFinderDate(newest.uploaded, t, i18n.language) });

  return (
    <div className="box-content flex h-8 flex-col border-t px-4 py-2.5 tabular-nums">
      <span className="truncate text-[13px] leading-4">{t("status.archives", { count: archives.length, size: formatSize(total, i18n.language) })}</span>
      {/* The name gives way to the date when the line is too long. */}
      <span className="flex text-[11px] leading-4 text-muted-foreground" title={newestName + newestDate}>
        <span className="truncate">{newestName}</span>
        <span className="shrink-0 whitespace-pre">{newestDate}</span>
      </span>
    </div>
  );
}
