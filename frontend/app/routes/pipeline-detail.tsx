import { useMemo, useState, type ReactNode } from "react";
import { Form, Link, redirect, useFetcher, useNavigation, useRevalidator } from "react-router";
import { Activity, ArrowLeft, History, Play } from "lucide-react";
import {
  Button,
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  CodeBlock,
  H1,
  H3,
  Input,
  Modal,
  Paragraph,
  RunHistoryBars,
  Select,
  StageStrip,
} from "~/components";
import { PipelineEditor } from "~/components/PipelineEditor";
import { ActiveRunCard, RunsTable } from "~/components/PipelineRuns";
import { principalIdsOf } from "~/components/PipelinesDashboard";
import {
  pipelinePaths,
  pipelinePermissions,
  pipelineRequest,
  useNow,
  usePipelineActivity,
  type Entries,
  type Pipeline,
  type RunBrief,
  type RunSummary,
} from "~/lib/pipelines";
import { usePrincipals } from "~/lib/usePrincipals";
import { formatDuration } from "~/lib/utils";
import type { Route } from "./+types/pipeline-detail";

export { PipelinePageError as ErrorBoundary } from "~/components/PipelinePageError";

export function meta({ data }: Route.MetaArgs) {
  return [{ title: `${data?.pipeline.name ?? "Pipeline"} - Critical` }];
}

export async function clientLoader({ params, request }: Route.ClientLoaderArgs) {
  const project = params.project_id;
  const { api, page } = pipelinePaths(project);
  const url = `${api}/pipelines/${encodeURIComponent(params.pipeline_id)}`;
  const { signal } = request;
  const branch = new URL(request.url).searchParams.get("branch")?.trim() ?? "";
  const query = branch ? `?branch=${encodeURIComponent(branch)}` : "";
  const [pipeline, permissions, discovery] = await Promise.all([
    pipelineRequest<Pipeline>(url, { signal }),
    pipelinePermissions(project, signal),
    pipelineRequest<Entries>(`${url}/entries${query}`, { signal })
      .then((entries) => ({ entries, error: "" }))
      .catch((err: Error) => ({ entries: null, error: err.message })),
  ]);
  return { pipeline, permissions, discovery, project, page, branch };
}

export async function clientAction({ params, request }: Route.ClientActionArgs) {
  const { api, page } = pipelinePaths(params.project_id);
  const url = `${api}/pipelines/${encodeURIComponent(params.pipeline_id)}`;
  const form = await request.formData();
  try {
    if (form.get("intent") === "delete") {
      await pipelineRequest(url, { method: "DELETE" });
      return redirect(page);
    }
    const run = await pipelineRequest<RunBrief>(`${url}/runs`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ entry: form.get("entry"), branch: form.get("branch") || undefined }),
    });
    return redirect(`${page}/runs/${encodeURIComponent(run.id)}`);
  } catch (err) {
    return { error: (err as Error).message };
  }
}

export default function PipelineDetail({ loaderData }: Route.ComponentProps) {
  return (
    <Definition
      key={JSON.stringify([loaderData.project, loaderData.pipeline.id, loaderData.branch])}
      {...loaderData}
    />
  );
}

function Stat({ label, children }: { label: string; children: ReactNode }) {
  return (
    <Card className="grid min-w-0 content-start gap-2 p-4">
      <span className="text-xs font-semibold tracking-wider text-gray-500 uppercase dark:text-gray-400">{label}</span>
      {children}
    </Card>
  );
}

