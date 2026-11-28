import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import {
  Button,
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  H1,
  Paragraph,
  ScrollableLogWindow,
} from "~/components";
import { PipelineStatus } from "~/components/PipelineStatus";
import {
  pipelinePaths,
  pipelinePermissions,
  pipelineRequest,
  isActive,
  type PipelineRun,
} from "~/lib/pipelines";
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
  return { run, url, page, canCancel: permissions.modify };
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
    <div>
      {error && (
        <div role="alert">
          {error}{" "}
          <Button size="sm" data-testid="retry-call-log" onClick={() => setRetry(retry + 1)}>
            Retry log
          </Button>
        </div>
      )}
      <ScrollableLogWindow logs={log || "No output yet."} />
    </div>
  );
}

export default function RunPage({ loaderData }: Route.ComponentProps) {
  return <RunDetail key={loaderData.url} {...loaderData} />;
}

function RunDetail({ run: initial, url, page, canCancel }: Route.ComponentProps["loaderData"]) {
  const [run, setRun] = useState(initial);
  const [pollError, setPollError] = useState("");
  const [cancelError, setCancelError] = useState("");
  const [cancelRequested, setCancelRequested] = useState(false);
  const active = isActive(run.status);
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

  return (
    <div className="mx-auto grid min-w-0 grid-cols-1 w-full max-w-6xl gap-5 px-3 py-6 sm:px-6">
      <Link to={page} data-testid="run-history" className="underline">
        Run history
      </Link>
      <div className="flex flex-wrap justify-between gap-3">
        <div className="min-w-0 break-words">
          <H1>
            {run.pipeline} / {run.entry}
          </H1>
          <Paragraph variant="muted" size="sm">
            {run.id} · {new Date(run.created_at).toLocaleString()}
          </Paragraph>
          {(run.source?.branch || run.branch) && (
            <Paragraph size="sm">
              {run.source?.branch || run.branch} {run.source?.commit}
            </Paragraph>
          )}
          <div role="status" data-testid="run-status">
            <PipelineStatus status={run.status} />
          </div>
        </div>
        {active && canCancel && (
          <Button variant="destructive" data-testid="cancel-run" onClick={cancel} disabled={cancelRequested}>
            {cancelRequested ? "Cancel requested" : "Cancel run"}
          </Button>
        )}
      </div>
      {(pollError || cancelError || run.error) && (
        <div role="alert">
          <Paragraph variant="danger">
            {[pollError, cancelError, run.error].filter(Boolean).join(" · ")}
          </Paragraph>
        </div>
      )}
      {run.steps.map((step, si) => (
        <Card key={si}>
          <CardHeader>
            <div className="flex flex-wrap items-baseline justify-between gap-2">
              <CardTitle>{step.name}</CardTitle>
              <PipelineStatus status={step.status} />
            </div>
          </CardHeader>
          <CardContent>
            <div className="grid min-w-0 gap-4">
              {step.error && <Paragraph variant="danger">{step.error}</Paragraph>}
              {!step.calls.length && (
                <Paragraph size="sm" variant="muted">
                  No shell calls recorded.
                </Paragraph>
              )}
              {step.calls.map((call, ci) => (
                <section key={ci} className="grid min-w-0 gap-1">
                  <Paragraph size="sm">
                    {call.capability} · {call.status}
                    {call.exit_code != null && ` · exit ${call.exit_code}`}
                  </Paragraph>
                  <code className="whitespace-pre-wrap break-all">{call.command}</code>
                  {call.error && <Paragraph variant="danger">{call.error}</Paragraph>}
                  <CallLog url={`${url}/logs/${si}/${ci}`} terminal={!active} />
                </section>
              ))}
            </div>
          </CardContent>
        </Card>
      ))}
    </div>
  );
}
