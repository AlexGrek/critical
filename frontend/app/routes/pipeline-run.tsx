import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { ArrowLeft, Clock3, GitCommitHorizontal, Square, Terminal, Timer } from "lucide-react";
import {
  Button,
  Card,
  EstimatedProgress,
  H1,
  Paragraph,
  PipelineStatus,
  PipelineStatusIcon,
  PrincipalChip,
  ProgressBar,
  ScrollableLogWindow,
  StageStrip,
} from "~/components";
import { BranchTag, shortRunId } from "~/components/PipelineRuns";
import { stepTimingText } from "~/components/StageStrip";
import {
  estimateRun,
  isActive,
  pipelinePaths,
  pipelinePermissions,
  pipelineRequest,
  spanMs,
  useNow,
  usePipelineActivity,
  type PipelineRun,
  type RunCall,
  type StepProgress,
} from "~/lib/pipelines";
import { usePrincipals } from "~/lib/usePrincipals";
import { cn, formatDuration, formatElapsed, formatRelativeTime } from "~/lib/utils";
import type { Route } from "./+types/pipeline-run";

export { PipelinePageError as ErrorBoundary } from "~/components/PipelinePageError";

export function meta({ data }: Route.MetaArgs) {
  return [{ title: `${data?.run.entry ?? "Run"} - Critical` }];
}

export async function clientLoader({ params, request }: Route.ClientLoaderArgs) {
  const { api, page } = pipelinePaths(params.project_id);
  const url = `${api}/pipeline_runs/${encodeURIComponent(params.run_id)}`;
  const [run, permissions] = await Promise.all([
    pipelineRequest<PipelineRun>(url, { signal: request.signal }),
    pipelinePermissions(params.project_id, request.signal),
  ]);
  return { run, url, page, project: params.project_id, canCancel: permissions.modify };
}

