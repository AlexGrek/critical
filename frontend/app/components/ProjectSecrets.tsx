import { useEffect, useMemo, useState } from "react";
import type { FormEvent, ReactNode } from "react";
import {
  Braces, Check, Copy, Eye, EyeOff, FileText, Info, KeyRound, LoaderCircle, Pencil, Plus, Search, Server,
  Terminal, Trash2, UserRound,
} from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { cn } from "~/lib/utils";
import { Button } from "./Button";
import { Card } from "./Card";
import { H3 } from "./Header";
import { Input } from "./Input";
import { Modal } from "./Modal";
import { Paragraph } from "./Paragraph";
import { Select } from "./Select";
import { Textarea } from "./Textarea";

const credentialTypes = {
  value: { label: "Value", icon: KeyRound, hint: "A single string, exposed as one variable or file." },
  map: { label: "Environment map", icon: Braces, hint: "Several variables stored together." },
  login_password: { label: "Login and password", icon: UserRound, hint: "Two variables: NAME_LOGIN and NAME_PASSWORD." },
  agent_env: { label: "Agent environment variable", icon: Server, hint: "Read from the agent's own environment." },
  agent_file: { label: "Agent file", icon: FileText, hint: "Read from a file on the agent." },
  agent_cmd: { label: "Agent command", icon: Terminal, hint: "The output of a command run on the agent." },
} satisfies Record<string, { label: string; icon: LucideIcon; hint: string }>;

type CredentialType = keyof typeof credentialTypes;
type Secret = {
  id: string;
  name: string;
  type: CredentialType;
  as: "env" | "file";
  mask: boolean;
  hash_code: string;
};
type Credential = {
  name: string;
  type: CredentialType;
  as?: "env" | "file";
  mask?: boolean;
  value?: string;
  values?: Record<string, string>;
  login?: string;
  password?: string;
  login_var?: string;
  password_var?: string;
  from?: string;
  path?: string;
  command?: string;
  timeout_secs?: number;
};
type Revealed = { id: string; hash_code?: string; credential: Credential };
type Grant = { can_create: boolean; can_modify: boolean };
type MyAcls = {
  is_godmode: boolean;
  projects: {
    id: string;
    permission: Grant;
    scoped_grants: { scope: string; permission: Grant }[];
  }[];
};
type Access = { create: boolean; modify: boolean; reveal: boolean };
type Dialog =
  | { kind: "create" }
  | { kind: "edit"; secret: Secret; current: Credential | null }
  | { kind: "delete"; secret: Secret };
type RevealState = { status: "loading" } | { status: "error"; message: string } | { status: "shown"; data: Revealed };

const noAccess: Access = { create: false, modify: false, reveal: false };
const envPattern = "[A-Za-z_][A-Za-z0-9_]*";

function Field({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return (
    <div className="grid min-w-0 content-start gap-1">
      <label className="grid min-w-0 content-start gap-1 text-sm font-medium text-gray-900 dark:text-gray-100">
        {label}
        {children}
      </label>
      {hint && <span className="text-xs text-gray-500 dark:text-gray-400">{hint}</span>}
    </div>
  );
}

function Tag({ children, tone = "gray" }: { children: ReactNode; tone?: "gray" | "amber" | "primary" }) {
  return (
    <span
      className={cn(
        "inline-flex items-center gap-1 rounded-(--radius-component) px-1.5 py-0.5 text-[11px] font-medium whitespace-nowrap",
        tone === "gray" && "bg-gray-100 text-gray-600 dark:bg-gray-800 dark:text-gray-300",
        tone === "amber" && "bg-amber-100 text-amber-800 dark:bg-amber-950/60 dark:text-amber-300",
        tone === "primary" && "bg-primary-100 text-primary-800 dark:bg-primary-950/60 dark:text-primary-300",
      )}
    >
      {children}
    </span>
  );
}

async function secretRequest<T>(url: string, init?: RequestInit): Promise<T> {
  const response = await fetch(url, { credentials: "include", ...init });
  if (!response.ok) {
    const body = await response.json().catch(() => null);
    throw new Error(body?.error?.message ?? `Request failed (HTTP ${response.status})`);
  }
  return (response.status === 204 ? undefined : await response.json()) as T;
}

function CopyButton({ value, label, ...props }: { value: string; label: string; "data-testid"?: string }) {
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 1200);
    return () => clearTimeout(timer);
  }, [copied]);
  return (
    <Button
      type="button"
      variant="ghost"
      size="icon"
      title={copied ? "Copied" : `Copy ${label}`}
      onClick={() => navigator.clipboard.writeText(value).then(() => setCopied(true), () => undefined)}
      {...props}
    >
      {copied ? <Check className="size-4 text-green-600 dark:text-green-400" /> : <Copy className="size-4" />}
    </Button>
  );
}

