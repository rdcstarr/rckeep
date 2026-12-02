/** Finder's status bar: 24pt, a hairline on top, one centred 11pt line such as "5 archives, 498 GB". */
export default function StatusBar({ text }: { text: string }) {
  return (
    <footer className="flex h-6 shrink-0 items-center justify-center border-t text-xs text-muted-foreground tabular-nums">
      {text}
    </footer>
  );
}
