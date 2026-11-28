import { Ban, CheckCircle2, CircleX, Clock3, LoaderCircle, SkipForward } from "lucide-react";
import { Paragraph } from "~/components";
import type { RunBrief } from "~/lib/pipelines";

const statuses = {
  queued: { icon: Clock3, variant: "muted" },
  running: { icon: LoaderCircle, variant: "primary" },
  succeeded: { icon: CheckCircle2, variant: "success" },
  failed: { icon: CircleX, variant: "danger" },
  canceled: { icon: Ban, variant: "muted" },
  skipped: { icon: SkipForward, variant: "muted" },
} as const;

export function PipelineStatus({ status }: { status: RunBrief["status"] }) {
  const { icon: Icon, variant } = statuses[status];
  return (
    <Paragraph as="span" size="sm" variant={variant} weight="semibold">
      <Icon aria-hidden="true" className="mr-1 inline-block size-4 align-text-bottom" />
      {status}
    </Paragraph>
  );
}
