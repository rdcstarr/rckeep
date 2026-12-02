import type { ReactNode } from "react";
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  icon: ReactNode;
  title: string;
  description: string;
  /** A failure line shown under the description, in red. */
  error?: string | null;
  /** The two push buttons, laid side by side at equal width. */
  children: ReactNode;
}

/** A macOS alert: a neutral rounded icon square, a bold title, informative text and two equal buttons. */
export default function MacAlert({ open, onOpenChange, icon, title, description, error, children }: Props) {
  return (
    <AlertDialog open={open} onOpenChange={onOpenChange}>
      <AlertDialogContent>
        <div className="flex size-16 items-center justify-center rounded-[14px] bg-muted text-muted-foreground [&_svg]:size-8 [&_svg]:stroke-[1.25]">
          {icon}
        </div>
        <div className="flex flex-col gap-1">
          <AlertDialogTitle className="break-words">{title}</AlertDialogTitle>
          <AlertDialogDescription>{description}</AlertDialogDescription>
          {error && (
            <p role="alert" className="text-xs text-destructive">
              {error}
            </p>
          )}
        </div>
        <div className="grid w-full grid-cols-2 gap-2 [&>button]:w-full">{children}</div>
      </AlertDialogContent>
    </AlertDialog>
  );
}
