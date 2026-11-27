import type { SelectHTMLAttributes } from "react";
import { cn } from "~/lib/utils";

export function Select({ className, multiple, ...props }: SelectHTMLAttributes<HTMLSelectElement>) {
  return (
    <select
      multiple={multiple}
      className={cn(
        "w-full rounded-(--radius-component) border border-gray-300 bg-white px-3 py-2 text-sm text-gray-900",
        "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-500 disabled:opacity-60",
        "dark:border-gray-700 dark:bg-gray-900 dark:text-gray-50",
        !multiple && "h-10",
        className,
      )}
      {...props}
    />
  );
}
