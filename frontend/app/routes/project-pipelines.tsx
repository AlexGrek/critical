import { useState } from "react";
import { Link, useRevalidator } from "react-router";
import { Plus, RefreshCw } from "lucide-react";
import { Button, Card, CardContent, CardHeader, CardTitle, H1, Paragraph } from "~/components";
import { PipelineEditor } from "~/components/PipelineEditor";
import { PipelineStatus } from "~/components/PipelineStatus";
import {
  pipelinePaths,
  pipelinePermissions,
  pipelineRequest,
  type PipelineBrief,
  type RunBrief,
} from "~/lib/pipelines";
import type { Route } from "./+types/project-pipelines";

export { PipelinePageError as ErrorBoundary } from "~/components/PipelinePageError";

export function meta() {
  return [{ title: "Pipelines - Critical" }];
}

export async function clientLoader({ params, request }: Route.ClientLoaderArgs) {
  const project = params.project_id;
  const { api, page } = pipelinePaths(project);
  const { signal } = request;
  const [definitions, history, permissions] = await Promise.all([
    pipelineRequest<{ items: PipelineBrief[] }>(`${api}/pipelines`, { signal }),
    pipelineRequest<{ items: RunBrief[] }>(`${api}/pipeline_runs`, { signal }),
    pipelinePermissions(project, signal),
  ]);
  return {
    project,
    page,
    definitions: definitions.items,
    history: history.items.sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at)),
    permissions,
  };
}

export default function Pipelines({ loaderData }: Route.ComponentProps) {
  const { project, page, definitions, history, permissions } = loaderData;
  const [editing, setEditing] = useState(false);
  const revalidator = useRevalidator();
  return (
    <div className="mx-auto grid min-w-0 grid-cols-1 w-full max-w-6xl gap-5 px-3 py-6 sm:px-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <H1>Pipelines</H1>
        {permissions.create && (
          <Button onClick={() => setEditing(true)} data-testid="pipeline-create">
            <Plus size={16} />
            Create pipeline
          </Button>
        )}
      </div>
      <Card>
        <CardHeader>
          <CardTitle>Definitions</CardTitle>
        </CardHeader>
        <CardContent>
          {!definitions.length && (
            <Paragraph variant="muted">No pipelines defined for this project.</Paragraph>
          )}
          <ul className="grid gap-3">
            {definitions.map((p) => (
              <li key={p.id}>
                <Link
                  className="font-semibold underline break-all"
                  to={`${page}/${encodeURIComponent(p.id)}`}
                  data-testid={`pipeline-${p.id}`}
                >
                  {p.name}
                </Link>
                <Paragraph size="sm" variant="muted">
                  {p.id} · {p.source.type === "inline" ? "Inline JavaScript" : p.source.path}
                </Paragraph>
                {p.description && <Paragraph size="sm">{p.description}</Paragraph>}
              </li>
            ))}
          </ul>
        </CardContent>
      </Card>
      <Card>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <CardTitle>Run history</CardTitle>
            <Button
              variant="ghost"
              size="icon"
              title="Refresh run history"
              data-testid="refresh-runs"
              disabled={revalidator.state !== "idle"}
              onClick={() => revalidator.revalidate()}
            >
              <RefreshCw size={16} />
            </Button>
          </div>
        </CardHeader>
        <CardContent>
          {!history.length && <Paragraph variant="muted">No runs yet.</Paragraph>}
          <ol className="grid gap-3">
            {history.map((run) => (
              <li key={run.id} className="flex flex-wrap justify-between gap-2">
                <div>
                  <Link
                    className="font-semibold underline break-all"
                    data-testid={`run-${run.id}`}
                    to={`${page}/runs/${encodeURIComponent(run.id)}`}
                  >
                    {run.pipeline} / {run.entry}
                  </Link>
                  <Paragraph size="sm" variant="muted">
                    {new Date(run.created_at).toLocaleString()}
                    {run.branch && ` · ${run.branch}`}
                  </Paragraph>
                </div>
                <PipelineStatus status={run.status} />
              </li>
            ))}
          </ol>
        </CardContent>
      </Card>
      {editing && (
        <PipelineEditor
          key={project}
          project={project}
          onSaved={() => revalidator.revalidate()}
          onClose={() => setEditing(false)}
        />
      )}
    </div>
  );
}
