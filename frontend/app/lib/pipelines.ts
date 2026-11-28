export type Source =
  | { type: "inline"; script: string }
  | { type: "repo"; repository?: string; path: string; branch?: string };

export interface PipelineBrief {
  id: string;
  name: string;
  description?: string;
  source: { type: "inline" } | Extract<Source, { type: "repo" }>;
}

export interface Pipeline extends PipelineBrief {
  source: Source;
  hash_code: string;
  labels: Record<string, string>;
  annotations: Record<string, string>;
}

export interface Entries {
  steps: string[];
  pipelines: Record<string, string[]>;
  commit?: { repository: string; branch: string; sha: string; message: string };
}

export interface RunBrief {
  id: string;
  pipeline: string;
  entry: string;
  branch?: string;
  created_at: string;
  status: "queued" | "running" | "succeeded" | "failed" | "canceled" | "skipped";
  error?: string;
}

export interface PipelineRun extends RunBrief {
  source?: { commit?: string; branch?: string };
  steps: {
    name: string;
    status: RunBrief["status"];
    error?: string;
    calls: {
      command: string;
      capability: string;
      status: RunBrief["status"];
      error?: string;
      exit_code?: number;
    }[];
  }[];
}

export function isActive(status: RunBrief["status"]) {
  return status === "queued" || status === "running";
}

export function pipelinePaths(projectId: string) {
  const project = encodeURIComponent(projectId);
  return { api: `/api/v1/projects/${project}`, page: `/p/${project}/pipelines` };
}

export async function pipelineRequest<T>(url: string, init?: RequestInit): Promise<T> {
  const response = await fetch(url, { credentials: "include", ...init });
  if (!response.ok) {
    const body = await response.json().catch(() => null);
    throw new Error(body?.error?.message || `Request failed (HTTP ${response.status})`);
  }
  return response.status === 204 ? (undefined as T) : response.json();
}

type Grant = { can_create: boolean; can_modify: boolean };
type ProjectGrant = { id: string; permission: Grant; scoped_grants: { scope: string; permission: Grant }[] };

export async function pipelinePermissions(projectId: string, signal: AbortSignal) {
  const acl = await pipelineRequest<{ is_godmode: boolean; projects: ProjectGrant[] }>(
    "/api/v1/accesscheck/me/acls",
    { signal },
  );
  const project = acl.projects.find(({ id }) => id === projectId);
  const grants = project
    ? [
        project.permission,
        ...project.scoped_grants
          .filter(({ scope }) => scope === "pipelines")
          .map(({ permission }) => permission),
      ]
    : [];
  return {
    create: acl.is_godmode || grants.some((grant) => grant.can_create),
    modify: acl.is_godmode || grants.some((grant) => grant.can_modify),
  };
}
