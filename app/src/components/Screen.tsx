import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

interface Props {
  /** A line icon drawn 56px high in system blue above the title. */
  icon?: ReactNode;
  title?: string;
  description?: string;
  children: ReactNode;
  className?: string;
}

/** A setup-assistant screen: no card, the content centred in the window at 420px at most, under an icon, a title and a subtitle. */
export default function Screen({ icon, title, description, children, className }: Props) {
  return (
    <main className="min-h-0 flex-1 overflow-y-auto">
      <div className={cn("mx-auto flex min-h-full w-full max-w-[420px] flex-col justify-center gap-5 px-6 py-8", className)}>
        {(icon || title) && (
          <header className="flex flex-col items-center gap-2 text-center">
            {icon && <div className="mb-1 text-primary [&_svg]:size-14 [&_svg]:stroke-[1.5]">{icon}</div>}
            {title && <h1 className="text-[22px] leading-7 font-bold tracking-tight text-balance">{title}</h1>}
            {description && <p className="text-sm text-pretty text-muted-foreground">{description}</p>}
          </header>
        )}
        {children}
      </div>
    </main>
  );
}
