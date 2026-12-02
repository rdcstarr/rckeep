import type { ReactNode } from "react";
import { isMacOS } from "@/lib/platform";

interface Props {
  title: string;
  /** A lighter line after the title, such as the path inside an archive. */
  titleSuffix?: string;
  /** A control drawn before the title, such as Back. */
  leading?: ReactNode;
  children?: ReactNode;
}

/** The 52pt toolbar and drag region of macOS 26: everything centred on the traffic lights' line, a single-line 15pt title, glass controls on the right. */
export default function TopBar({ title, titleSuffix, leading, children }: Props) {
  return (
    <header
      data-tauri-drag-region
      className="flex h-[52px] shrink-0 items-center gap-2 border-b pr-3"
      // Finder's content starts at 92pt, clear of the traffic lights; the overlay title bar puts them on the window's left edge.
      style={{ paddingLeft: isMacOS() ? 92 : 16 }}
    >
      {leading}
      <h1 data-tauri-drag-region className="min-w-0 truncate text-[15px] leading-5 font-bold">
        {title}
        {titleSuffix && <span className="ml-2 font-normal text-muted-foreground">{titleSuffix}</span>}
      </h1>
      <div data-tauri-drag-region className="h-full flex-1" />
      <div className="flex shrink-0 items-center gap-2">{children}</div>
    </header>
  );
}