/** Variables a credential exposes, as far as the metadata (or the revealed credential) tells. */
function variablesOf(secret: Secret, credential?: Credential) {
  if (secret.type === "map") return credential?.values ? Object.keys(credential.values) : [];
  if (secret.type === "login_password") {
    return [
      credential?.login_var || `${secret.name}_LOGIN`,
      credential?.password_var || `${secret.name}_PASSWORD`,
    ];
  }
  return [secret.name];
}

/** Rows shown for a revealed credential: label, value, and whether the value is secret material. */
function revealedRows(credential: Credential): { key: string; label: string; value: string; code?: boolean }[] {
  switch (credential.type) {
    case "value":
      return [{ key: "value", label: credential.name, value: credential.value ?? "" }];
    case "map":
      return Object.entries(credential.values ?? {}).map(([key, value]) => ({ key: `map-${key}`, label: key, value }));
    case "login_password":
      return [
        { key: "login", label: credential.login_var || `${credential.name}_LOGIN`, value: credential.login ?? "" },
        { key: "password", label: credential.password_var || `${credential.name}_PASSWORD`, value: credential.password ?? "" },
      ];
    case "agent_env":
      return [{ key: "from", label: "Agent variable", value: credential.from || credential.name }];
    case "agent_file":
      return [{ key: "path", label: "Path on the agent", value: credential.path ?? "" }];
    case "agent_cmd":
      return [
        { key: "command", label: "Command", value: credential.command ?? "", code: true },
        ...(credential.timeout_secs ? [{ key: "timeout", label: "Timeout", value: `${credential.timeout_secs}s` }] : []),
      ];
  }
}

function RevealedValues({ secret, state }: { secret: Secret; state: RevealState }) {
  if (state.status === "loading") {
    return (
      <div className="flex items-center gap-2 text-sm text-gray-500 dark:text-gray-400">
        <LoaderCircle className="size-4 animate-spin" /> Decrypting…
      </div>
    );
  }
  if (state.status === "error") {
    return <p role="alert" className="text-sm text-red-700 dark:text-red-400">{state.message}</p>;
  }
  return (
    <dl className="grid gap-2" data-testid={`secret-values-${secret.id}`}>
      {revealedRows(state.data.credential).map((row) => (
        <div
          key={row.key}
          className="grid min-w-0 gap-1 sm:grid-cols-[minmax(8rem,14rem)_1fr] sm:items-start sm:gap-3"
        >
          <dt className="truncate pt-2 font-mono text-xs text-gray-500 dark:text-gray-400" title={row.label}>
            {row.label}
          </dt>
          <dd className="flex min-w-0 items-start gap-1">
            <pre
              className={cn(
                "min-w-0 flex-1 overflow-x-auto rounded-(--radius-component) border px-3 py-2 font-mono text-xs whitespace-pre-wrap break-all",
                "border-gray-200 bg-gray-50 text-gray-900 dark:border-gray-800 dark:bg-gray-950 dark:text-gray-100",
              )}
              data-testid={`secret-value-${secret.id}-${row.key}`}
            >
              {row.value || <span className="text-gray-400 italic dark:text-gray-600">empty</span>}
            </pre>
            <CopyButton value={row.value} label={row.label} data-testid={`copy-secret-${secret.id}-${row.key}`} />
          </dd>
        </div>
      ))}
    </dl>
  );
}

