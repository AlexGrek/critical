import type { Route } from "./+types/ticket-board";
import { Link, useLoaderData, useNavigate, useRevalidator } from "react-router";
import { useEffect, useState } from "react";
import {
  Button, Card, CardContent, CardHeader, CardTitle, H1, H2, Input, Paragraph,
  PrincipalChip, ResourcePicker, Select, TicketDescriptionEditor, TicketDescriptionView, YamlEditorDrawer,
} from "~/components";
import { usePrincipals } from "~/lib/usePrincipals";

const columns = [
  ["todo", "To do"],
  ["in_progress", "In progress"],
  ["done", "Done"],
] as const;

const priorities = ["lowest", "low", "medium", "high", "highest"] as const;

type StatusCategory = typeof columns[number][0];
type Priority = typeof priorities[number];
type FieldValue = string | number | boolean | string[];
interface FieldDefinition {
  name: string;
  field_type: "text" | "number" | "boolean" | "date" | "user" | "single_select" | "multi_select";
  required: boolean;
  description?: string;
  options?: string[];
}
interface Workflow {
  name: string;
  statuses: { name: string; category: StatusCategory }[];
  fields?: FieldDefinition[];
}
interface Group {
  id: string;
  name: string;
  ticket_types?: Workflow[];
}
interface Draft {
  title: string;
  description: string | null;
  status: string;
  priority: Priority;
  assignee: string | null;
  fields: Record<string, FieldValue>;
}
interface TicketSummary {
  id: string;
  title: string;
  ticket_group: string;
  ticket_type: string;
  status: string;
  status_category: StatusCategory;
  priority: Priority;
  assignee: string | null;
}
interface Ticket extends TicketSummary, Draft {
  project: string;
  workflow: Workflow;
  hash_code: string;
}
interface GroupAccess {
  can_create: boolean;
  can_modify: boolean;
  can_list: boolean;
  can_notify: boolean;
}

const blankDraft = (workflow: Workflow): Draft => ({
  title: "", description: null, status: workflow.statuses[0]?.name ?? "",
  priority: "medium", assignee: null, fields: {},
});

function projectApi(project: string) {
  return `/api/v1/projects/${encodeURIComponent(project)}`;
}

function accessApi(project: string, kind: string, id: string) {
  return `/api/v1/accesscheck/projects/${encodeURIComponent(project)}/${kind}/${encodeURIComponent(id)}`;
}

async function apiError(response: Response) {
  const body = await response.json().catch(() => null);
  return body?.error?.message ?? `Request failed (HTTP ${response.status})`;
}

async function readJson<T>(url: string, signal?: AbortSignal): Promise<T> {
  const response = await fetch(url, { credentials: "include", signal });
  if (!response.ok) throw new Response(await apiError(response), { status: response.status });
  return response.json();
}

export async function clientLoader({ params, request }: Route.ClientLoaderArgs) {
  const project = params.project_id;
  const root = projectApi(project);
  const ticketId = params.ticket_id;
  if (ticketId) {
    const [ticket, access] = await Promise.all([
      readJson<Ticket>(`${root}/tickets/${encodeURIComponent(ticketId)}`, request.signal),
      readJson<GroupAccess>(accessApi(project, "tickets", ticketId), request.signal),
    ]);
    return { project, ticket, canModify: access.can_modify } as const;
  }

  const [groups, tickets] = await Promise.all([
    readJson<{ items: Group[] }>(`${root}/ticketgroups`, request.signal),
    readJson<{ items: TicketSummary[] }>(`${root}/tickets`, request.signal),
  ]);
  return { project, groups: groups.items, tickets: tickets.items } as const;
}

export const meta = () => [{ title: "Tickets - Critical" }];

function PrincipalField({ value, onChange, allowGroups = false }: {
  value: string | null;
  onChange: (value: string | null) => void;
  allowGroups?: boolean;
}) {
  const principals = usePrincipals(value ? [value] : []);
  const [kind, setKind] = useState("users");
  if (value) {
    return (
      <div className="flex items-center gap-2">
        <PrincipalChip id={value} info={principals[value]} size="sm" />
        <Button type="button" variant="ghost" size="sm" onClick={() => onChange(null)}>Clear</Button>
      </div>
    );
  }
  return (
    <div className="grid gap-2">
      {allowGroups && (
        <Select aria-label="Principal type" value={kind} onChange={(event) => setKind(event.target.value)}>
          <option value="users">Users</option>
          <option value="groups">Groups</option>
          <option value="service_accounts">Service accounts</option>
          <option value="pipeline_accounts">Pipeline accounts</option>
        </Select>
      )}
      <ResourcePicker key={kind} kind={kind} placeholder="Search by username or ID" onSelect={onChange} />
    </div>
  );
}

