import { useCallback, useEffect, useState } from "react";

export type Source =
  | { type: "inline"; script: string }
  | { type: "repo"; repository?: string; path: string; branch?: string };

export interface PipelineBrief {
  id: string;
  name: string;
  description?: string;
  source: { type: "inline" } | Extract<Source, { type: "repo" }>;
}

export interface Pipeline extends PipelineBrief {
  source: Source;
  hash_code: string;
  labels: Record<string, string>;
  annotations: Record<string, string>;
}

export interface Entries {
  steps: string[];
  pipelines: Record<string, string[]>;
  commit?: { repository: string; branch: string; sha: string; message: string };
}

export type RunStatus = "queued" | "running" | "succeeded" | "failed" | "canceled" | "skipped";

export interface RunBrief {
  id: string;
  pipeline: string;
  entry: string;
  branch?: string;
  triggered_by?: string;
  created_at: string;
  started_at?: string;
  finished_at?: string;
  status: RunStatus;
  error?: string;
}

export interface StepSummary {
  name: string;
  status: RunStatus;
  started_at?: string;
  finished_at?: string;
  error?: string;
}

export interface RunCall {
  index?: number;
  function?: string;
  command: string;
  capability: string;
  status: RunStatus;
  error?: string;
  exit_code?: number;
  timed_out?: boolean;
  duration_ms?: number;
  started_at?: string;
  finished_at?: string;
}

/** A run with step timings but without shell calls (`pipeline_activity`). */
export interface RunSummary extends RunBrief {
  steps: StepSummary[];
}

export interface PipelineRun extends RunBrief {
  source?: { kind?: string; repository?: string; path?: string; commit?: string; branch?: string };
  commits?: Record<string, { repository: string; branch: string; sha: string; message?: string }>;
  steps: (StepSummary & { calls: RunCall[] })[];
}

export interface DurationEstimate {
  ms: number;
  samples: number;
}

export interface PipelineStats {
  /** Newest first. */
  last: Pick<RunBrief, "id" | "entry" | "status" | "created_at" | "started_at" | "finished_at">[];
  entries: Record<string, DurationEstimate>;
  steps: Record<string, DurationEstimate>;
  success_rate?: number;
}

export interface PipelineActivity {
  /** Oldest first. */
  active: RunSummary[];
  /** Newest first. */
  recent: RunSummary[];
  pipelines: Record<string, PipelineStats>;
}

export function isActive(status: RunStatus) {
  return status === "queued" || status === "running";
}

/** Milliseconds from `start` to `end`, or to `now` while unfinished; null before it starts. */
export function spanMs(start: string | undefined, end: string | undefined, now: number): number | null {
  if (!start) return null;
  return Math.max(0, (end ? Date.parse(end) : now) - Date.parse(start));
}

export interface StepProgress {
  elapsedMs: number | null;
  estimateMs: number | null;
  /** 0–1 fill of the step's own bar. */
  fill: number;
  overrun: boolean;
}

export interface RunProgress {
  phase: "queued" | "determinate" | "indeterminate" | "done";
  /** 0–99 while running (never 100 until it ends), 100 when done. */
  pct: number;
  remainingMs: number | null;
  /** Run time; queue time while queued. */
  elapsedMs: number;
  overrun: boolean;
  steps: StepProgress[];
}

type ProgressInput = Pick<RunBrief, "status" | "entry" | "created_at" | "started_at" | "finished_at"> & {
  steps: StepSummary[];
};

/**
 * Estimate how far a sequential run has got. Finished steps count with their real
 * duration, the running step with `max(elapsed, estimate)`, queued steps with their
 * estimate. Without an estimate for every step, the run-level estimate for the entry is
 * used; without that, the bar is indeterminate.
 */