function CredentialFields({ type, initial }: { type: CredentialType; initial?: Credential }) {
  const [rows, setRows] = useState(() => {
    const entries = Object.entries(initial?.values ?? {});
    return (entries.length ? entries : [["", ""]]).map(([key, value], id) => ({ id, key, value }));
  });
  switch (type) {
    case "value":
      return (
        <Field label="Value">
          <Textarea name="value" required spellCheck={false} monospace rows={3} defaultValue={initial?.value} />
        </Field>
      );
    case "map":
      return (
        <div className="grid gap-2">
          <span className="text-sm font-medium text-gray-900 dark:text-gray-100">Variables</span>
          {rows.map((row, index) => (
            <div key={row.id} className="grid grid-cols-[minmax(0,2fr)_minmax(0,3fr)_auto] items-start gap-2">
              <Input
                name="map_key"
                aria-label={`Variable ${index + 1}`}
                placeholder="NAME"
                required
                pattern={envPattern}
                monospace
                defaultValue={row.key}
              />
              <Textarea
                name="map_value"
                aria-label={`Value ${index + 1}`}
                placeholder="value"
                spellCheck={false}
                monospace
                rows={1}
                defaultValue={row.value}
              />
              <Button type="button" variant="ghost" size="icon" title={`Remove variable ${index + 1}`}
                disabled={rows.length === 1} onClick={() => setRows(rows.filter(({ id }) => id !== row.id))}>
                <Trash2 className="size-4" />
              </Button>
            </div>
          ))}
          <div>
            <Button type="button" variant="secondary" size="sm"
              onClick={() => setRows([...rows, { id: Math.max(...rows.map(({ id }) => id)) + 1, key: "", value: "" }])}>
              <Plus className="size-4" /> Add variable
            </Button>
          </div>
        </div>
      );
    case "login_password":
      return (
        <div className="grid gap-3 sm:grid-cols-2">
          <Field label="Login"><Input name="login" required monospace defaultValue={initial?.login} /></Field>
          <Field label="Password">
            <Input name="password" required monospace autoComplete="off" spellCheck={false} defaultValue={initial?.password} />
          </Field>
          <Field label="Login variable">
            <Input name="login_var" placeholder="NAME_LOGIN" pattern={envPattern} monospace defaultValue={initial?.login_var} />
          </Field>
          <Field label="Password variable">
            <Input name="password_var" placeholder="NAME_PASSWORD" pattern={envPattern} monospace defaultValue={initial?.password_var} />
          </Field>
        </div>
      );
    case "agent_env":
      return (
        <Field label="Source variable" hint="Defaults to the credential name.">
          <Input name="from" monospace defaultValue={initial?.from} />
        </Field>
      );
    case "agent_file":
      return <Field label="Path on the agent"><Input name="path" required monospace defaultValue={initial?.path} /></Field>;
    case "agent_cmd":
      return (
        <>
          <Field label="Command on the agent">
            <Textarea name="command" required spellCheck={false} monospace defaultValue={initial?.command} />
          </Field>
          <Field label="Timeout in seconds">
            <Input type="number" name="timeout_secs" min={1} max={300} placeholder="30" defaultValue={initial?.timeout_secs} />
          </Field>
        </>
      );
  }
}

