import { useEffect, useState, type ReactNode } from "react";
import KindIcon, { kindOf } from "@/components/KindIcon";
import { extensionOf, loadFileIcon, loadSymbol } from "@/lib/native";
import { cn } from "@/lib/utils";

/** Waits for a native artwork request: undefined while it runs, then the data URL or null. */
function useArtwork(load: () => Promise<string | null>, key: string): string | null | undefined {
  const [artwork, setArtwork] = useState<string | null | undefined>(undefined);

  useEffect(() => {
    let alive = true;
    setArtwork(undefined);
    load().then((url) => alive && setArtwork(url));
    return () => {
      alive = false;
    };
    // `key` stands for the request; `load` is a new function every render.
  }, [key]);

  return artwork;
}

interface FileIconProps {
  kind: "file" | "folder";
  name: string;
  size?: number;
  /** Tints the SVG fallback white, for a row selected in a focused window. */
  onAccent?: boolean;
}

/** Finder's own icon for a folder or a file type, drawn by macOS; the flat SVG icon stands in until it arrives or where macOS cannot draw it. */
export function FileIcon({ kind, name, size = 16, onAccent }: FileIconProps) {
  const key = kind === "folder" ? "folder" : extensionOf(name);
  const url = useArtwork(() => loadFileIcon(key, size), `${key}:${size}`);

  if (!url) return <KindIcon kind={kindOf(kind, name)} size={size} onAccent={onAccent} />;
  return <img aria-hidden alt="" src={url} width={size} height={size} draggable={false} className="shrink-0" />;
}

interface SymbolIconProps {
  /** The SF Symbol name, such as "trash". */
  name: string;
  /** What draws instead where macOS cannot: normally the lucide icon of the same meaning. */
  fallback: ReactNode;
  size?: number;
  weight?: "regular" | "medium" | "semibold";
  className?: string;
}

/** An SF Symbol drawn by macOS and used as a mask so it takes the text colour; the fallback icon stands in until it arrives or elsewhere. */
export function SymbolIcon({ name, fallback, size = 16, weight = "regular", className }: SymbolIconProps) {
  const url = useArtwork(() => loadSymbol(name, size, weight), `${name}:${size}:${weight}`);

  if (!url) return <>{fallback}</>;
  return (
    <span
      aria-hidden
      data-symbol={name}
      className={cn("inline-block shrink-0 bg-current", className)}
      style={{
        width: size,
        height: size,
        maskImage: `url(${url})`,
        WebkitMaskImage: `url(${url})`,
        maskSize: "contain",
        WebkitMaskSize: "contain",
        maskRepeat: "no-repeat",
        WebkitMaskRepeat: "no-repeat",
        maskPosition: "center",
        WebkitMaskPosition: "center",
      }}
    />
  );
}
