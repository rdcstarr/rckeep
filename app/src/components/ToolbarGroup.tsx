import { Children, Fragment, type ReactNode } from "react";

/** A macOS 26 toolbar capsule of Liquid Glass: 36pt round items on one glass fill, with a hairline between neighbours. */
export default function ToolbarGroup({ children }: { children: ReactNode }) {
  const items = Children.toArray(children);

  return (
    <div className="liquid-glass flex h-9 items-center rounded-full">
      {items.map((item, index) => (
        <Fragment key={index}>
          {index > 0 && <span aria-hidden className="h-4 w-px bg-border" />}
          {item}
        </Fragment>
      ))}
    </div>
  );
}
