import { PipelinesDashboard } from "~/components/PipelinesDashboard";
import type { Route } from "./+types/project-pipelines";

export { PipelinePageError as ErrorBoundary } from "~/components/PipelinePageError";

export function meta() {
  return [{ title: "Pipelines - Critical" }];
}

export default function Pipelines({ params }: Route.ComponentProps) {
  return (
    <div className="mx-auto w-full min-w-0 max-w-6xl px-3 py-6 sm:px-6">
      <PipelinesDashboard key={params.project_id} projectId={params.project_id} />
    </div>
  );
}
