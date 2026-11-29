import { useState } from "react";
import { Link } from "react-router";
import { GitBranch, Square } from "lucide-react";
import { cn, formatDuration, formatElapsed, formatRelativeTime } from "~/lib/utils";
import { estimateRun, isActive, spanMs, type PipelineStats, type RunSummary } from "~/lib/pipelines";
import type { PrincipalMap } from "~/lib/principals";
import { Button } from "./Button";
import { Card } from "./Card";
import { EstimatedProgress } from "./EstimatedProgress";
import { PipelineStatus } from "./PipelineStatus";
import { PrincipalChip } from "./PrincipalChip";
import { ProgressBar } from "./ProgressBar";
import { StageStrip } from "./StageStrip";
import { Table } from "./Table";

function runPath(page: string, id: string) {
  return `${page}/runs/${encodeURIComponent(id)}`;
}

/** Short, stable run label: the random tail of the ULID. */
export function shortRunId(id: string) {
  return id.slice(-7);
}

function currentStepLabel(run: RunSummary) {
  if (run.status === "queued") return "Waiting for a free runner slot";
  const index = run.steps.findIndex((step) => isActive(step.status) && step.started_at);
  if (index < 0) return "Starting…";
  return `Step ${index + 1}/${run.steps.length} · ${run.steps[index].name}`;
}

export function BranchTag({ branch }: { branch?: string }) {
  if (!branch) return null;
  return (
    <span className="inline-flex min-w-0 items-center gap-1 font-mono text-xs text-gray-600 dark:text-gray-400">
      <GitBranch aria-hidden="true" className="size-3.5 shrink-0" />
      <span className="truncate">{branch}</span>
    </span>
  );
}

interface ActiveRunCardProps {
  run: RunSummary;
  stats?: PipelineStats;
  page: string;
  now: number;
  principals: PrincipalMap;
  /** Shown when the caller may cancel; resolves once the request is accepted. */
  onCancel?: (run: RunSummary) => Promise<void>;
}

/**
 * A queued or running run: stages, estimated progress and a cancel action.
 */
export function ActiveRunCard({ run, stats, page, now, principals, onCancel }: ActiveRunCardProps) {
  const [cancelState, setCancelState] = useState<"idle" | "busy" | string>("idle");
  const progress = estimateRun(run, stats, now);
  return (
    <Card className="grid min-w-0 gap-3 border-l-4 border-l-primary-500 p-4" data-testid={`active-run-${run.id}`}>
      <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1.5">
        <PipelineStatus status={run.status} variant="badge" />
        <Link
          to={runPath(page, run.id)}
          className="min-w-0 truncate font-semibold text-gray-900 hover:underline dark:text-gray-100"
        >
          {run.pipeline} / {run.entry}
        </Link>
        <span className="font-mono text-xs text-gray-400 dark:text-gray-500">#{shortRunId(run.id)}</span>
        <BranchTag branch={run.branch} />
        <div className="ml-auto flex items-center gap-2">
          {run.triggered_by && <PrincipalChip id={run.triggered_by} info={principals[run.triggered_by]} size="xs" />}
          {onCancel && (
            <Button
              variant="ghost"
              size="icon"
              title="Cancel run"
              data-testid={`cancel-active-run-${run.id}`}
              disabled={cancelState === "busy"}
              onClick={async () => {
                setCancelState("busy");
                try {
                  await onCancel(run);
                  setCancelState("idle");
                } catch (err) {
                  setCancelState((err as Error).message);
                }
              }}
            >
              <Square className="size-4 fill-current text-red-600 dark:text-red-400" />
            </Button>
          )}
        </div>
      </div>
      {cancelState !== "idle" && cancelState !== "busy" && (
        <p role="alert" className="text-xs text-red-600 dark:text-red-400">
          {cancelState}
        </p>
      )}
      {run.steps.length > 0 && <StageStrip steps={run.steps} progress={progress.steps} />}
      <EstimatedProgress
        progress={progress}
        status={run.status}
        label={currentStepLabel(run)}
        data-testid={`active-run-progress-${run.id}`}
      />
    </Card>
  );
}

