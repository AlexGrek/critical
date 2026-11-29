import { useEffect, useMemo, useState, type ReactNode } from "react";
import { Link } from "react-router";
import { Activity, ExternalLink, History, Plus, RefreshCw, Workflow } from "lucide-react";
import { formatDuration, formatRelativeTime } from "~/lib/utils";
import {
  pipelinePaths,
  pipelinePermissions,
  pipelineRequest,
  useNow,
  usePipelineActivity,
  type PipelineBrief,
  type PipelineStats,
  type RunSummary,
} from "~/lib/pipelines";
import { usePrincipals } from "~/lib/usePrincipals";
import { Button, buttonVariants } from "./Button";
import { Card } from "./Card";
import { H1, H3 } from "./Header";
import { Paragraph } from "./Paragraph";
import { PipelineEditor } from "./PipelineEditor";
import { ActiveRunCard, RunsTable } from "./PipelineRuns";
import { PipelineStatus } from "./PipelineStatus";
import { RunHistoryBars } from "./RunHistoryBars";
import { Table } from "./Table";

function Section({ icon, title, count, children, ...props }: {
  icon: ReactNode;
  title: string;
  count?: number;
  children: ReactNode;
  "data-testid"?: string;
}) {
  return (
    <section className="grid min-w-0 gap-3" {...props}>
      <div className="flex items-center gap-2 text-gray-500 dark:text-gray-400">
        {icon}
        <H3 className="text-gray-900 dark:text-gray-100">{title}</H3>
        {count != null && (
          <span className="rounded-(--radius-component) bg-gray-100 px-1.5 py-0.5 text-xs font-semibold tabular-nums text-gray-600 dark:bg-gray-800 dark:text-gray-300">
            {count}
          </span>
        )}
      </div>
      {children}
    </section>
  );
}

/** Typical duration of a pipeline: the estimate for its most recently run entry. */
function typicalMs(stats?: PipelineStats) {
  const entry = stats?.last[0]?.entry;
  return entry ? stats?.entries[entry]?.ms : undefined;
}

export function principalIdsOf(runs: RunSummary[]) {
  return [...new Set(runs.map((run) => run.triggered_by).filter((id): id is string => !!id))];
}

interface PipelinesDashboardProps {
  projectId: string;
  /** Inside the project page tabs: no page title, plus a link to the full page. */
  embedded?: boolean;
}

/**
 * Pipelines overview: running runs with estimated progress, pipeline definitions with
 * their recent history, and the project's latest runs. Polls while anything runs.
 */
