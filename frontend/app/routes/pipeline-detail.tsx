import { useState } from "react";
import { Form, Link, redirect, useFetcher, useNavigation, useRevalidator } from "react-router";
import {
  Button,
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  CodeBlock,
  H1,
  Input,
  Modal,
  Paragraph,
  Select,
} from "~/components";
import { PipelineEditor } from "~/components/PipelineEditor";
import {
  pipelinePaths,
  pipelinePermissions,
  pipelineRequest,
  type Entries,
  type Pipeline,
  type RunBrief,
} from "~/lib/pipelines";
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
  const run = useFetcher<typeof clientAction>();
  const remove = useFetcher<typeof clientAction>();
  const navigation = useNavigation();
  const revalidator = useRevalidator();
  const entries = discovery.entries;
  const source = pipeline.source;
  return (
    <div className="mx-auto grid min-w-0 grid-cols-1 w-full max-w-6xl gap-5 px-3 py-6 sm:px-6">
      <Link to={page} data-testid="all-pipelines" className="underline">
        All pipelines
      </Link>
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 break-words">
          <H1>{pipeline.name}</H1>
          <Paragraph variant="muted">{pipeline.id}</Paragraph>
          {pipeline.description && <Paragraph>{pipeline.description}</Paragraph>}
        </div>
        {permissions.modify && (
          <div className="flex gap-2">
            <Button variant="secondary" data-testid="pipeline-edit" onClick={() => setDialog("edit")}>
              Edit
            </Button>
            <Button variant="ghost" data-testid="pipeline-delete" onClick={() => setDialog("delete")}>
              Delete
            </Button>
          </div>
        )}
      </div>
      <Card>
        <CardHeader>
          <CardTitle>{permissions.create ? "Run an entry" : "Entries"}</CardTitle>
        </CardHeader>
        <CardContent>
          <div className="grid gap-4">
            <Form method="get" className="flex flex-wrap items-end gap-2">
              <label>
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
              <Paragraph size="sm">
                {entries.commit.repository} · {entries.commit.branch} @ {entries.commit.sha.slice(0, 12)}
              </Paragraph>
            )}
            {entries && (
              <run.Form method="post" className="flex flex-wrap items-end gap-2">
                <input type="hidden" name="branch" value={branch} />
                <label>
                  Entry
                  <Select
                    data-testid="pipeline-entry"
                    name="entry"
                    disabled={navigation.state !== "idle" || draftBranch.trim() !== branch}
                    required
                  >
                    <optgroup label="Pipelines">
                      {Object.entries(entries.pipelines).map(([entry, steps]) => (
                        <option key={entry} value={entry}>
                          {entry} · {steps.join(" → ")}
                        </option>
                      ))}
                    </optgroup>
                    <optgroup label="Individual steps">
                      {entries.steps.map((step) => (
                        <option key={step} value={step}>
                          {step}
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
                    Start run
                  </Button>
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
