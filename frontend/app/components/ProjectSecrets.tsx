import { useEffect, useState } from "react";
import type { FormEvent, ReactNode } from "react";
import { Pencil, Plus, Trash2 } from "lucide-react";
import {
  Button, Card, CardContent, CardHeader, CardTitle, Input, Modal, Paragraph, Textarea,
} from "~/components";

const credentialTypes = {
  value: "Value",
  map: "Environment map",
  login_password: "Login and password",
  agent_env: "Agent environment variable",
  agent_file: "Agent file",
  agent_cmd: "Agent command",
};

type CredentialType = keyof typeof credentialTypes;
type Secret = {
  id: string;
  name: string;
  type: CredentialType;
  as: "env" | "file";
  mask: boolean;
  hash_code: string;
};
type Grant = { can_create: boolean; can_modify: boolean };
type MyAcls = {
  is_godmode: boolean;
  projects: {
    id: string;
    permission: Grant;
    scoped_grants: { scope: string; permission: Grant }[];
  }[];
};
type Dialog = { kind: "create" } | { kind: "replace" | "delete"; secret: Secret };

const noWrites: Grant = { can_create: false, can_modify: false };
const selectStyle = "w-full rounded-(--radius-component) border border-gray-300 bg-white px-3 py-2 text-sm dark:border-gray-700 dark:bg-gray-900";

function Field({ label, children }: { label: string; children: ReactNode }) {
  return <label className="grid gap-1 text-sm font-medium">{label}{children}</label>;
}

async function secretRequest<T>(url: string, init?: RequestInit): Promise<T> {
  const response = await fetch(url, { credentials: "include", ...init });
  if (!response.ok) {
    const body = await response.json().catch(() => null);
    throw new Error(body?.error?.message ?? `Request failed (HTTP ${response.status})`);
  }
  return (response.status === 204 ? undefined : await response.json()) as T;
}

function CredentialFields({ type }: { type: CredentialType }) {
  const [rows, setRows] = useState([0]);
  switch (type) {
    case "value":
      return <Field label="Value"><Textarea name="value" required spellCheck={false} /></Field>;
    case "map":
      return (
        <div className="grid gap-3">
          {rows.map((row, index) => (
            <div key={row} className="flex flex-wrap items-end gap-2">
              <Field label={`Variable ${index + 1}`}>
                <Input name="map_key" required pattern="[A-Za-z_][A-Za-z0-9_]*" />
              </Field>
              <Field label={`Value ${index + 1}`}>
                <Textarea name="map_value" spellCheck={false} rows={2} />
              </Field>
              <Button type="button" variant="ghost" size="icon" title={`Remove variable ${index + 1}`}
                disabled={rows.length === 1} onClick={() => setRows(rows.filter((id) => id !== row))}>
                <Trash2 className="size-4" />
              </Button>
            </div>
          ))}
          <div>
            <Button type="button" variant="secondary" size="sm"
              onClick={() => setRows([...rows, rows[rows.length - 1] + 1])}>
              Add variable
            </Button>
          </div>
        </div>
      );
    case "login_password":
      return (
        <div className="grid gap-3 sm:grid-cols-2">
          <Field label="Login"><Input name="login" required /></Field>
          <Field label="Password"><Input name="password" type="password" autoComplete="new-password" required /></Field>
          <Field label="Login variable"><Input name="login_var" placeholder="NAME_LOGIN" pattern="[A-Za-z_][A-Za-z0-9_]*" /></Field>
          <Field label="Password variable"><Input name="password_var" placeholder="NAME_PASSWORD" pattern="[A-Za-z_][A-Za-z0-9_]*" /></Field>
        </div>
      );
    case "agent_env":
      return <Field label="Source variable"><Input name="from" placeholder="Defaults to the credential name" /></Field>;
    case "agent_file":
      return <Field label="Path on the agent"><Input name="path" required /></Field>;
    case "agent_cmd":
      return (
        <>
          <Field label="Command on the agent"><Textarea name="command" required spellCheck={false} monospace /></Field>
          <Field label="Timeout in seconds"><Input type="number" name="timeout_secs" min={1} max={300} placeholder="30" /></Field>
        </>
      );
  }
}

