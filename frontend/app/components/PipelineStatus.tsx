import { Ban, CheckCircle2, CircleX, Clock3, LoaderCircle, SkipForward } from "lucide-react";
import { cn } from "~/lib/utils";
import type { RunStatus } from "~/lib/pipelines";
import { Paragraph } from "./Paragraph";

const statuses = {
  queued: {
    icon: Clock3,
    text: "muted",
    badge: "bg-gray-100 text-gray-700 dark:bg-gray-800 dark:text-gray-300",
    dot: "bg-gray-300 dark:bg-gray-600",
  },
  running: {
    icon: LoaderCircle,
    text: "primary",
    badge: "bg-primary-100 text-primary-700 dark:bg-primary-900/40 dark:text-primary-300",
    dot: "bg-primary-500 dark:bg-primary-400",
  },
  succeeded: {
    icon: CheckCircle2,
    text: "success",
    badge: "bg-green-100 text-green-700 dark:bg-green-900/30 dark:text-green-400",
    dot: "bg-green-500 dark:bg-green-500",
  },
  failed: {
    icon: CircleX,
    text: "danger",
    badge: "bg-red-100 text-red-700 dark:bg-red-900/30 dark:text-red-400",
    dot: "bg-red-500 dark:bg-red-500",
  },
  canceled: {
    icon: Ban,
    text: "muted",
    badge: "bg-gray-100 text-gray-600 dark:bg-gray-800 dark:text-gray-400",
    dot: "bg-gray-400 dark:bg-gray-500",
  },
  skipped: {
    icon: SkipForward,
    text: "muted",
    badge: "bg-gray-50 text-gray-500 dark:bg-gray-900 dark:text-gray-500",
    dot: "bg-gray-200 dark:bg-gray-700",
  },
} as const;

/** Progress-bar tone for a finished status. */
export function statusTone(status: RunStatus) {
  if (status === "succeeded") return "success" as const;
  if (status === "failed") return "danger" as const;
  if (status === "running" || status === "queued") return "primary" as const;
  return "muted" as const;
}

/** Background class of a small status marker (dots, history bars). */
export function statusDotClass(status: RunStatus) {
  return statuses[status].dot;
}

export function PipelineStatusIcon({ status, className }: { status: RunStatus; className?: string }) {
  const { icon: Icon } = statuses[status];
  return (
    <Icon
      aria-hidden="true"
      className={cn(
        "size-4 shrink-0",
        status === "running" && "animate-spin text-primary-600 dark:text-primary-400",
        status === "succeeded" && "text-green-600 dark:text-green-400",
        status === "failed" && "text-red-600 dark:text-red-400",
        (status === "queued" || status === "canceled" || status === "skipped") && "text-gray-400 dark:text-gray-500",
        className,
      )}
    />
  );
}

interface PipelineStatusProps {
  status: RunStatus;
  /** `text`: icon + coloured word; `badge`: tinted pill. */
  variant?: "text" | "badge";
  className?: string;
  "data-testid"?: string;
}

export function PipelineStatus({ status, variant = "text", className, ...props }: PipelineStatusProps) {
  if (variant === "badge") {
    return (
      <span
        className={cn(
          "inline-flex items-center gap-1 whitespace-nowrap rounded-(--radius-component) px-2 py-0.5 text-xs font-semibold",
          statuses[status].badge,
          className,
        )}
        {...props}
      >
        <PipelineStatusIcon status={status} className="size-3.5 text-current dark:text-current" />
        {status}
      </span>
    );
  }
  return (
    <Paragraph as="span" size="sm" variant={statuses[status].text} weight="semibold" className={className} {...props}>
      <PipelineStatusIcon status={status} className="mr-1 inline-block align-text-bottom text-current dark:text-current" />
      {status}
    </Paragraph>
  );
}
