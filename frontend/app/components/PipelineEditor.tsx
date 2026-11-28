import { useState, type FormEvent } from "react";
import { useNavigate } from "react-router";
import { Button, Input, Modal, Paragraph, Select, Textarea } from "~/components";
import { pipelinePaths, pipelineRequest, type Pipeline, type Source } from "~/lib/pipelines";

interface Props {
  project: string;
  pipeline?: Pipeline;
  onClose: () => void;
  onSaved: () => void;
}

export function PipelineEditor({ project, pipeline, onClose, onSaved }: Props) {
  const navigate = useNavigate();
  const { api, page } = pipelinePaths(project);
  const source = pipeline?.source;
  const [kind, setKind] = useState<Source["type"]>(source?.type ?? "inline");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const data = new FormData(event.currentTarget);
    const field = (name: string) => String(data.get(name) ?? "");
    const id = pipeline?.id ?? field("id");
    const body = {
      id,
      name: field("name"),
      description: field("description"),
      labels: pipeline?.labels,
      annotations: pipeline?.annotations,
      hash_code: pipeline?.hash_code,
      source:
        kind === "inline"
          ? { type: kind, script: field("script") }
          : {
              type: kind,
              repository: field("repository").trim() || undefined,
              path: field("path").trim() || "pipelines.js",
              branch: field("branch").trim() || undefined,
            },
    };
    setBusy(true);
    setError("");
    try {
      await pipelineRequest(pipeline ? `${api}/pipelines/${encodeURIComponent(id)}` : `${api}/pipelines`, {
        method: pipeline ? "PUT" : "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
      if (pipeline) onSaved();
      else await navigate(`${page}/${encodeURIComponent(id)}`);
      onClose();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Modal.Root
      open
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
    >
      <Modal.Content aria-describedby={undefined}>
        <Modal.Header>
          <Modal.Title>{pipeline ? `Edit ${pipeline.id}` : "Create pipeline"}</Modal.Title>
        </Modal.Header>
        <form onSubmit={save} className="flex min-h-0 flex-col">
          <div className="grid gap-3 overflow-y-auto p-4 text-sm">
            {!pipeline && (
              <label>
                Pipeline ID
                <Input
                  name="id"
                  data-testid="pipeline-id"
                  required
                  maxLength={96}
                  pattern={"[A-Za-z0-9_\\-]+"}
                />
              </label>
            )}
            <label>
              Name
              <Input
                name="name"
                data-testid="pipeline-name"
                defaultValue={pipeline?.name}
                placeholder="Defaults to the pipeline ID"
              />
            </label>
            <label>
              Description
              <Textarea
                name="description"
                data-testid="pipeline-description"
                rows={2}
                defaultValue={pipeline?.description}
              />
            </label>
            <label>
              Source
              <Select
                value={kind}
                data-testid="pipeline-source"
                onChange={(e) => setKind(e.target.value as Source["type"])}
              >
                <option value="inline">Inline JavaScript</option>
                <option value="repo">Project repository</option>
              </Select>
            </label>
            <label hidden={kind !== "inline"}>
              JavaScript
              <Textarea
                data-testid="pipeline-script"
                name="script"
                required={kind === "inline"}
                monospace
                spellCheck={false}
                rows={9}
                placeholder={'function test() { run("task test") }\nCI = [test]'}
                defaultValue={source?.type === "inline" ? source.script : ""}
              />
            </label>
            <div hidden={kind !== "repo"}>
              <label>
                Repository
                <Input
                  name="repository"
                  data-testid="pipeline-repository"
                  placeholder="First project repository"
                  defaultValue={source?.type === "repo" ? source.repository : ""}
                />
              </label>
              <label>
                File path
                <Input
                  name="path"
                  data-testid="pipeline-path"
                  placeholder="pipelines.js"
                  defaultValue={source?.type === "repo" ? source.path : ""}
                />
              </label>
              <label>
                Source branch
                <Input
                  name="branch"
                  data-testid="pipeline-source-branch"
                  placeholder="Use the run branch"
                  defaultValue={source?.type === "repo" ? source.branch : ""}
                />
              </label>
            </div>
            {error && (
              <div role="alert">
                <Paragraph variant="danger">{error}</Paragraph>
              </div>
            )}
          </div>
          <Modal.Footer>
            <Button
              variant="secondary"
              type="button"
              disabled={busy}
              onClick={onClose}
              data-testid="pipeline-dismiss"
            >
              Cancel
            </Button>
            <Button disabled={busy} data-testid="pipeline-save">
              {busy ? "Saving…" : "Save pipeline"}
            </Button>
          </Modal.Footer>
        </form>
      </Modal.Content>
    </Modal.Root>
  );
}