function readCredential(form: FormData, type: CredentialType) {
  const credential: Record<string, unknown> = {
    name: form.get("name"), type, as: form.get("as"), mask: form.has("mask"),
  };
  for (const key of ["value", "login", "password", "login_var", "password_var", "from", "path", "command"]) {
    if (form.has(key)) credential[key] = form.get(key);
  }
  if (type === "map") {
    const keys = form.getAll("map_key").map(String);
    const values = form.getAll("map_value");
    if (new Set(keys).size !== keys.length) throw new Error("Use a different name for each variable.");
    credential.values = Object.fromEntries(keys.map((key, index) => [key, values[index]]));
  }
  const timeout = form.get("timeout_secs");
  if (timeout) credential.timeout_secs = Number(timeout);
  return credential;
}

export function ProjectSecrets({ projectId }: { projectId: string }) {
  const url = `/api/v1/projects/${encodeURIComponent(projectId)}/secrets`;
  const [items, setItems] = useState<Secret[] | null>(null);
  const [grants, setGrants] = useState(noWrites);
  const [loadError, setLoadError] = useState("");
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [type, setType] = useState<CredentialType>("value");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    const abort = new AbortController();
    const options = { signal: abort.signal };
    Promise.all([
      secretRequest<{ items: Secret[] }>(url, options),
      secretRequest<MyAcls>("/api/v1/accesscheck/me/acls", options),
    ]).then(([result, acls]) => {
      if (abort.signal.aborted) return;
      const project = acls.projects.find((entry) => entry.id === projectId);
      const applicable = project
        ? [project.permission, ...project.scoped_grants.filter(({ scope }) => scope === "secrets").map(({ permission }) => permission)]
        : [];
      setGrants({
        can_create: acls.is_godmode || applicable.some((grant) => grant.can_create),
        can_modify: acls.is_godmode || applicable.some((grant) => grant.can_modify),
      });
      setItems(result.items);
    }).catch((err: Error) => {
      if (!abort.signal.aborted) setLoadError(err.message);
    });
    return () => abort.abort();
  }, [projectId, url]);

  function open(next: Dialog) {
    setError("");
    setType(next.kind === "create" ? "value" : next.secret.type);
    setDialog(next);
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!dialog || busy) return;
    setError("");
    setBusy(true);
    const target = dialog.kind === "create" ? url : `${url}/${encodeURIComponent(dialog.secret.id)}`;
    try {
      if (dialog.kind === "delete") {
        await secretRequest<void>(target, { method: "DELETE" });
        setItems((current) => (current ?? []).filter((item) => item.id !== dialog.secret.id));
      } else {
        const form = new FormData(event.currentTarget);
        const body = {
          id: dialog.kind === "create" ? form.get("id") : dialog.secret.id,
          credential: readCredential(form, type),
          hash_code: dialog.kind === "replace" ? dialog.secret.hash_code : undefined,
        };
        const saved = await secretRequest<Secret>(target, {
          method: dialog.kind === "create" ? "POST" : "PUT",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(body),
        });
        setItems((current) => [...(current ?? []).filter((item) => item.id !== saved.id), saved]
          .sort((a, b) => a.id.localeCompare(b.id)));
      }
      setDialog(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Unable to save the secret.");
    } finally {
      setBusy(false);
    }
  }

  return (
    <Card data-testid="project-secrets">
      <CardHeader>
        <div className="flex items-center justify-between gap-3">
          <CardTitle>Project secrets</CardTitle>
          {grants.can_create && (
            <Button size="sm" onClick={() => open({ kind: "create" })} data-testid="add-project-secret">
              <Plus className="size-4" /> Add secret
            </Button>
          )}
        </div>
      </CardHeader>
      <CardContent>
        {loadError && <p role="alert" className="text-sm text-red-700 dark:text-red-400">{loadError}</p>}
        {!items && !loadError && <Paragraph variant="muted" size="sm">Loading secrets…</Paragraph>}
        {items?.length === 0 && <Paragraph variant="muted" size="sm">No project secrets to display.</Paragraph>}
        {!!items?.length && (
          <ul className="divide-y divide-gray-200 dark:divide-gray-800">
            {items.map((item) => (
              <li key={item.id} className="flex items-center justify-between gap-3 py-3" data-testid={`project-secret-${item.id}`}>
                <div className="min-w-0">
                  <p className="font-medium break-all">{item.id}</p>
                  <Paragraph variant="muted" size="sm">
                    {credentialTypes[item.type]} · {item.as === "file" ? "File" : "Environment variable"}
                  </Paragraph>
                  {item.name !== item.id && <p className="text-sm break-all">{item.name}</p>}
                </div>
                {grants.can_modify && (
                  <div className="flex shrink-0 gap-1">
                    <Button variant="ghost" size="icon" title="Replace secret" onClick={() => open({ kind: "replace", secret: item })}>
                      <Pencil className="size-4" />
                    </Button>
                    <Button variant="ghost" size="icon" title="Delete secret" onClick={() => open({ kind: "delete", secret: item })}>
                      <Trash2 className="size-4" />
                    </Button>
                  </div>
                )}
              </li>
            ))}
          </ul>
        )}
      </CardContent>
      <Modal.Root open={dialog !== null} onOpenChange={(isOpen) => { if (!isOpen && !busy) setDialog(null); }}>
        {dialog && (
          <Modal.Content>
            <Modal.Header>
              <Modal.Title>{dialog.kind === "create" ? "Add secret" : dialog.kind === "replace" ? "Replace secret" : "Delete secret"}</Modal.Title>
              <Modal.Description>
                {dialog.kind === "create" ? "Choose how Agent V2 will resolve this credential."
                  : dialog.kind === "replace" ? `Enter a new credential for ${dialog.secret.id}.`
                  : `Delete ${dialog.secret.id} from this project?`}
              </Modal.Description>
            </Modal.Header>
            <form onSubmit={submit} className="flex min-h-0 flex-col" data-testid="project-secret-form">
              <div className="grid gap-3 overflow-y-auto p-4">
                {dialog.kind !== "delete" && (
                  <>
                    {dialog.kind === "create" && (
                      <Field label="Secret ID">
                        <Input name="id" required maxLength={96} pattern={"[A-Za-z0-9_\\-]+"} />
                      </Field>
                    )}
                    <Field label="Credential name">
                      <Input name="name" defaultValue={dialog.kind === "replace" ? dialog.secret.name : ""} required maxLength={128} />
                    </Field>
                    <Field label="Type">
                      <select className={selectStyle} value={type} onChange={(event) => setType(event.target.value as CredentialType)}>
                        {Object.entries(credentialTypes).map(([id, label]) => <option key={id} value={id}>{label}</option>)}
                      </select>
                    </Field>
                    <Field label="Deliver as">
                      <select className={selectStyle} name="as" defaultValue={dialog.kind === "replace" ? dialog.secret.as : "env"}>
                        <option value="env">Environment variable</option>
                        <option value="file">File</option>
                      </select>
                    </Field>
                    <CredentialFields key={type} type={type} />
                    <label className="flex items-center gap-2 text-sm">
                      <input type="checkbox" name="mask" defaultChecked={dialog.kind === "create" || dialog.secret.mask} />
                      Mask resolved values in agent logs
                    </label>
                  </>
                )}
                {error && <p role="alert" className="text-sm text-red-700 dark:text-red-400">{error}</p>}
              </div>
              <Modal.Footer>
                <Button type="button" variant="secondary" disabled={busy} onClick={() => setDialog(null)}>Cancel</Button>
                <Button type="submit" variant={dialog.kind === "delete" ? "destructive" : "primary"} disabled={busy}>
                  {dialog.kind === "delete" ? "Delete secret" : "Save secret"}
                </Button>
              </Modal.Footer>
            </form>
          </Modal.Content>
        )}
      </Modal.Root>
    </Card>
  );
}
