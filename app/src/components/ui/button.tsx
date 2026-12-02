import * as React from "react"
import { cva, type VariantProps } from "class-variance-authority"
import { cn } from "@/lib/utils"
import { Slot } from "radix-ui"
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/components/ui/tooltip"

const buttonVariants = cva(
  "group/button inline-flex shrink-0 items-center justify-center rounded-full text-sm font-medium whitespace-nowrap transition-colors duration-100 outline-none select-none focus-visible:ring-[3px] focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-40 aria-invalid:ring-[3px] aria-invalid:ring-destructive/40 [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4",
  {
    variants: {
      variant: {
        // Measured on macOS 26: a push button is a flat capsule, the default one accent-filled, with no edge and no shadow. Glass is for what floats.
        default: "bg-primary text-primary-foreground hover:brightness-95 active:brightness-90 dark:hover:brightness-110",
        outline: "push-button text-foreground",
        secondary: "push-button text-secondary-foreground",
        ghost: "hover:bg-accent aria-expanded:bg-accent",
        // Round toolbar items; the glass capsule behind them comes from `ToolbarGroup`.
        toolbar:
          "text-foreground hover:bg-accent aria-expanded:bg-accent disabled:text-foreground/35 disabled:opacity-100 [&_svg]:stroke-[1.75] [&_svg:not([class*='size-'])]:size-4",
        // A normal push button whose text is red.
        destructive: "push-button text-destructive-text",
        link: "font-normal text-primary underline-offset-4 hover:underline",
      },
      size: {
        default: "h-7 gap-1.5 px-3.5",
        xs: "h-5 gap-1 px-2 text-xs",
        sm: "h-6 gap-1.5 px-3 text-xs",
        lg: "h-8 gap-1.5 px-4",
        icon: "size-9",
        "icon-xs": "size-5 [&_svg:not([class*='size-'])]:size-3.5",
        "icon-sm": "size-6",
        "icon-lg": "size-9",
      },
    },
    defaultVariants: {
      variant: "default",
      size: "default",
    },
  }
)

/**
 * A shadcn button that names itself on hover: with `caption`, else its aria-label, else its text.
 * The caption opens on hover only and closes on press; a focused button does not open it.
 */
function Button({
  className,
  variant = "default",
  size = "default",
  asChild = false,
  caption,
  children,
  ...props
}: React.ComponentProps<"button"> &
  VariantProps<typeof buttonVariants> & {
    asChild?: boolean
    caption?: string
  }) {
  const Comp = asChild ? Slot.Root : "button"
  // Its own words, without the icon beside them.
  const words = React.Children.toArray(children).filter((child) => typeof child === "string").join("")
  const label = caption ?? props["aria-label"] ?? words

  const button = (
    <Comp
      data-slot="button"
      data-variant={variant}
      data-size={size}
      className={cn(buttonVariants({ variant, size, className }))}
      {...props}
    >
      {children}
    </Comp>
  )

  if (!label) return button

  return (
    <TooltipProvider delayDuration={600}>
      <Tooltip>
        <TooltipTrigger asChild onFocus={(event) => event.preventDefault()}>
          {button}
        </TooltipTrigger>
        <TooltipContent side="bottom" sideOffset={6}>
          {label}
        </TooltipContent>
      </Tooltip>
    </TooltipProvider>
  )
}

export { Button }
