import { nativeApi } from "@/lib/api";

const cache = new Map<string, Promise<string | null>>();

/** Runs a native-artwork request once per key; a failed request counts as "no artwork" so the SVG fallback is used. */
function cached(key: string, load: () => Promise<string | null>): Promise<string | null> {
  let pending = cache.get(key);
  if (!pending) {
    pending = Promise.resolve().then(load).catch(() => null);
    cache.set(key, pending);
  }
  return pending;
}

/** Finder's icon for a folder ("folder") or a file extension, as a data URL, or null when the Mac cannot draw it. */
export function loadFileIcon(kind: string, size: number): Promise<string | null> {
  return cached(`file:${kind}:${size}`, () => nativeApi.fileIcon(kind, size));
}

/** An SF Symbol as a black-on-transparent data URL for a CSS mask, or null when the Mac cannot draw it. */
export function loadSymbol(name: string, size: number, weight: "regular" | "medium" | "semibold"): Promise<string | null> {
  return cached(`symbol:${name}:${size}:${weight}`, () => nativeApi.symbol(name, size, weight));
}

/** Forgets every cached artwork (tests start from a clean cache). */
export function clearNativeCache(): void {
  cache.clear();
}

/** The extension of a file name in lower case, or "" when it has none. */
export function extensionOf(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
}
