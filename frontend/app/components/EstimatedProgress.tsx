import type { ReactNode } from "react";
import { cn, formatDuration, formatElapsed } from "~/lib/utils";
import type { RunProgress, RunStatus } from "~/lib/pipelines";
import { ProgressBar } from "./ProgressBar";
import { statusTone } from "./PipelineStatus";

interface EstimatedProgressProps {
  progress: RunProgress;
  status: RunStatus;
  /** Left-hand caption (e.g. the current step). */
  label?: ReactNode;
  size?: "sm" | "md";
  className?: string;
  "data-testid"?: string;
}

/**
 * Progress against a duration estimate drawn from earlier runs. The fill stops at 99%
 * until the run ends and turns amber once the run is past its estimate. Without an
 * estimate it shows a sweep and the elapsed time.
 */
export function EstimatedProgress({ progress, status, label, size = "md", className, ...props }: EstimatedProgressProps) {
  const { phase, pct, remainingMs, elapsedMs, overrun } = progress;

  let readout: string;
  if (phase === "queued") readout = `queued ${formatElapsed(elapsedMs)}`;
  else if (phase === "done") readout = formatDuration(elapsedMs);
  else if (phase === "indeterminate") readout = `${formatElapsed(elapsedMs)} · no estimate yet`;
  else if (overrun) readout = `${formatElapsed(elapsedMs)} · finishing…`;
  else readout = `${formatElapsed(remainingMs ?? 0)} left · ${pct}%`;

  const tone = phase === "done" ? statusTone(status) : overrun ? "warning" : "primary";
  const value = phase === "queued" || phase === "indeterminate" ? null : overrun ? 100 : pct;

  return (
    <div
      className={cn("grid w-full min-w-0 gap-1.5", className)}
      data-progress-phase={phase}
      data-overrun={overrun || undefined}
      {...props}
    >
      <div className="flex items-baseline justify-between gap-3 text-xs">
        <span className="min-w-0 truncate font-medium text-gray-700 dark:text-gray-300">{label}</span>
        <span
          className={cn(
            "shrink-0 font-medium tabular-nums",
            overrun ? "text-amber-600 dark:text-amber-400" : "text-gray-500 dark:text-gray-400",
          )}
          data-testid="progress-readout"
        >
          {readout}
        </span>
      </div>
      <ProgressBar
        value={value}
        tone={tone}
        size={size}
        live={phase === "determinate" && !overrun}
        pulse={overrun}
      />
    </div>
  );
}