function CallLog({ url, terminal }: { url: string; terminal: boolean }) {
  const [log, setLog] = useState("");
  const [error, setError] = useState("");
  const [retry, setRetry] = useState(0);
  const cursor = useRef({ offset: 0, done: false });
  useEffect(() => {
    if (cursor.current.done) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;

    setError("");
    async function read() {
      try {
        const chunk = await pipelineRequest<{ log: string; next_offset: number; done: boolean }>(
          `${url}?offset=${cursor.current.offset}`,
          { signal: controller.signal },
        );
        if (controller.signal.aborted) return;
        if (chunk.log) setLog((previous) => previous + chunk.log);
        const advanced = chunk.next_offset > cursor.current.offset;
        cursor.current = { offset: chunk.next_offset, done: chunk.done };
        if (!chunk.done && (advanced || !terminal)) timer = setTimeout(read, advanced ? 0 : 1000);
      } catch (err) {
        if (!controller.signal.aborted) setError((err as Error).message);
      }
    }
    void read();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [url, retry, terminal]);
  return (
    <div className="grid min-w-0 gap-2">
      {error && (
        <div role="alert" className="flex flex-wrap items-center gap-2">
          <Paragraph size="sm" variant="danger" as="span">
            {error}
          </Paragraph>
          <Button size="sm" variant="secondary" data-testid="retry-call-log" onClick={() => setRetry(retry + 1)}>
            Retry log
          </Button>
        </div>
      )}
      <ScrollableLogWindow logs={log || "No output yet."} />
    </div>
  );
}

/** The step to show first: the running one, else the first failure, else the last that ran. */
function defaultStep(run: PipelineRun) {
  const running = run.steps.findIndex((step) => isActive(step.status) && step.started_at);
  if (running >= 0) return running;
  const failed = run.steps.findIndex((step) => step.status === "failed");
  if (failed >= 0) return failed;
  for (let i = run.steps.length - 1; i >= 0; i--) if (run.steps[i].calls.length) return i;
  return 0;
}

function callDuration(call: RunCall, now: number) {
  if (call.duration_ms != null) return formatDuration(call.duration_ms);
  const ms = spanMs(call.started_at, call.finished_at, now);
  if (ms == null) return null;
  return isActive(call.status) ? formatElapsed(ms) : formatDuration(ms);
}

export default function RunPage({ loaderData }: Route.ComponentProps) {
  return <RunDetail key={loaderData.url} {...loaderData} />;
}

function RunDetail({ run: initial, url, page, project, canCancel }: Route.ComponentProps["loaderData"]) {
  const [run, setRun] = useState(initial);
  const [pollError, setPollError] = useState("");
  const [cancelError, setCancelError] = useState("");
  const [cancelRequested, setCancelRequested] = useState(false);
  const [picked, setPicked] = useState<number | null>(null);
  const active = isActive(run.status);
  const now = useNow(active);
  const activity = usePipelineActivity(project, { pipeline: run.pipeline, limit: 1, poll: active });
  const principals = usePrincipals(run.triggered_by ? [run.triggered_by] : []);

  useEffect(() => {
    if (!active) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function read() {
      try {
        const next = await pipelineRequest<PipelineRun>(url, { signal: controller.signal });
        if (controller.signal.aborted) return;
        setPollError("");
        setRun(next);
        if (isActive(next.status)) timer = setTimeout(read, 1000);
      } catch (err) {
        if (controller.signal.aborted) return;
        setPollError((err as Error).message);
        timer = setTimeout(read, 3000);
      }
    }
    timer = setTimeout(read, 1000);
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [active, url]);

  async function cancel() {
    setCancelRequested(true);
    setCancelError("");
    try {
      await pipelineRequest(`${url}/cancel`, { method: "POST" });
    } catch (err) {
      setCancelRequested(false);
      setCancelError((err as Error).message);
    }
  }

  const progress = estimateRun(run, activity.data?.pipelines[run.pipeline], now);
  const selected = Math.min(picked ?? defaultStep(run), Math.max(0, run.steps.length - 1));
  const step = run.steps[selected];
  const commit = run.source?.commit ?? Object.values(run.commits ?? {})[0]?.sha;
  const commitMessage = Object.values(run.commits ?? {}).find((c) => c.sha === commit)?.message;
  const branch = run.source?.branch || run.branch;
  const duration = spanMs(run.started_at, run.finished_at, now);
  const runningIndex = run.steps.findIndex((s) => isActive(s.status) && s.started_at);

  return (
    <div className="mx-auto grid w-full min-w-0 max-w-6xl grid-cols-1 gap-6 px-3 py-6 sm:px-6">
      <Link
        to={page}
        data-testid="run-history"
        className="inline-flex w-fit items-center gap-1 text-sm text-gray-500 hover:text-gray-900 dark:text-gray-400 dark:hover:text-gray-100"
      >
        <ArrowLeft className="size-4" />
        Pipelines
      </Link>

      <Card className="grid min-w-0 gap-5 p-4 sm:p-6">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="grid min-w-0 gap-2">
            <div role="status" data-testid="run-status" className="w-fit">
              <PipelineStatus status={run.status} variant="badge" />
            </div>
            <H1 className="break-words">
              {run.pipeline} / {run.entry}
            </H1>
          </div>
          {active && canCancel && (
            <Button
              variant="destructive"
              size="sm"
              data-testid="cancel-run"
              onClick={cancel}
              disabled={cancelRequested}
            >
              <Square className="size-3.5 fill-current" />
              {cancelRequested ? "Cancel requested" : "Cancel run"}
            </Button>
          )}
        </div>

        <dl className="flex flex-wrap items-center gap-x-6 gap-y-2 text-sm text-gray-600 dark:text-gray-400">
          <div className="flex items-center gap-1.5" title={run.id}>
            <dt className="sr-only">Run</dt>
            <dd className="font-mono text-xs">#{shortRunId(run.id)}</dd>
          </div>
          {run.triggered_by && (
            <div className="flex items-center gap-1.5">
              <dt className="text-xs">Triggered by</dt>
              <dd>
                <PrincipalChip id={run.triggered_by} info={principals[run.triggered_by]} size="xs" />
              </dd>
            </div>
          )}
          {branch && (
            <div>
              <dt className="sr-only">Branch</dt>
              <dd>
                <BranchTag branch={branch} />
              </dd>
            </div>
          )}
          {commit && (
            <div className="flex min-w-0 items-center gap-1" title={commitMessage || commit}>
              <dt className="sr-only">Commit</dt>
              <GitCommitHorizontal aria-hidden="true" className="size-3.5 shrink-0" />
              <dd className="font-mono text-xs">{commit.slice(0, 10)}</dd>
              {commitMessage && <dd className="max-w-64 truncate text-xs">{commitMessage.split("\n")[0]}</dd>}
            </div>
          )}
          <div className="flex items-center gap-1" title={new Date(run.created_at).toLocaleString()}>
            <dt className="sr-only">Created</dt>
            <Clock3 aria-hidden="true" className="size-3.5" />
            <dd className="text-xs">{formatRelativeTime(run.created_at)}</dd>
          </div>
          <div className="flex items-center gap-1">
            <dt className="sr-only">Duration</dt>
            <Timer aria-hidden="true" className="size-3.5" />
            <dd className="font-mono text-xs tabular-nums" data-testid="run-duration">
              {duration == null ? "not started" : active ? formatElapsed(duration) : formatDuration(duration)}
            </dd>
          </div>
        </dl>

        {run.steps.length > 0 && <StageStrip steps={run.steps} progress={progress.steps} data-testid="run-stages" />}
        {active && (
          <EstimatedProgress
            progress={progress}
            status={run.status}
            label={
              run.status === "queued"
                ? "Waiting for a free runner slot"
                : runningIndex >= 0
                  ? `Step ${runningIndex + 1}/${run.steps.length} · ${run.steps[runningIndex].name}`
                  : "Starting…"
            }
            data-testid="run-progress"
          />
        )}
      </Card>

      {(pollError || cancelError || run.error) && (
        <div role="alert">
          <Paragraph variant="danger">{[pollError, cancelError, run.error].filter(Boolean).join(" · ")}</Paragraph>
        </div>
      )}

      {run.steps.length > 0 && (
        <div className="grid min-w-0 grid-cols-1 gap-6 lg:grid-cols-[17rem_minmax(0,1fr)]">
          <nav aria-label="Steps">
            <ol className="relative grid gap-1">
              {run.steps.map((s, i) => (
                <li key={i} className="relative">
                  {i < run.steps.length - 1 && (
                    <span
                      aria-hidden="true"
                      className="absolute top-8 bottom-[-0.25rem] left-[1.4rem] w-px bg-gray-300 dark:bg-gray-700"
                    />
                  )}
                  <StepButton
                    index={i}
                    name={s.name}
                    status={s.status}
                    timing={stepTimingText(s, progress.steps[i])}
                    progress={progress.steps[i]}
                    running={i === runningIndex}
                    selected={i === selected}
                    onSelect={() => setPicked(i)}
                  />
                </li>
              ))}
            </ol>
          </nav>

          {step && (
            <Card className="grid min-w-0 content-start gap-4 p-4 sm:p-5" data-testid="run-step-detail">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex min-w-0 items-center gap-2">
                  <PipelineStatusIcon status={step.status} />
                  <h2 className="truncate font-semibold text-gray-900 dark:text-gray-100">{step.name}</h2>
                </div>
                <span className="font-mono text-xs tabular-nums text-gray-500 dark:text-gray-400">
                  {stepTimingText(step, progress.steps[selected])}
                </span>
              </div>
              {step.error && <Paragraph variant="danger">{step.error}</Paragraph>}
              {!step.calls.length && (
                <Paragraph size="sm" variant="muted">
                  {step.status === "skipped" ? "Skipped: an earlier step did not succeed." : "No shell calls recorded."}
                </Paragraph>
              )}
              {step.calls.map((call, ci) => (
                <details
                  key={`${selected}-${ci}`}
                  open
                  className="group grid min-w-0 gap-2 rounded-(--radius-component) border border-gray-200 dark:border-gray-800"
                >
                  <summary className="flex cursor-pointer list-none flex-wrap items-center gap-x-3 gap-y-1 px-3 py-2 text-sm">
                    <PipelineStatusIcon status={call.status} />
                    <Terminal aria-hidden="true" className="size-3.5 text-gray-400" />
                    <span className="font-mono text-xs text-gray-600 dark:text-gray-400">{call.capability}</span>
                    {call.exit_code != null && (
                      <span
                        className={cn(
                          "font-mono text-xs",
                          call.exit_code === 0 ? "text-gray-500 dark:text-gray-400" : "text-red-600 dark:text-red-400",
                        )}
                      >
                        exit {call.exit_code}
                      </span>
                    )}
                    {call.timed_out && <span className="text-xs text-amber-600 dark:text-amber-400">timed out</span>}
                    <span className="ml-auto font-mono text-xs tabular-nums text-gray-500 dark:text-gray-400">
                      {callDuration(call, now) ?? call.status}
                    </span>
                  </summary>
                  <div className="grid min-w-0 gap-2 px-3 pb-3">
                    <code className="block rounded-(--radius-component) bg-gray-50 px-2 py-1.5 font-mono text-xs whitespace-pre-wrap break-all text-gray-800 dark:bg-gray-950 dark:text-gray-200">
                      {call.command}
                    </code>
                    {call.error && <Paragraph size="sm" variant="danger">{call.error}</Paragraph>}
                    <CallLog url={`${url}/logs/${selected}/${ci}`} terminal={!active} />
                  </div>
                </details>
              ))}
            </Card>
          )}
        </div>
      )}
    </div>
  );
}

function StepButton({
  index,
  name,
  status,
  timing,
  progress,
  running,
  selected,
  onSelect,
}: {
  index: number;
  name: string;
  status: PipelineRun["status"];
  timing: string;
  progress?: StepProgress;
  running: boolean;
  selected: boolean;
  onSelect: () => void;
}) {
  return (
    <Button
      variant="ghost"
      onClick={onSelect}
      aria-current={selected ? "step" : undefined}
      data-testid={`run-step-${index}`}
      className={cn(
        "relative h-auto w-full justify-start gap-3 px-3 py-2 text-left font-normal",
        selected && "bg-gray-100 dark:bg-gray-800",
      )}
    >
      <span className="relative z-10 flex size-5 shrink-0 items-center justify-center rounded-(--radius-component) bg-white dark:bg-gray-950">
        <PipelineStatusIcon status={status} />
      </span>
      <span className="grid min-w-0 flex-1 gap-1">
        <span className="flex min-w-0 items-baseline justify-between gap-2">
          <span className="truncate font-medium text-gray-900 dark:text-gray-100">{name}</span>
          <span
            className={cn(
              "shrink-0 font-mono text-[11px] tabular-nums",
              progress?.overrun ? "text-amber-600 dark:text-amber-400" : "text-gray-500 dark:text-gray-400",
            )}
          >
            {timing}
          </span>
        </span>
        {running && (
          <ProgressBar
            size="xs"
            value={progress?.overrun ? 100 : progress?.estimateMs ? progress.fill * 100 : null}
            tone={progress?.overrun ? "warning" : "primary"}
            live={!progress?.overrun}
            pulse={progress?.overrun}
          />
        )}
      </span>
    </Button>
  );
}