function readCredential(form: FormData, type: CredentialType) {
  const credential: Record<string, unknown> = {
    name: form.get("name"), type, as: form.get("as"), mask: form.has("mask"),
  };
  for (const key of ["value", "login", "password", "from", "path", "command"]) {
    if (form.has(key)) credential[key] = form.get(key);
  }
  for (const key of ["login_var", "password_var"]) {
    if (form.get(key)) credential[key] = form.get(key);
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

async function loadAccess(projectId: string, signal: AbortSignal): Promise<Access> {
  const acls = await secretRequest<MyAcls>("/api/v1/accesscheck/me/acls", { signal });
  if (acls.is_godmode) return { create: true, modify: true, reveal: true };
  const project = acls.projects.find((entry) => entry.id === projectId);
  const grants = (scope: string) =>
    project
      ? [
          project.permission,
          ...project.scoped_grants.filter((grant) => grant.scope === scope || grant.scope === "*").map((grant) => grant.permission),
        ]
      : [];
  const secrets = grants("secrets");
  return {
    create: secrets.some((grant) => grant.can_create),
    modify: secrets.some((grant) => grant.can_modify),
    // Starting a pipeline run hands every secret to its steps; the backend requires the same.
    reveal: grants("pipelines").some((grant) => grant.can_create),
  };
}

interface SecretRowProps {
  secret: Secret;
  access: Access;
  revealed?: RevealState;
  onToggleReveal: () => void;
  onEdit: () => void;
  onDelete: () => void;
}

function SecretRow({ secret, access, revealed, onToggleReveal, onEdit, onDelete }: SecretRowProps) {
  const { icon: Icon, label } = credentialTypes[secret.type];
  const shown = revealed?.status === "shown" ? revealed.data.credential : undefined;
  const variables = variablesOf(secret, shown);
  return (
    <li className="grid gap-3 px-4 py-3" data-testid={`project-secret-${secret.id}`}>
      <div className="flex min-w-0 items-start gap-3">
        <span className="mt-0.5 flex size-9 shrink-0 items-center justify-center rounded-(--radius-component) bg-primary-50 text-primary-700 dark:bg-primary-950/50 dark:text-primary-300">
          <Icon className="size-4" />
        </span>
        <div className="grid min-w-0 flex-1 gap-1">
          <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
            <span className="font-mono text-sm font-semibold break-all text-gray-900 dark:text-gray-100">{secret.id}</span>
            <Tag>{label}</Tag>
            {secret.as === "file" && <Tag tone="primary">File</Tag>}
            {!secret.mask && <Tag tone="amber">Not masked in logs</Tag>}
          </div>
          <div className="flex min-w-0 flex-wrap items-center gap-x-1 font-mono text-xs text-gray-500 dark:text-gray-400">
            {(variables.length ? variables : [secret.name]).map((name, i) => (
              <span key={name} className="break-words">
                {i > 0 && "· "}
                {secret.type === "map" && !shown ? name : `$${name}`}
              </span>
            ))}
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-0.5">
          {access.reveal && (
            <Button
              variant="ghost"
              size="icon"
              title={revealed ? "Hide value" : "Show value"}
              aria-pressed={!!revealed}
              onClick={onToggleReveal}
              data-testid={`reveal-secret-${secret.id}`}
            >
              {revealed ? <EyeOff className="size-4" /> : <Eye className="size-4" />}
            </Button>
          )}
          {access.modify && (
            <>
              <Button variant="ghost" size="icon" title="Edit secret" onClick={onEdit} data-testid={`edit-secret-${secret.id}`}>
                <Pencil className="size-4" />
              </Button>
              <Button variant="ghost" size="icon" title="Delete secret" onClick={onDelete} data-testid={`delete-secret-${secret.id}`}>
                <Trash2 className="size-4 text-red-600 dark:text-red-400" />
              </Button>
            </>
          )}
        </div>
      </div>
      {revealed && (
        <div className="sm:pl-12">
          <RevealedValues secret={secret} state={revealed} />
        </div>
      )}
    </li>
  );
}

export function ProjectSecrets({ projectId }: { projectId: string }) {
  const url = `/api/v1/projects/${encodeURIComponent(projectId)}/secrets`;
  const [items, setItems] = useState<Secret[] | null>(null);
  const [access, setAccess] = useState(noAccess);
  const [loadError, setLoadError] = useState("");
  const [query, setQuery] = useState("");
  const [revealed, setRevealed] = useState<Record<string, RevealState>>({});
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [opening, setOpening] = useState<string | null>(null);
  const [type, setType] = useState<CredentialType>("value");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    const abort = new AbortController();
    Promise.all([
      secretRequest<{ items: Secret[] }>(url, { signal: abort.signal }),
      loadAccess(projectId, abort.signal),
    ]).then(([result, nextAccess]) => {
      if (abort.signal.aborted) return;
      setAccess(nextAccess);
      setItems([...result.items].sort((a, b) => a.id.localeCompare(b.id)));
    }).catch((err: Error) => {
      if (!abort.signal.aborted) setLoadError(err.message);
    });
    return () => abort.abort();
  }, [projectId, url]);

  const visible = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!items || !needle) return items;
    return items.filter((item) =>
      [item.id, item.name, credentialTypes[item.type].label].some((text) => text.toLowerCase().includes(needle)));
  }, [items, query]);

  const reveal = (id: string) =>
    secretRequest<Revealed>(`${url}/${encodeURIComponent(id)}/reveal`, { method: "POST" });

  function toggleReveal(secret: Secret) {
    if (revealed[secret.id]) {
      setRevealed(({ [secret.id]: _, ...rest }) => rest);
      return;
    }
    setRevealed((current) => ({ ...current, [secret.id]: { status: "loading" } }));
    reveal(secret.id).then(
      (data) => setRevealed((current) => current[secret.id] ? { ...current, [secret.id]: { status: "shown", data } } : current),
      (err: Error) => setRevealed((current) =>
        current[secret.id] ? { ...current, [secret.id]: { status: "error", message: err.message } } : current),
    );
  }

  async function openEdit(secret: Secret) {
    setError("");
    setType(secret.type);
    let current: Credential | null = null;
    if (access.reveal) {
      const known = revealed[secret.id];
      if (known?.status === "shown" && known.data.hash_code === secret.hash_code) {
        current = known.data.credential;
      } else {
        setOpening(secret.id);
        current = await reveal(secret.id).then((data) => data.credential, () => null);
        setOpening(null);
      }
    }
    setDialog({ kind: "edit", secret, current });
  }

  function openOther(next: Dialog) {
    setError("");
    setType("value");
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
          hash_code: dialog.kind === "edit" ? dialog.secret.hash_code : undefined,
        };
        const saved = await secretRequest<Secret>(target, {
          method: dialog.kind === "create" ? "POST" : "PUT",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(body),
        });
        setItems((current) => [...(current ?? []).filter((item) => item.id !== saved.id), saved]
          .sort((a, b) => a.id.localeCompare(b.id)));
      }
      if (dialog.kind !== "create") {
        const { id } = dialog.secret;
        setRevealed(({ [id]: _, ...rest }) => rest);
      }
      setDialog(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Unable to save the secret.");
    } finally {
      setBusy(false);
    }
  }

  const initial = dialog?.kind === "edit" && dialog.current?.type === type ? dialog.current : undefined;

  return (
    <section className="grid min-w-0 gap-4" data-testid="project-secrets">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="grid gap-0.5">
          <H3>Project secrets</H3>
          <Paragraph size="sm" variant="muted">
            {items ? `${items.length} ${items.length === 1 ? "secret" : "secrets"}` : "Loading…"}
            {" · delivered to every pipeline step in this project"}
          </Paragraph>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {!!items?.length && items.length > 5 && (
            <div className="relative">
              <Search className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-gray-400 dark:text-gray-500" />
              <Input
                value={query}
                onChange={(event) => setQuery(event.target.value)}
                placeholder="Filter secrets"
                aria-label="Filter secrets"
                className="h-9 w-48 pl-8"
                data-testid="secrets-search"
              />
            </div>
          )}
          {access.create && (
            <Button size="sm" onClick={() => openOther({ kind: "create" })} data-testid="add-project-secret">
              <Plus className="size-4" /> Add secret
            </Button>
          )}
        </div>
      </div>

      <div className="flex items-start gap-2 rounded-(--radius-component) border border-gray-200 bg-gray-50 px-3 py-2 text-xs text-gray-600 dark:border-gray-800 dark:bg-gray-900/60 dark:text-gray-400">
        <Info className="mt-0.5 size-3.5 shrink-0" />
        <span>
          Values are encrypted at rest and passed to every pipeline step as credentials. Anyone who can start a
          pipeline run here can read them, so they can also view them on this page.
        </span>
      </div>

      {loadError && <p role="alert" className="text-sm text-red-700 dark:text-red-400">{loadError}</p>}

      <Card className="overflow-hidden">
        {!items && !loadError && <Paragraph variant="muted" size="sm" className="p-4">Loading secrets…</Paragraph>}
        {items?.length === 0 && (
          <div className="grid justify-items-center gap-2 px-4 py-10 text-center">
            <KeyRound className="size-6 text-gray-300 dark:text-gray-700" />
            <Paragraph variant="muted" size="sm">No project secrets to display.</Paragraph>
          </div>
        )}
        {!!items?.length && visible?.length === 0 && (
          <Paragraph variant="muted" size="sm" className="p-4">No secrets match “{query}”.</Paragraph>
        )}
        {!!visible?.length && (
          <ul className="divide-y divide-gray-200 dark:divide-gray-800">
            {visible.map((item) => (
              <SecretRow
                key={item.id}
                secret={item}
                access={access}
                revealed={revealed[item.id]}
                onToggleReveal={() => toggleReveal(item)}
                onEdit={() => { if (!opening) void openEdit(item); }}
                onDelete={() => openOther({ kind: "delete", secret: item })}
              />
            ))}
          </ul>
        )}
      </Card>

      <Modal.Root open={dialog !== null} onOpenChange={(isOpen) => { if (!isOpen && !busy) setDialog(null); }}>
        {dialog && (
          <Modal.Content>
            <Modal.Header>
              <Modal.Title>
                {dialog.kind === "create" ? "Add secret" : dialog.kind === "edit" ? `Edit ${dialog.secret.id}` : "Delete secret"}
              </Modal.Title>
              <Modal.Description>
                {dialog.kind === "create" ? "Choose how Agent V2 will resolve this credential."
                  : dialog.kind === "edit"
                    ? dialog.current ? "Change any field and save to replace the stored credential."
                      : "The current value is not shown to you. Enter a new credential to replace it."
                  : `Delete ${dialog.secret.id} from this project? Pipelines that use it will lose access.`}
              </Modal.Description>
            </Modal.Header>
            <form onSubmit={submit} className="flex min-h-0 flex-col" data-testid="project-secret-form">
              <div className="grid gap-3 overflow-y-auto p-4">
                {dialog.kind !== "delete" && (
                  <>
                    <div className="grid gap-3 sm:grid-cols-2">
                      {dialog.kind === "create" && (
                        <Field label="Secret ID" hint="Letters, digits, - and _.">
                          <Input name="id" required maxLength={96} pattern={"[A-Za-z0-9_\\-]+"} monospace />
                        </Field>
                      )}
                      <Field label="Credential name" hint="The environment variable pipeline steps read.">
                        <Input
                          name="name"
                          defaultValue={dialog.kind === "edit" ? (dialog.current?.name ?? dialog.secret.name) : ""}
                          required
                          maxLength={128}
                          monospace
                        />
                      </Field>
                    </div>
                    <div className="grid gap-3 sm:grid-cols-2">
                      <Field label="Type" hint={credentialTypes[type].hint}>
                        <Select value={type} onChange={(event) => setType(event.target.value as CredentialType)}>
                          {Object.entries(credentialTypes).map(([id, { label }]) => <option key={id} value={id}>{label}</option>)}
                        </Select>
                      </Field>
                      <Field label="Deliver as">
                        <Select name="as" defaultValue={dialog.kind === "edit" ? dialog.secret.as : "env"}>
                          <option value="env">Environment variable</option>
                          <option value="file">File (the variable holds its path)</option>
                        </Select>
                      </Field>
                    </div>
                    <CredentialFields key={`${type}-${initial ? "filled" : "blank"}`} type={type} initial={initial} />
                    <label className="flex items-center gap-2 text-sm text-gray-900 dark:text-gray-100">
                      <input
                        type="checkbox"
                        name="mask"
                        className="size-4 accent-primary-600"
                        defaultChecked={dialog.kind === "create" || dialog.secret.mask}
                      />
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
    </section>
  );
}
