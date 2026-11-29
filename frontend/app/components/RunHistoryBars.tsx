import { Link } from "react-router";
import { cn, formatDuration } from "~/lib/utils";
import { spanMs, type PipelineStats } from "~/lib/pipelines";
import { statusDotClass } from "./PipelineStatus";

interface RunHistoryBarsProps {
  /** Newest first, as returned by `pipeline_activity`. */
  runs: PipelineStats["last"];
  /** Base path of the project's pipeline pages (`pipelinePaths().page`). */
  page: string;
  now: number;
  /** Number of slots; older runs are dropped. */
  slots?: number;
  className?: string;
  "data-testid"?: string;
}

/**
 * Recent runs of one pipeline as bars, oldest on the left. Height follows duration,
 * colour follows status. Each bar links to its run.
 */
export function RunHistoryBars({ runs, page, now, slots = 10, className, ...props }: RunHistoryBarsProps) {
  const shown = runs.slice(0, slots).reverse();
  const durations = shown.map((run) => spanMs(run.started_at, run.finished_at, now) ?? 0);
  const longest = Math.max(1, ...durations);
  return (
    <div className={cn("flex h-7 items-end gap-0.5", className)} {...props}>
      {Array.from({ length: slots - shown.length }, (_, i) => (
        <span key={`empty-${i}`} className="h-1 w-1.5 rounded-(--radius-component) bg-gray-100 dark:bg-gray-800" />
      ))}
      {shown.map((run, i) => (
        <Link
          key={run.id}
          to={`${page}/runs/${encodeURIComponent(run.id)}`}
          title={`${run.entry} · ${run.status} · ${formatDuration(durations[i])}`}
          aria-label={`${run.entry} ${run.status}`}
          style={{ height: `${Math.max(20, (durations[i] / longest) * 100)}%` }}
          className={cn(
            "w-1.5 rounded-(--radius-component) transition-opacity hover:opacity-70",
            statusDotClass(run.status),
            run.status === "running" && "animate-pulse",
          )}
        />
      ))}
    </div>
  );
}
