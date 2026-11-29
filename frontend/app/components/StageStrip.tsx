import { Fragment } from "react";
import { ChevronRight } from "lucide-react";
import { cn, formatDuration, formatElapsed } from "~/lib/utils";
import type { RunStatus, StepProgress, StepSummary } from "~/lib/pipelines";
import { ProgressBar } from "./ProgressBar";
import { PipelineStatusIcon, statusDotClass, statusTone } from "./PipelineStatus";

const segmentClass: Record<RunStatus, string> = {
  running: "border-primary-300 bg-primary-50/60 dark:border-primary-700 dark:bg-primary-950/30",
  succeeded: "border-gray-200 bg-white dark:border-gray-800 dark:bg-gray-900",
  failed: "border-red-300 bg-red-50/60 dark:border-red-800 dark:bg-red-950/30",
  canceled: "border-gray-200 bg-gray-50 dark:border-gray-800 dark:bg-gray-900/60",
  queued: "border-dashed border-gray-300 bg-transparent dark:border-gray-700",
  skipped: "border-dashed border-gray-200 bg-transparent opacity-60 dark:border-gray-800",
};

export function stepTimingText(step: StepSummary, progress?: StepProgress) {
  const elapsed = progress?.elapsedMs ?? null;
  const estimate = progress?.estimateMs ?? null;
  if (step.status === "skipped") return "skipped";
  if (step.status === "queued" && !step.started_at) return estimate ? `~${formatDuration(estimate)}` : "waiting";
  if (step.status === "running" || step.status === "queued") {
    const clock = formatElapsed(elapsed ?? 0);
    return estimate ? `${clock} / ~${formatDuration(estimate)}` : clock;
  }
  return elapsed != null ? formatDuration(elapsed) : step.status;
}

function stepBar(step: StepSummary, progress?: StepProgress) {
  if (step.status === "running" || (step.status === "queued" && step.started_at)) {
    if (progress?.overrun) return { value: 100, tone: "warning" as const, pulse: true };
    return { value: progress?.estimateMs ? progress.fill * 100 : null, tone: "primary" as const, live: true };
  }
  if (step.status === "queued" || step.status === "skipped") return { value: 0, tone: "muted" as const };
  return { value: 100, tone: statusTone(step.status) };
}

interface StageStripProps {
  steps: StepSummary[];
  /** Per-step progress from `estimateRun`, same order as `steps`. */
  progress?: StepProgress[];
  /** `md`: labelled segments sized by duration; `xs`: a row of status ticks. */
  size?: "xs" | "md";
  className?: string;
  "data-testid"?: string;
}

/**
 * A sequential pipeline drawn as stages, left to right.
 */
export function StageStrip({ steps, progress, size = "md", className, ...props }: StageStripProps) {
  if (size === "xs") {
    return (
      <div className={cn("flex items-center gap-0.5", className)} {...props}>
        {steps.map((step, i) => (
          <span
            key={i}
            title={`${step.name} · ${step.status}`}
            className={cn(
              "h-1.5 w-4 rounded-(--radius-component)",
              statusDotClass(step.status),
              step.status === "running" && "animate-pulse",
            )}
          />
        ))}
      </div>
    );
  }

  const known = steps.map((_, i) => progress?.[i]?.estimateMs ?? progress?.[i]?.elapsedMs ?? null);
  const values = known.filter((v): v is number => v != null && v > 0);
  const fallback = values.length ? values.reduce((a, b) => a + b, 0) / values.length : 1;

  return (
    <ol className={cn("flex min-w-0 items-stretch gap-1 overflow-x-auto pb-1", className)} {...props}>
      {steps.map((step, i) => {
        const bar = stepBar(step, progress?.[i]);
        return (
          <Fragment key={i}>
            {i > 0 && (
              <li aria-hidden="true" className="flex shrink-0 items-center text-gray-300 dark:text-gray-700">
                <ChevronRight className="size-3.5" />
              </li>
            )}
            <li
              style={{ flexGrow: known[i] && known[i]! > 0 ? known[i]! : fallback, flexBasis: 0 }}
              className={cn(
                "grid min-w-28 gap-1.5 rounded-(--radius-component) border px-2.5 py-2",
                segmentClass[step.status],
              )}
              title={step.error ? `${step.name}: ${step.error}` : step.name}
              data-testid={`stage-${i}`}
              data-status={step.status}
            >
              <div className="flex min-w-0 items-center gap-1.5">
                <PipelineStatusIcon status={step.status} className="size-3.5" />
                <span className="truncate text-xs font-semibold text-gray-900 dark:text-gray-100">{step.name}</span>
              </div>
              <ProgressBar size="xs" value={bar.value} tone={bar.tone} live={bar.live} pulse={bar.pulse} />
              <span
                className={cn(
                  "text-[11px] tabular-nums",
                  progress?.[i]?.overrun ? "text-amber-600 dark:text-amber-400" : "text-gray-500 dark:text-gray-400",
                )}
              >
                {stepTimingText(step, progress?.[i])}
              </span>
            </li>
          </Fragment>
        );
      })}
    </ol>
  );
}
