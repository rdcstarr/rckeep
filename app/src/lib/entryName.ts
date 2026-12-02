/** Characters that are invisible or change the layout of the text, except the two joiners that Persian and emoji need. */
const HIDDEN = /[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\u115F\u1160\u3164\uFFA0\u2800]/gu;

/** The most code points a name can hold and still be shown whole. */
const WHOLE = 24;

/** The most code points of a long name that stay visible at its end. */
const TAIL = 16;

/** How many code points before the extension stay visible with it. */
const BEFORE_EXTENSION = 4;

/** How many code points at the end of a name with no extension stay visible. */
const TAIL_WITHOUT_EXTENSION = 8;

/** Replaces every invisible or layout-changing character of a name with U+FFFD, so the name cannot be disguised. */
export function displayName(name: string): string {
  return name.replace(HIDDEN, (character) => (character === "\u200C" || character === "\u200D" ? character : "\uFFFD"));
}

/** Cuts an already displayed name for its middle to be dropped: the head may shrink, the tail holds the extension and always stays visible. */
export function splitName(name: string): { head: string; tail: string } {
  const points = Array.from(name);
  if (points.length <= WHOLE) return { head: name, tail: "" };

  const dot = points.lastIndexOf(".");
  const hasExtension = dot > 0 && dot < points.length - 1;
  const start = hasExtension
    ? Math.max(points.length - TAIL, dot - BEFORE_EXTENSION)
    : points.length - TAIL_WITHOUT_EXTENSION;

  return { head: points.slice(0, start).join(""), tail: points.slice(start).join("") };
}