interface RunsTableProps {
  runs: RunSummary[];
  stats: Record<string, PipelineStats>;
  page: string;
  now: number;
  principals: PrincipalMap;
  /** Hide the pipeline name when every run belongs to the same pipeline. */
  showPipeline?: boolean;
  emptyText?: string;
  "data-testid"?: string;
}

/**
 * Run history table: status, run, stages, trigger, start and duration.
 */
export function RunsTable({
  runs,
  stats,
  page,
  now,
  principals,
  showPipeline = true,
  emptyText = "No runs yet.",
  ...props
}: RunsTableProps) {
  return (
    <Table.Root {...props}>
      <Table.Header>
        <tr>
          <Table.Head className="w-px">Status</Table.Head>
          <Table.Head>Run</Table.Head>
          <Table.Head className="hidden md:table-cell">Stages</Table.Head>
          <Table.Head className="hidden sm:table-cell">Triggered by</Table.Head>
          <Table.Head className="hidden sm:table-cell">Started</Table.Head>
          <Table.Head className="text-right">Duration</Table.Head>
        </tr>
      </Table.Header>
      {runs.length === 0 ? (
        <Table.Empty colSpan={6}>{emptyText}</Table.Empty>
      ) : (
        <Table.Body>
          {runs.map((run) => {
            const active = isActive(run.status);
            const progress = active ? estimateRun(run, stats[run.pipeline], now) : null;
            const duration = spanMs(run.started_at, run.finished_at, now);
            return (
              <Table.Row key={run.id}>
                <Table.Cell className="align-top">
                  <PipelineStatus status={run.status} variant="badge" />
                </Table.Cell>
                <Table.Cell className="min-w-0 align-top">
                  <div className="grid min-w-0 gap-1">
                    <div className="flex min-w-0 flex-wrap items-baseline gap-x-2">
                      <Link
                        to={runPath(page, run.id)}
                        className="font-semibold break-words text-gray-900 hover:underline dark:text-gray-100"
                        data-testid={`run-${run.id}`}
                      >
                        {showPipeline ? `${run.pipeline} / ${run.entry}` : run.entry}
                      </Link>
                      <span className="font-mono text-xs text-gray-400 dark:text-gray-500">#{shortRunId(run.id)}</span>
                    </div>
                    <BranchTag branch={run.branch} />
                    {run.error && !active && (
                      <span className="line-clamp-1 text-xs text-red-600 dark:text-red-400" title={run.error}>
                        {run.error}
                      </span>
                    )}
                    {progress && (
                      <ProgressBar
                        size="xs"
                        className="max-w-48"
                        value={progress.phase === "determinate" ? (progress.overrun ? 100 : progress.pct) : null}
                        tone={progress.overrun ? "warning" : "primary"}
                        live={progress.phase === "determinate"}
                      />
                    )}
                  </div>
                </Table.Cell>
                <Table.Cell className="hidden align-top md:table-cell">
                  <StageStrip steps={run.steps} size="xs" className="pt-1.5" />
                </Table.Cell>
                <Table.Cell className="hidden align-top sm:table-cell">
                  {run.triggered_by && (
                    <PrincipalChip id={run.triggered_by} info={principals[run.triggered_by]} size="xs" />
                  )}
                </Table.Cell>
                <Table.Cell
                  className="hidden whitespace-nowrap align-top text-xs text-gray-500 sm:table-cell dark:text-gray-400"
                  title={new Date(run.started_at ?? run.created_at).toLocaleString()}
                >
                  {formatRelativeTime(run.started_at ?? run.created_at)}
                </Table.Cell>
                <Table.Cell
                  className={cn(
                    "whitespace-nowrap text-right align-top font-mono text-xs tabular-nums",
                    active ? "text-primary-600 dark:text-primary-400" : "text-gray-600 dark:text-gray-400",
                  )}
                >
                  {duration == null ? "—" : active ? formatElapsed(duration) : formatDuration(duration)}
                </Table.Cell>
              </Table.Row>
            );
          })}
        </Table.Body>
      )}
    </Table.Root>
  );
}
