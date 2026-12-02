import * as React from "react"
import { cn } from "@/lib/utils"

function Textarea({ className, ...props }: React.ComponentProps<"textarea">) {
  return (
    <textarea
      data-slot="textarea"
      className={cn(
        "flex field-sizing-content min-h-16 w-full min-w-0 rounded-[5px] border-[0.5px] border-input bg-white px-2 py-1.5 text-sm shadow-[0_1px_1px_rgb(0_0_0/0.05)] transition-shadow duration-100 outline-none placeholder:text-tertiary focus-visible:ring-[3px] focus-visible:ring-ring disabled:pointer-events-none disabled:cursor-not-allowed disabled:opacity-50 aria-invalid:border-destructive aria-invalid:ring-[3px] aria-invalid:ring-destructive/40 dark:bg-white/5",
        className
      )}
      {...props}
    />
  )
}

export { Textarea }