export function PipelinesDashboard({ projectId, embedded = false }: PipelinesDashboardProps) {
  const { api, page } = pipelinePaths(projectId);
  const [meta, setMeta] = useState<{
    definitions: PipelineBrief[];
    permissions: { create: boolean; modify: boolean };
  } | null>(null);
  const [metaError, setMetaError] = useState("");
  const [metaGeneration, setMetaGeneration] = useState(0);
  const [editing, setEditing] = useState(false);

  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    setMetaError("");
    Promise.all([
      pipelineRequest<{ items: PipelineBrief[] }>(`${api}/pipelines`, { signal }),
      pipelinePermissions(projectId, signal),
    ])
      .then(([definitions, permissions]) => {
        if (!signal.aborted) setMeta({ definitions: definitions.items, permissions });
      })
      .catch((err: Error) => {
        if (!signal.aborted) setMetaError(err.message);
      });
    return () => controller.abort();
  }, [api, projectId, metaGeneration]);

  const activity = usePipelineActivity(projectId, { limit: 25 });
  const active = activity.data?.active ?? [];
  const recent = activity.data?.recent ?? [];
  const stats = activity.data?.pipelines ?? {};
  const now = useNow(active.length > 0);
  const principalIds = useMemo(() => principalIdsOf([...active, ...recent]), [activity.data]);
  const principals = usePrincipals(principalIds);

  const refresh = () => {
    setMetaGeneration((g) => g + 1);
    activity.refresh();
  };
  const cancel = async (run: RunSummary) => {
    await pipelineRequest(`${api}/pipeline_runs/${encodeURIComponent(run.id)}/cancel`, { method: "POST" });
    activity.refresh();
  };

  const definitions = meta?.definitions ?? [];
  const errors = [metaError, activity.error].filter(Boolean);
  const loading = !meta && !metaError;

  return (
    <div className="grid min-w-0 gap-8" data-testid="pipelines-dashboard">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="grid gap-1">
          {!embedded && <H1>Pipelines</H1>}
          <Paragraph size="sm" variant="muted">
            {loading
              ? "Loading pipelines…"
              : `${definitions.length} ${definitions.length === 1 ? "pipeline" : "pipelines"} · ${
                  active.length ? `${active.length} running` : "nothing running"
                }`}
          </Paragraph>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button
            variant="ghost"
            size="icon"
            title="Refresh"
            data-testid="refresh-runs"
            onClick={refresh}
          >
            <RefreshCw className="size-4" />
          </Button>
          {embedded && (
            <Link
              to={page}
              className={buttonVariants({ variant: "outline", size: "sm" })}
              data-testid="open-project-pipelines"
            >
              <ExternalLink className="size-3.5" />
              Full page
            </Link>
          )}
          {meta?.permissions.create && (
            <Button size="sm" onClick={() => setEditing(true)} data-testid="pipeline-create">
              <Plus className="size-4" />
              New pipeline
            </Button>
          )}
        </div>
      </div>

      {errors.length > 0 && (
        <div role="alert">
          <Paragraph variant="danger" size="sm">
            {errors.join(" · ")}
          </Paragraph>
        </div>
      )}

      {active.length > 0 && (
        <Section
          icon={<Activity className="size-4 text-primary-500" />}
          title="Running now"
          count={active.length}
          data-testid="running-now"
        >
          <div className="grid gap-3">
            {active.map((run) => (
              <ActiveRunCard
                key={run.id}
                run={run}
                stats={stats[run.pipeline]}
                page={page}
                now={now}
                principals={principals}
                onCancel={meta?.permissions.modify ? cancel : undefined}
              />
            ))}
          </div>
        </Section>
      )}

      <Section icon={<Workflow className="size-4" />} title="Pipelines" count={meta ? definitions.length : undefined}>
        <Card className="overflow-hidden">
          <Table.Root>
            <Table.Header>
              <tr>
                <Table.Head>Pipeline</Table.Head>
                <Table.Head className="hidden sm:table-cell">History</Table.Head>
                <Table.Head>Last run</Table.Head>
                <Table.Head className="hidden md:table-cell text-right">Typical</Table.Head>
                <Table.Head className="hidden md:table-cell text-right">Success</Table.Head>
              </tr>
            </Table.Header>
            {meta && definitions.length === 0 ? (
              <Table.Empty colSpan={5}>No pipelines defined for this project.</Table.Empty>
            ) : (
              <Table.Body>
                {definitions.map((pipeline) => {
                  const pipelineStats = stats[pipeline.id];
                  const last = pipelineStats?.last[0];
                  const typical = typicalMs(pipelineStats);
                  return (
                    <Table.Row key={pipeline.id}>
                      <Table.Cell className="min-w-0">
                        <Link
                          to={`${page}/${encodeURIComponent(pipeline.id)}`}
                          className="font-semibold break-words text-gray-900 hover:underline dark:text-gray-100"
                          data-testid={`pipeline-${pipeline.id}`}
                        >
                          {pipeline.name || pipeline.id}
                        </Link>
                        <div className="font-mono text-xs break-all text-gray-400 dark:text-gray-500">
                          {pipeline.id} · {pipeline.source.type === "inline" ? "inline" : pipeline.source.path}
                        </div>
                        {pipeline.description && (
                          <div className="line-clamp-1 text-xs text-gray-500 dark:text-gray-400">
                            {pipeline.description}
                          </div>
                        )}
                      </Table.Cell>
                      <Table.Cell className="hidden sm:table-cell">
                        <RunHistoryBars runs={pipelineStats?.last ?? []} page={page} now={now} />
                      </Table.Cell>
                      <Table.Cell>
                        {last ? (
                          <div className="grid justify-items-start gap-1">
                            <PipelineStatus status={last.status} variant="badge" />
                            <span className="text-xs whitespace-nowrap text-gray-500 dark:text-gray-400">
                              {formatRelativeTime(last.started_at ?? last.created_at)}
                            </span>
                          </div>
                        ) : (
                          <span className="text-xs text-gray-400 dark:text-gray-500">Never run</span>
                        )}
                      </Table.Cell>
                      <Table.Cell className="hidden text-right font-mono text-xs tabular-nums md:table-cell">
                        {typical ? `~${formatDuration(typical)}` : "—"}
                      </Table.Cell>
                      <Table.Cell className="hidden text-right font-mono text-xs tabular-nums md:table-cell">
                        {pipelineStats?.success_rate != null ? `${Math.round(pipelineStats.success_rate * 100)}%` : "—"}
                      </Table.Cell>
                    </Table.Row>
                  );
                })}
              </Table.Body>
            )}
          </Table.Root>
        </Card>
      </Section>

      <Section icon={<History className="size-4" />} title="Recent runs">
        <Card className="overflow-hidden">
          <RunsTable
            runs={recent}
            stats={stats}
            page={page}
            now={now}
            principals={principals}
            emptyText={activity.data ? "No runs yet." : "Loading runs…"}
            data-testid="recent-runs"
          />
        </Card>
      </Section>

      {editing && (
        <PipelineEditor
          key={projectId}
          project={projectId}
          onSaved={refresh}
          onClose={() => setEditing(false)}
        />
      )}
    </div>
  );
}