export function estimateRun(run: ProgressInput, stats: PipelineStats | undefined, now: number): RunProgress {
  const steps: StepProgress[] = run.steps.map((step) => {
    const estimateMs = stats?.steps[step.name]?.ms ?? null;
    const elapsedMs = spanMs(step.started_at, step.finished_at, now);
    const running = isActive(step.status) && !!step.started_at;
    let fill = 0;
    if (!isActive(step.status) && step.status !== "skipped") fill = 1;
    else if (running && estimateMs) fill = Math.min((elapsedMs ?? 0) / estimateMs, 0.99);
    return {
      elapsedMs,
      estimateMs,
      fill,
      overrun: running && estimateMs != null && (elapsedMs ?? 0) > estimateMs,
    };
  });

  if (!isActive(run.status)) {
    const elapsedMs = spanMs(run.started_at ?? run.created_at, run.finished_at, now) ?? 0;
    return { phase: "done", pct: 100, remainingMs: 0, elapsedMs, overrun: false, steps };
  }
  if (run.status === "queued" || !run.started_at) {
    const elapsedMs = spanMs(run.created_at, undefined, now) ?? 0;
    return { phase: "queued", pct: 0, remainingMs: null, elapsedMs, overrun: false, steps };
  }

  const elapsedMs = spanMs(run.started_at, undefined, now) ?? 0;
  let spent = 0;
  let remaining = 0;
  let known = run.steps.length > 0;
  let lateCurrent = false;
  run.steps.forEach((step, i) => {
    const { elapsedMs: stepMs, estimateMs } = steps[i];
    if (!isActive(step.status)) {
      spent += stepMs ?? 0;
    } else if (step.started_at) {
      spent += stepMs ?? 0;
      if (estimateMs == null) known = false;
      else {
        remaining += Math.max(0, estimateMs - (stepMs ?? 0));
        lateCurrent = steps[i].overrun;
      }
    } else if (estimateMs == null) known = false;
    else remaining += estimateMs;
  });

  let ratio: number | null = null;
  let remainingMs: number | null = null;
  let overrun = false;
  if (known && spent + remaining > 0) {
    ratio = spent / (spent + remaining);
    remainingMs = remaining;
    overrun = remaining === 0 && lateCurrent;
  } else {
    const entryMs = stats?.entries[run.entry]?.ms;
    if (entryMs) {
      ratio = elapsedMs / entryMs;
      remainingMs = Math.max(0, entryMs - elapsedMs);
      overrun = elapsedMs > entryMs;
    }
  }
  if (ratio == null) {
    return { phase: "indeterminate", pct: 0, remainingMs: null, elapsedMs, overrun: false, steps };
  }
  return {
    phase: "determinate",
    pct: Math.min(Math.round(ratio * 100), 99),
    remainingMs,
    elapsedMs,
    overrun,
    steps,
  };
}

export function pipelinePaths(projectId: string) {
  const project = encodeURIComponent(projectId);
  return { api: `/api/v1/projects/${project}`, page: `/p/${project}/pipelines` };
}

export async function pipelineRequest<T>(url: string, init?: RequestInit): Promise<T> {
  const response = await fetch(url, { credentials: "include", ...init });
  if (!response.ok) {
    const body = await response.json().catch(() => null);
    throw new Error(body?.error?.message || `Request failed (HTTP ${response.status})`);
  }
  return response.status === 204 ? (undefined as T) : response.json();
}

type Grant = { can_create: boolean; can_modify: boolean };
type ProjectGrant = { id: string; permission: Grant; scoped_grants: { scope: string; permission: Grant }[] };

export async function pipelinePermissions(projectId: string, signal: AbortSignal) {
  const acl = await pipelineRequest<{ is_godmode: boolean; projects: ProjectGrant[] }>(
    "/api/v1/accesscheck/me/acls",
    { signal },
  );
  const project = acl.projects.find(({ id }) => id === projectId);
  const grants = project
    ? [
        project.permission,
        ...project.scoped_grants
          .filter(({ scope }) => scope === "pipelines")
          .map(({ permission }) => permission),
      ]
    : [];
  return {
    create: acl.is_godmode || grants.some((grant) => grant.can_create),
    modify: acl.is_godmode || grants.some((grant) => grant.can_modify),
  };
}

/**
 * Poll `pipeline_activity`: every 2 s while runs are active, every 10 s otherwise, and
 * not at all while the tab is hidden. With `poll: false` it is read once.
 */
export function usePipelineActivity(
  project: string,
  options: { pipeline?: string; limit?: number; poll?: boolean } = {},
) {
  const poll = options.poll ?? true;
  const [state, setState] = useState<{ data: PipelineActivity | null; error: string }>({ data: null, error: "" });
  const [generation, setGeneration] = useState(0);
  const query = new URLSearchParams();
  if (options.pipeline) query.set("pipeline", options.pipeline);
  if (options.limit) query.set("limit", String(options.limit));
  const url = `${pipelinePaths(project).api}/pipeline_activity?${query}`;

  useEffect(() => {
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function read() {
      if (document.hidden) {
        timer = setTimeout(read, 1000);
        return;
      }
      try {
        const data = await pipelineRequest<PipelineActivity>(url, { signal: controller.signal });
        if (controller.signal.aborted) return;
        setState({ data, error: "" });
        if (poll) timer = setTimeout(read, data.active.length ? 2000 : 10000);
      } catch (err) {
        if (controller.signal.aborted) return;
        setState((previous) => ({ ...previous, error: (err as Error).message }));
        if (poll) timer = setTimeout(read, 5000);
      }
    }
    void read();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [url, generation, poll]);

  const refresh = useCallback(() => setGeneration((g) => g + 1), []);
  return { ...state, refresh };
}

/** Current time, re-read every `intervalMs` while `enabled`. */
export function useNow(enabled = true, intervalMs = 500) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!enabled) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), intervalMs);
    return () => clearInterval(timer);
  }, [enabled, intervalMs]);
  return now;
}