function CustomField({ definition, value, onChange }: {
  definition: FieldDefinition;
  value: FieldValue | undefined;
  onChange: (value: FieldValue | undefined) => void;
}) {
  const { name, field_type: type, required, options = [] } = definition;
  switch (type) {
    case "user":
      return <PrincipalField allowGroups value={typeof value === "string" ? value : null} onChange={(id) => onChange(id ?? undefined)} />;
    case "boolean":
      return (
        <Select aria-label={name} required={required} value={value === undefined ? "" : String(value)}
          onChange={(event) => onChange(event.target.value === "" ? undefined : event.target.value === "true")}>
          <option value="">Select a value</option>
          <option value="true">Yes</option>
          <option value="false">No</option>
        </Select>
      );
    case "single_select":
      return (
        <Select aria-label={name} required={required} value={typeof value === "string" ? value : ""}
          onChange={(event) => onChange(event.target.value || undefined)}>
          <option value="">Select an option</option>
          {options.map((option) => <option key={option}>{option}</option>)}
        </Select>
      );
    case "multi_select":
      return (
        <Select multiple aria-label={name} required={required} value={Array.isArray(value) ? value : []}
          onChange={(event) => onChange(Array.from(event.target.selectedOptions, (option) => option.value))}>
          {options.map((option) => <option key={option}>{option}</option>)}
        </Select>
      );
    default:
      return (
        <Input
          aria-label={name}
          type={type}
          required={required}
          step={type === "number" ? "any" : undefined}
          value={typeof value === "string" || typeof value === "number" ? value : ""}
          onChange={(event) => {
            const input = event.target.value;
            onChange(input === "" ? undefined : type === "number" ? event.target.valueAsNumber : input);
          }}
        />
      );
  }
}

function TicketForm({ project, workflow, initial, onSave, creating = false }: {
  project: string;
  workflow: Workflow;
  initial: Draft;
  onSave: (draft: Draft) => Promise<void>;
  creating?: boolean;
}) {
  const [draft, setDraft] = useState<Draft>(() => ({
    title: initial.title,
    description: initial.description,
    status: initial.status,
    priority: initial.priority,
    assignee: initial.assignee,
    fields: initial.fields,
  }));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  function changeField(name: string, value: FieldValue | undefined) {
    setDraft((current) => {
      const fields = { ...current.fields, [name]: value };
      if (value === undefined) delete fields[name];
      return { ...current, fields: fields as Draft["fields"] };
    });
  }

  return (
    <form className="grid gap-4" onSubmit={async (event) => {
      event.preventDefault();
      setSaving(true);
      setError("");
      try {
        await onSave(draft);
      } catch (err) {
        setError(err instanceof Error ? err.message : "Could not save ticket");
      } finally {
        setSaving(false);
      }
    }}>
      <label className="grid gap-1 text-sm">
        Title
        <Input data-testid="ticket-title" required value={draft.title} onChange={(event) => setDraft({ ...draft, title: event.target.value })} />
      </label>
      <TicketDescriptionEditor
        project={project}
        rows={5}
        value={draft.description ?? ""}
        onChange={(next) => setDraft((current) => ({ ...current, description: next || null }))}
      />
      <div className="grid gap-4 sm:grid-cols-2">
        <label className="grid gap-1 text-sm">
          Status
          <Select data-testid="ticket-status" required value={draft.status} onChange={(event) => setDraft({ ...draft, status: event.target.value })}>
            {workflow.statuses.map((status) => <option key={status.name}>{status.name}</option>)}
          </Select>
        </label>
        <label className="grid gap-1 text-sm">
          Priority
          <Select value={draft.priority} onChange={(event) => setDraft({ ...draft, priority: event.target.value as Priority })}>
            {priorities.map((priority) => <option key={priority} value={priority}>{priority[0].toUpperCase() + priority.slice(1)}</option>)}
          </Select>
        </label>
        <div className="grid gap-1 text-sm">
          <span>Assignee</span>
          <PrincipalField value={draft.assignee} onChange={(assignee) => setDraft({ ...draft, assignee })} />
        </div>
      </div>
      {(workflow.fields ?? []).map((definition) => (
        <div key={definition.name} className="grid gap-1 text-sm">
          <span>{definition.name}{definition.required && " (required)"}</span>
          {definition.description && <Paragraph variant="muted" size="sm">{definition.description}</Paragraph>}
          <CustomField
            definition={definition}
            value={Object.hasOwn(draft.fields, definition.name) ? draft.fields[definition.name] : undefined}
            onChange={(value) => changeField(definition.name, value)}
          />
        </div>
      ))}
      {error && <Paragraph role="alert" className="text-red-700 dark:text-red-400">{error}</Paragraph>}
      <div>
        <Button type="submit" variant="primary" disabled={saving} data-testid="ticket-save">
          {saving ? "Saving…" : creating ? "Create ticket" : "Save changes"}
        </Button>
      </div>
    </form>
  );
}