function Definition({
  pipeline,
  permissions,
  page,
  project,
  branch,
  discovery,
}: Route.ComponentProps["loaderData"]) {
  const [dialog, setDialog] = useState<"edit" | "delete" | null>(null);
  const [draftBranch, setDraftBranch] = useState(branch);
  const [entry, setEntry] = useState("");
  const run = useFetcher<typeof clientAction>();
  const remove = useFetcher<typeof clientAction>();
  const navigation = useNavigation();
  const revalidator = useRevalidator();
  const entries = discovery.entries;
  const source = pipeline.source;

  const activity = usePipelineActivity(project, { pipeline: pipeline.id, limit: 25 });
  const active = activity.data?.active ?? [];
  const recent = activity.data?.recent ?? [];
  const allStats = activity.data?.pipelines ?? {};
  const stats = allStats[pipeline.id];
  const now = useNow(active.length > 0);
  const principalIds = useMemo(() => principalIdsOf([...active, ...recent]), [activity.data]);
  const principals = usePrincipals(principalIds);
  const { api } = pipelinePaths(project);
  const cancel = async (target: RunSummary) => {
    await pipelineRequest(`${api}/pipeline_runs/${encodeURIComponent(target.id)}/cancel`, { method: "POST" });
    activity.refresh();
  };

  const options = entries ? [...Object.keys(entries.pipelines), ...entries.steps] : [];
  const current = options.includes(entry) ? entry : (options[0] ?? "");
  const previewSteps = entries ? (entries.pipelines[current] ?? (current ? [current] : [])) : [];
  const preview = previewSteps.map((name) => ({ name, status: "queued" as const }));
  const previewProgress = previewSteps.map((name) => ({
    elapsedMs: null,
    estimateMs: stats?.steps[name]?.ms ?? null,
    fill: 0,
    overrun: false,
  }));
  const entryEstimates = Object.entries(stats?.entries ?? {});

  return (
    <div className="mx-auto grid min-w-0 grid-cols-1 w-full max-w-6xl gap-6 px-3 py-6 sm:px-6">
      <Link
        to={page}
        data-testid="all-pipelines"
        className="inline-flex w-fit items-center gap-1 text-sm text-gray-500 hover:text-gray-900 dark:text-gray-400 dark:hover:text-gray-100"
      >
        <ArrowLeft className="size-4" />
        All pipelines
      </Link>
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="grid min-w-0 gap-1 break-words">
          <H1>{pipeline.name}</H1>
          <Paragraph variant="muted" size="sm">
            <span className="font-mono">{pipeline.id}</span> ·{" "}
            {source.type === "inline" ? "inline JavaScript" : `${source.repository || "first repository"}:${source.path}`}
          </Paragraph>
          {pipeline.description && <Paragraph>{pipeline.description}</Paragraph>}
        </div>
        {permissions.modify && (
          <div className="flex gap-2">
            <Button variant="secondary" size="sm" data-testid="pipeline-edit" onClick={() => setDialog("edit")}>
              Edit
            </Button>
            <Button variant="ghost" size="sm" data-testid="pipeline-delete" onClick={() => setDialog("delete")}>
              Delete
            </Button>
          </div>
        )}
      </div>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
        <Stat label="Recent runs">
          {stats?.last.length ? (
            <RunHistoryBars runs={stats.last} page={page} now={now} />
          ) : (
            <span className="text-sm text-gray-400 dark:text-gray-500">Never run</span>
          )}
        </Stat>
        <Stat label="Success rate">
          <span className="font-mono text-2xl font-semibold tabular-nums text-gray-900 dark:text-gray-100">
            {stats?.success_rate != null ? `${Math.round(stats.success_rate * 100)}%` : "—"}
          </span>
        </Stat>
        <Stat label="Typical duration">
          {entryEstimates.length ? (
            <ul className="grid gap-0.5 text-sm">
              {entryEstimates.map(([name, estimate]) => (
                <li key={name} className="flex justify-between gap-3">
                  <span className="truncate text-gray-700 dark:text-gray-300">{name}</span>
                  <span className="font-mono tabular-nums text-gray-900 dark:text-gray-100">
                    ~{formatDuration(estimate.ms)}
                  </span>
                </li>
              ))}
            </ul>
          ) : (
            <span className="text-sm text-gray-400 dark:text-gray-500">No successful runs yet</span>
          )}
        </Stat>
      </div>

      <Card>
        <CardHeader>
          <CardTitle>{permissions.create ? "Run an entry" : "Entries"}</CardTitle>
        </CardHeader>
        <CardContent>
          <div className="grid gap-4">
            <Form method="get" className="flex flex-wrap items-end gap-2">
              <label className="grid gap-1 text-sm">
                Run branch
                <Input
                  name="branch"
                  data-testid="run-branch"
                  placeholder="Repository default"
                  value={draftBranch}
                  onChange={(e) => setDraftBranch(e.target.value)}
                />
              </label>
              <Button
                variant="secondary"
                data-testid="discover-entries"
                disabled={navigation.state !== "idle"}
              >
                Discover entries
              </Button>
            </Form>
            {discovery.error && (
              <div role="alert">
                <Paragraph variant="danger">{discovery.error}</Paragraph>
              </div>
            )}
            {entries?.commit && (
              <Paragraph size="sm" variant="muted">
                {entries.commit.repository} · {entries.commit.branch} @{" "}
                <span className="font-mono">{entries.commit.sha.slice(0, 12)}</span>
              </Paragraph>
            )}
            {entries && (
              <run.Form method="post" className="grid gap-4">
                <input type="hidden" name="branch" value={branch} />
                <div className="flex flex-wrap items-end gap-2">
                  <label className="grid gap-1 text-sm">
                    Entry
                    <Select
                      data-testid="pipeline-entry"
                      name="entry"
                      value={current}
                      onChange={(e) => setEntry(e.target.value)}
                      disabled={navigation.state !== "idle" || draftBranch.trim() !== branch}
                      required
                    >
                      <optgroup label="Pipelines">
                        {Object.entries(entries.pipelines).map(([name, steps]) => (
                          <option key={name} value={name}>
                            {name} · {steps.join(" → ")}
                          </option>
                        ))}
                      </optgroup>
                      <optgroup label="Individual steps">
                        {entries.steps.map((name) => (
                          <option key={name} value={name}>
                            {name}
                          </option>
                        ))}
                      </optgroup>
                    </Select>
                  </label>
                  {permissions.create && (
                    <Button
                      data-testid="pipeline-start"
                      disabled={
                        !entries.steps.length ||
                        draftBranch.trim() !== branch ||
                        run.state !== "idle" ||
                        navigation.state !== "idle"
                      }
                    >
                      <Play className="size-4" />
                      Start run
                    </Button>
                  )}
                </div>
                {preview.length > 0 && (
                  <StageStrip steps={preview} progress={previewProgress} data-testid="entry-preview" />
                )}
              </run.Form>
            )}
            {run.data?.error && (
              <div role="alert">
                <Paragraph variant="danger">{run.data.error}</Paragraph>
              </div>
            )}
          </div>
        </CardContent>
      </Card>

      {active.length > 0 && (
        <section className="grid gap-3" data-testid="running-now">
          <div className="flex items-center gap-2">
            <Activity className="size-4 text-primary-500" />
            <H3>Running now</H3>
          </div>
          {active.map((r) => (
            <ActiveRunCard
              key={r.id}
              run={r}
              stats={stats}
              page={page}
              now={now}
              principals={principals}
              onCancel={permissions.modify ? cancel : undefined}
            />
          ))}
        </section>
      )}

      <section className="grid gap-3">
        <div className="flex items-center gap-2 text-gray-500 dark:text-gray-400">
          <History className="size-4" />
          <H3 className="text-gray-900 dark:text-gray-100">Runs</H3>
        </div>
        {activity.error && (
          <div role="alert">
            <Paragraph size="sm" variant="danger">{activity.error}</Paragraph>
          </div>
        )}
        <Card className="overflow-hidden">
          <RunsTable
            runs={recent}
            stats={allStats}
            page={page}
            now={now}
            principals={principals}
            showPipeline={false}
            emptyText={activity.data ? "This pipeline has not run yet." : "Loading runs…"}
            data-testid="pipeline-runs"
          />
        </Card>
      </section>

      <Card>
        <CardHeader>
          <CardTitle>{source.type === "inline" ? "Inline JavaScript" : "Repository source"}</CardTitle>
        </CardHeader>
        <CardContent>
          {source.type === "inline" ? (
            <CodeBlock language="javascript">{source.script}</CodeBlock>
          ) : (
            <Paragraph>
              {source.repository || "First project repository"} · {source.path} ·{" "}
              {source.branch || "Run branch"}
            </Paragraph>
          )}
        </CardContent>
      </Card>
      {dialog === "edit" && (
        <PipelineEditor
          pipeline={pipeline}
          project={project}
          onClose={() => setDialog(null)}
          onSaved={() => revalidator.revalidate()}
        />
      )}
      <Modal.Root
        open={dialog === "delete"}
        onOpenChange={(open) => {
          if (!open && remove.state === "idle") setDialog(null);
        }}
      >
        <Modal.Content>
          <Modal.Header>
            <Modal.Title>Delete pipeline?</Modal.Title>
            <Modal.Description>Delete {pipeline.id} from this project?</Modal.Description>
          </Modal.Header>
          <remove.Form method="post">
            <input type="hidden" name="intent" value="delete" />
            {remove.data?.error && <p role="alert">{remove.data.error}</p>}
            <Modal.Footer>
              <Button
                type="button"
                variant="secondary"
                disabled={remove.state !== "idle"}
                data-testid="pipeline-keep"
                onClick={() => setDialog(null)}
              >
                Keep pipeline
              </Button>
              <Button
                variant="destructive"
                data-testid="confirm-pipeline-delete"
                disabled={remove.state !== "idle"}
              >
                Delete pipeline
              </Button>
            </Modal.Footer>
          </remove.Form>
        </Modal.Content>
      </Modal.Root>
    </div>
  );
}
