import React from "react";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "~/lib/utils";

const trackVariants = cva(
  "relative w-full overflow-hidden rounded-(--radius-component) bg-gray-200 dark:bg-gray-800",
  {
    variants: {
      size: {
        xs: "h-1",
        sm: "h-1.5",
        md: "h-2.5",
      },
    },
    defaultVariants: { size: "md" },
  },
);

const fillVariants = cva(
  "relative h-full overflow-hidden rounded-(--radius-component) transition-[width] duration-500 ease-linear",
  {
    variants: {
      tone: {
        primary: "bg-linear-to-r from-primary-400 to-primary-600 dark:from-primary-600 dark:to-primary-400",
        success: "bg-green-500 dark:bg-green-500",
        danger: "bg-red-500 dark:bg-red-500",
        warning: "bg-linear-to-r from-amber-400 to-amber-500 dark:from-amber-500 dark:to-amber-400",
        muted: "bg-gray-400 dark:bg-gray-600",
      },
    },
    defaultVariants: { tone: "primary" },
  },
);

export interface ProgressBarProps
  extends Omit<React.HTMLAttributes<HTMLDivElement>, "children">,
    VariantProps<typeof trackVariants>,
    VariantProps<typeof fillVariants> {
  /** 0–100. `null` shows an indeterminate sweep. */
  value: number | null;
  /** Moving shimmer on the fill, for work that is still in progress. */
  live?: boolean;
  /** Pulse the whole track (e.g. running past the estimate). */
  pulse?: boolean;
}

/**
 * Theme-aware progress bar: determinate fill or an indeterminate sweep.
 */
const ProgressBar = React.forwardRef<HTMLDivElement, ProgressBarProps>(
  ({ value, tone, size, live, pulse, className, ...props }, ref) => {
    const pct = value == null ? null : Math.max(0, Math.min(100, value));
    return (
      <div
        ref={ref}
        role="progressbar"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={pct ?? undefined}
        className={cn(trackVariants({ size }), pulse && "progress-overrun", className)}
        {...props}
      >
        {pct == null ? (
          <div
            className={cn(
              "progress-sweep absolute inset-y-0 w-1/3 rounded-(--radius-component) bg-linear-to-r from-transparent to-transparent",
              tone === "warning" ? "via-amber-500" : tone === "muted" ? "via-gray-400" : "via-primary-500",
            )}
          />
        ) : (
          <div className={cn(fillVariants({ tone }), live && "progress-shimmer")} style={{ width: `${pct}%` }} />
        )}
      </div>
    );
  },
);
ProgressBar.displayName = "ProgressBar";

export { ProgressBar };
