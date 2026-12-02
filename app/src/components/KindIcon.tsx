import { cn } from "@/lib/utils";

export type Kind = "folder" | "zip" | "file";

interface Props {
  kind: Kind;
  size?: number;
  /** Draws the icon in white, for a row selected in a focused window. */
  onAccent?: boolean;
  className?: string;
}

/** Picks the icon kind of an archive from what it is and what it is called. */
export function kindOf(kind: "file" | "folder", name: string): Kind {
  if (kind === "folder") return "folder";
  return name.endsWith(".zip") ? "zip" : "file";
}

/** A small flat icon in the Finder manner: a soft blue folder, a gray document, a gray document with a zipper. */
export default function KindIcon({ kind, size = 16, onAccent = false, className }: Props) {
  const white = "#ffffff";

  return (
    <svg aria-hidden viewBox="0 0 16 16" width={size} height={size} className={cn("shrink-0", className)}>
      {kind === "folder" ? (
        <>
          <path
            d="M1.5 4A1.5 1.5 0 0 1 3 2.5h2.9c.4 0 .8.2 1.1.5l.8.9H13A1.5 1.5 0 0 1 14.5 5.4V12A1.5 1.5 0 0 1 13 13.5H3A1.5 1.5 0 0 1 1.5 12z"
            fill={onAccent ? white : "#3b9bf5"}
            fillOpacity={onAccent ? 0.75 : 1}
          />
          <path
            d="M1.5 6.4A1.5 1.5 0 0 1 3 4.9h10a1.5 1.5 0 0 1 1.5 1.5V12a1.5 1.5 0 0 1-1.5 1.5H3A1.5 1.5 0 0 1 1.5 12z"
            fill={onAccent ? white : "#6bb5f8"}
          />
        </>
      ) : (
        <>
          <path
            d="M3.5 1.5h5.6L12.5 4.9V13a1.5 1.5 0 0 1-1.5 1.5H3.5A1.5 1.5 0 0 1 2 13V3a1.5 1.5 0 0 1 1.5-1.5z"
            fill={onAccent ? white : "#c7c7cc"}
          />
          <path d="M9.1 1.5v2.4a1 1 0 0 0 1 1h2.4z" fill={onAccent ? white : "#a1a1a6"} fillOpacity={onAccent ? 0.55 : 1} />
          {kind === "zip" && (
            <g fill={onAccent ? "#007aff" : "#6e6e73"}>
              <rect x="6.6" y="6" width="1.6" height="1.2" />
              <rect x="6.6" y="8.4" width="1.6" height="1.2" />
              <rect x="6.6" y="10.8" width="1.6" height="1.2" />
              <rect x="7.6" y="7.2" width="1.6" height="1.2" />
              <rect x="7.6" y="9.6" width="1.6" height="1.2" />
            </g>
          )}
        </>
      )}
    </svg>
  );
}
