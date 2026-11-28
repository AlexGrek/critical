import { Link, useParams, useRevalidator, useRouteError } from "react-router";
import { Button, Card, CardContent, CardHeader, CardTitle, Paragraph } from "~/components";

export function PipelinePageError() {
  const error = useRouteError();
  const { project_id } = useParams();
  const revalidator = useRevalidator();
  return (
    <div className="mx-auto w-full max-w-6xl px-3 py-6 sm:px-6">
      <Card>
        <CardHeader>
          <CardTitle>Couldn’t load pipeline data</CardTitle>
        </CardHeader>
        <CardContent>
          <div className="grid gap-3">
            <div role="alert">
              <Paragraph variant="danger">
                {error instanceof Error ? error.message : "The request failed."}
              </Paragraph>
            </div>
            <div className="flex items-center gap-3">
              <Button
                variant="secondary"
                data-testid="retry-pipeline-page"
                disabled={revalidator.state !== "idle"}
                onClick={() => revalidator.revalidate()}
              >
                Retry
              </Button>
              <Link
                className="underline"
                data-testid="return-to-project"
                to={`/p/${encodeURIComponent(project_id!)}`}
              >
                Back to project
              </Link>
            </div>
          </div>
        </CardContent>
      </Card>
    </div>
  );
}
