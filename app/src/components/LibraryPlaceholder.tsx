import type { ReactNode } from "react";

interface Props {
  icon: ReactNode;
  title: string;
  description: string;
  children?: ReactNode;
}

/** A "content unavailable" view: a 48px line icon, a title, one line of explanation and optionally one button. */
export default function LibraryPlaceholder({ icon, title, description, children }: Props) {
  return (
    <div className="flex flex-1 flex-col items-center justify-center gap-1 px-6 py-8 text-center">
      <div className="text-tertiary [&_svg]:size-12 [&_svg]:stroke-[1.25]">{icon}</div>
      <h2 className="mt-3 text-[17px] leading-6 font-semibold">{title}</h2>
      <p className="max-w-xs text-sm text-pretty text-muted-foreground">{description}</p>
      {children && <div className="mt-3">{children}</div>}
    </div>
  );
}