async function writeTicket(url: string, method: "POST" | "PUT", body: Record<string, unknown>) {
  const response = await fetch(url, {
    method, credentials: "include", headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  if (!response.ok) throw new Error(await apiError(response));
  return response.json() as Promise<Ticket>;
}

function CreateTicket({ project, groups, defaultGroup }: {
  project: string;
  groups: Group[];
  defaultGroup: string;
}) {
  const [groupId, setGroupId] = useState(defaultGroup || groups[0]?.id || "");
  const [loaded, setLoaded] = useState<{ id: string; types: Workflow[]; canCreate: boolean }>();
  const [typeName, setTypeName] = useState("");
  const [error, setError] = useState("");
  const navigate = useNavigate();

  useEffect(() => {
    if (!groupId) return;
    const controller = new AbortController();
    const root = projectApi(project);
    setError("");
    Promise.all([
      readJson<Group>(`${root}/ticketgroups/${encodeURIComponent(groupId)}`, controller.signal),
      readJson<GroupAccess>(accessApi(project, "ticketgroups", groupId), controller.signal),
    ]).then(([group, access]) => {
      if (controller.signal.aborted) return;
      const types = (group.ticket_types ?? []).filter((type) => type.statuses?.length);
      setLoaded({ id: groupId, types, canCreate: access.can_create });
      setTypeName(types[0]?.name ?? "");
    }).catch(() => {
      if (!controller.signal.aborted) setError("Could not load the ticket group");
    });
    return () => controller.abort();
  }, [groupId, project]);

  const group = loaded?.id === groupId ? loaded : undefined;
  const workflow = group?.types.find((type) => type.name === typeName);
  return (
    <Card data-testid="new-ticket-form">
      <CardHeader><CardTitle>New ticket</CardTitle></CardHeader>
      <CardContent className="grid gap-4">
        <div className="grid gap-4 sm:grid-cols-2">
          <label className="grid gap-1 text-sm">
            Ticket group
            <Select value={groupId} onChange={(event) => setGroupId(event.target.value)}>
              {groups.map((group) => <option key={group.id} value={group.id}>{group.name}</option>)}
            </Select>
          </label>
          {group?.canCreate && group.types.length > 0 && (
            <label className="grid gap-1 text-sm">
              Ticket type
              <Select value={typeName} onChange={(event) => setTypeName(event.target.value)}>
                {group.types.map((type) => <option key={type.name}>{type.name}</option>)}
              </Select>
            </label>
          )}
        </div>
        {error && <Paragraph role="alert">{error}</Paragraph>}
        {!group && !error && <Paragraph variant="muted">Loading ticket types…</Paragraph>}
        {group && !group.canCreate && <Paragraph variant="muted">You need create access in this group.</Paragraph>}
        {group?.canCreate && !workflow && <Paragraph variant="muted">Add a ticket type in group settings first.</Paragraph>}
        {group?.canCreate && workflow && (
          <TicketForm key={`${groupId}:${typeName}`} project={project} workflow={workflow} initial={blankDraft(workflow)} creating onSave={async (draft) => {
            const ticket = await writeTicket(`${projectApi(project)}/tickets`, "POST", {
              ...draft, ticket_group: groupId, ticket_type: typeName,
            });
            navigate(`/p/${project}/tickets/${ticket.id}`);
          }} />
        )}
      </CardContent>
    </Card>
  );
}

function TicketDetail({ ticket, canModify }: { ticket: Ticket; canModify: boolean }) {
  const [error, setError] = useState("");
  const [saved, setSaved] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const navigate = useNavigate();
  const revalidator = useRevalidator();
  const url = `${projectApi(ticket.project)}/tickets/${encodeURIComponent(ticket.id)}`;
  const principals = usePrincipals([
    ...(ticket.assignee ? [ticket.assignee] : []),
    ...(ticket.workflow.fields ?? []).filter((field) => field.field_type === "user")
      .flatMap((field) => typeof ticket.fields[field.name] === "string" ? [ticket.fields[field.name] as string] : []),
  ]);
  const save = async (body: Record<string, unknown>) => {
    await writeTicket(url, "PUT", { ...body, hash_code: ticket.hash_code });
    setSaved(true);
    await revalidator.revalidate();
  };
  const yaml = { ...ticket, kind: "ticket" };
  return (
    <Card>
      <CardHeader>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <Paragraph variant="muted" size="sm">{ticket.id} · {ticket.ticket_type}</Paragraph>
            <CardTitle>{ticket.title}</CardTitle>
          </div>
          <YamlEditorDrawer
            value={yaml}
            readOnlyFields={["state", "hash_code", "deletion", "workflow", "status_category"]}
            onSave={canModify ? save : undefined}
            triggerLabel={canModify ? "Edit YAML" : "View YAML"}
            drawerTitle={`${ticket.id} YAML`}
          />
        </div>
      </CardHeader>
      <CardContent className="grid gap-4">
        {canModify ? (
          <TicketForm key={ticket.hash_code} project={ticket.project} workflow={ticket.workflow} initial={ticket} onSave={(draft) => save({ ...draft })} />
        ) : (
          <>
            {ticket.description && <TicketDescriptionView value={ticket.description} />}
            <dl className="grid gap-3 sm:grid-cols-2">
              <div><dt className="font-medium">Status</dt><dd>{ticket.status}</dd></div>
              <div><dt className="font-medium">Priority</dt><dd className="capitalize">{ticket.priority}</dd></div>
              <div>
                <dt className="font-medium">Assignee</dt>
                <dd>{ticket.assignee ? <PrincipalChip id={ticket.assignee} info={principals[ticket.assignee]} size="sm" /> : "Unassigned"}</dd>
              </div>
              {(ticket.workflow.fields ?? []).map((field) => {
                const value = ticket.fields[field.name];
                return (
                  <div key={field.name}>
                    <dt className="font-medium">{field.name}</dt>
                    <dd>{field.field_type === "user" && typeof value === "string"
                      ? <PrincipalChip id={value} info={principals[value]} size="sm" />
                      : Array.isArray(value) ? value.join(", ") : value === undefined ? "—" : String(value)}</dd>
                  </div>
                );
              })}
            </dl>
          </>
        )}
        {saved && <Paragraph role="status" size="sm">Ticket saved.</Paragraph>}
        {error && <Paragraph role="alert" className="text-red-700 dark:text-red-400">{error}</Paragraph>}
        {canModify && (
          <div className="flex flex-wrap gap-2">
            {confirmDelete ? (
              <>
                <Button variant="destructive" disabled={deleting} data-testid="confirm-ticket-delete" onClick={async () => {
                  setDeleting(true);
                  setError("");
                  try {
                    const response = await fetch(url, { method: "DELETE", credentials: "include" });
                    if (!response.ok) throw new Error(await apiError(response));
                    navigate(`/p/${ticket.project}/tickets`);
                  } catch (err) {
                    setError(err instanceof Error ? err.message : "Could not delete ticket");
                  } finally {
                    setDeleting(false);
                  }
                }}>Confirm delete</Button>
                <Button variant="secondary" disabled={deleting} onClick={() => setConfirmDelete(false)}>Cancel</Button>
              </>
            ) : <Button variant="ghost" onClick={() => setConfirmDelete(true)}>Delete ticket</Button>}
          </div>
        )}
      </CardContent>
    </Card>
  );
}

function Board({ project, groups, tickets }: { project: string; groups: Group[]; tickets: TicketSummary[] }) {
  const [group, setGroup] = useState("");
  const [search, setSearch] = useState("");
  const [creating, setCreating] = useState(false);
  const [view, setView] = useState<"board" | "list">("board");
  const root = `/p/${project}/tickets`;
  const query = search.trim().toLowerCase();
  const visible = tickets.filter((ticket) => (!group || ticket.ticket_group === group) &&
    (!query || `${ticket.id} ${ticket.title}`.toLowerCase().includes(query)));
  const principals = usePrincipals([...new Set(visible.flatMap((ticket) => ticket.assignee ? [ticket.assignee] : []))]);

  const ticketCard = (ticket: TicketSummary) => (
    <li key={ticket.id} className="grid gap-1 rounded-(--radius-component) border border-gray-200 bg-white p-3 dark:border-gray-700 dark:bg-gray-900">
      <Link to={`${root}/${ticket.id}`} className="font-medium hover:underline" data-testid={`ticket-link-${ticket.id}`}>
        <span className="mr-2 font-mono text-xs text-gray-600 dark:text-gray-400">{ticket.id}</span>
        {ticket.title}
      </Link>
      <div className="flex flex-wrap items-center gap-x-2 text-xs text-gray-600 dark:text-gray-400">
        <span>{ticket.ticket_type}</span><span>{ticket.status}</span><span className="capitalize">{ticket.priority}</span>
        {ticket.assignee && <PrincipalChip id={ticket.assignee} info={principals[ticket.assignee]} size="xs" />}
      </div>
    </li>
  );

  return (
    <>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <H1>Tickets</H1>
        <div className="flex flex-wrap items-center gap-3">
          <Link to={`${root}/groups`} className="text-sm underline">Ticket groups</Link>
          {groups.length > 0 && <Button variant="primary" data-testid="new-ticket" onClick={() => setCreating(!creating)}>{creating ? "Cancel" : "New ticket"}</Button>}
        </div>
      </div>
      {creating && groups.length > 0 && <CreateTicket project={project} groups={groups} defaultGroup={group} />}
      <div className="grid gap-3 sm:grid-cols-[1fr_1fr_auto]">
        <Input aria-label="Search tickets" placeholder="Search by key or title" value={search} onChange={(event) => setSearch(event.target.value)} />
        <Select aria-label="Filter by ticket group" value={group} onChange={(event) => setGroup(event.target.value)}>
          <option value="">All accessible groups</option>
          {groups.map((group) => <option key={group.id} value={group.id}>{group.name}</option>)}
        </Select>
        <div className="flex gap-2">
          <Button variant={view === "board" ? "primary" : "secondary"} aria-pressed={view === "board"} onClick={() => setView("board")}>Board</Button>
          <Button variant={view === "list" ? "primary" : "secondary"} aria-pressed={view === "list"} onClick={() => setView("list")}>List</Button>
        </div>
      </div>
      {view === "board" ? (
        <div className="grid gap-4 md:grid-cols-3">
          {columns.map(([category, label]) => {
            const items = visible.filter((ticket) => ticket.status_category === category);
            return (
              <Card key={category} data-testid={`board-${category}`}>
                <CardHeader><H2>{label} <span className="text-sm font-normal">{items.length}</span></H2></CardHeader>
                <CardContent><ul className="grid gap-2">{items.map(ticketCard)}</ul></CardContent>
              </Card>
            );
          })}
        </div>
      ) : <ul className="grid gap-2">{visible.map(ticketCard)}</ul>}
      {visible.length === 0 && <Paragraph variant="muted">{query || group ? "No matching tickets." : "No tickets to show."}</Paragraph>}
    </>
  );
}

export default function TicketBoard() {
  const data = useLoaderData<typeof clientLoader>();
  return (
    <main className="mx-auto grid w-full max-w-7xl gap-5 px-4 py-8">
      <nav aria-label="Breadcrumb" className="flex gap-2 text-sm">
        <Link to="/projects" className="underline">Projects</Link>
        <span>/</span>
        <Link to={`/p/${data.project}`} className="underline">{data.project}</Link>
        {data.ticket && <><span>/</span><Link to={`/p/${data.project}/tickets`} className="underline">Tickets</Link></>}
      </nav>
      {data.ticket
        ? <TicketDetail key={data.ticket.id} ticket={data.ticket} canModify={data.canModify} />
        : <Board key={data.project} project={data.project} groups={data.groups} tickets={data.tickets} />}
    </main>
  );
}

export function ErrorBoundary({ error, params }: Route.ErrorBoundaryProps) {
  return (
    <main className="mx-auto grid max-w-3xl gap-4 px-4 py-8">
      <H1>Ticket unavailable</H1>
      <Paragraph>{error instanceof Error ? error.message : "Check the ticket key and your group access."}</Paragraph>
      <Link to={`/p/${params.project_id}/tickets`} className="underline">Back to tickets</Link>
    </main>
  );
}
