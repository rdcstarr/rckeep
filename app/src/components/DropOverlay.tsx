import { useTranslation } from "react-i18next";

/** The drop highlight over the content area, like Finder's drop target: a 3px accent inset border on a faint accent fill. */
export default function DropOverlay() {
  const { t } = useTranslation();

  return (
    <div
      role="status"
      aria-label={t("library.dropOverlay")}
      className="pointer-events-none absolute inset-1 z-20 animate-fade rounded-lg border-[3px] border-primary bg-primary/6"
    />
  );
}
