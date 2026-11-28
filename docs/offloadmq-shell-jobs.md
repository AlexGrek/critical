# Running pipeline steps on OffloadMQ shell agents

This document explains how to run a shell command on a remote machine through
[OffloadMQ](https://offloadmq.alexgr.space), how to send files to it and get files back, and
how to hand it credentials. It is the execution backend contract for the Critical pipeline
engine: **one pipeline step = one OffloadMQ `shell.*` task**.

The canonical contract lives in the OffloadMQ repo at `docs/shell-api.md`. This file is a
self-contained guide plus examples. If the two disagree, `shell-api.md` wins.

- [Mental model](#mental-model)
- [Authentication and endpoints](#authentication-and-endpoints)
- [Choosing where a step runs](#choosing-where-a-step-runs)
- [Submitting a step](#submitting-a-step)
- [Following a step: poll, watch, cancel](#following-a-step-poll-watch-cancel)
- [Result shape](#result-shape)
- [Workspace, env and substitutions](#workspace-env-and-substitutions)
- [Files in](#files-in)
- [Files out (artifacts)](#files-out-artifacts)
- [Credentials](#credentials)
- [End-to-end examples](#end-to-end-examples)
- [Mapping to a pipeline engine](#mapping-to-a-pipeline-engine)
- [Pitfalls](#pitfalls)

---

## Mental model

```
Critical (client)                OffloadMQ server                 Agent host (runner)
──────────────────               ────────────────                 ───────────────────
create input bucket ───────────▶ storage
upload files        ───────────▶ storage
create output bucket ──────────▶ storage
POST /api/task/submit ─────────▶ queue (shell.bash) ── push ────▶ create workspace
                                                                  download inputs into it
                                                                  resolve env + credentials
                                                                  run command (live log ▶ server)
                                                                  upload artifacts ▶ output bucket
poll / watch  ◀──────────────── status, log, output ◀──────────── resolve (exit code, stdout…)
GET file      ◀──────────────── storage
```

- **Server.** OffloadMQ is a generic queue. It stores the task, routes it to an agent that
  advertises the capability, and stores the live log and the final output.
- **Agent.** A machine running `omq serve` (Linux, macOS or Windows). It executes the
  command and talks to the server over WebSocket. Agents connect outbound, so a runner
  behind NAT works.
- **Capabilities.** Every `shell.*` capability is **sensitive**. The agent's operator has to
  opt in to each one explicitly. An agent that hasn't opted in never receives the task.

## Authentication and endpoints

Clients use a **client API key**. Task endpoints take it in the JSON body as `apiKey`.
Storage endpoints take it in the `X-API-Key` header.

| Purpose | Request |
|---|---|
| Submit a task (async) | `POST /api/task/submit` |
| Submit and wait (≤ ~60 s jobs only) | `POST /api/task/submit_blocking` with `"urgent": true` |
| Poll one task | `POST /api/task/poll/{cap}/{id}` with body `{"apiKey": …}` |
| Watch many tasks (push) | `GET /api/task/watch` (WebSocket) |
| Cancel | `POST /api/task/cancel/{cap}/{id}` with body `{"apiKey": …}` |
| Online capabilities | `POST /api/capabilities/online` and `/api/capabilities/list/online_ext` |
| Create a bucket | `POST /api/storage/bucket/create[?rm_after_task=true]` |
| Upload a file | `POST /api/storage/bucket/{bucket_uid}/upload` (multipart field `file`) |
| List a bucket | `GET /api/storage/bucket/{bucket_uid}/stat` |
| Download a file | `GET /api/storage/bucket/{bucket_uid}/file/{file_uid}` |
| Delete a bucket | `DELETE /api/storage/bucket/{bucket_uid}` |

In `{cap}`, percent-encode `/` and `:`. A `shell.bash` cap needs no encoding.

The key must be allowed to use the capability. Keys are configured server-side with
capability lists or wildcards.

## Choosing where a step runs

| Capability | Interpreter | Available on |
|---|---|---|
| `shell.bash` | bash | Linux, macOS, Windows (Git Bash) |
| `shell.zsh` | zsh | macOS (and Linux if installed) |
| `shell.posix` | `/bin/sh` | Linux, macOS |
| `shell.pwsh` | PowerShell 7 | anywhere pwsh is installed |
| `shell.cmd` | cmd.exe | Windows |
| `shell.any` | the agent's default shell | everywhere (`$OMQ_SHELL` tells the script which shell is running) |

There are two ways to pick a runner:

1. **Any agent with the capability.** Submit `shell.bash` and the first free agent that
   advertises it takes the task. `POST /api/capabilities/list/online_ext` shows what is
   online, including OS/arch attributes such as `shell.bash[os:linux;arch:x86_64]`.
   Submit the **base** capability (`shell.bash`) and never the bracketed string.
2. **A specific agent.** Set `payload.runner` to the agent's UID, and only that agent will
   take the task. Agent UIDs come from the management API (`GET /management/agents/list`)
   or the management UI. Use this for build boxes with docker, kubectl or warm caches.

A pinned task waits until its agent is online and free. If you need a pickup deadline, set
`maxWaitSecs` on the task.

## Submitting a step

```http
POST /api/task/submit
Content-Type: application/json

{
  "apiKey": "<client key>",
  "capability": "shell.bash",
  "urgent": false,
  "runtimeSecs": 1800,
  "file_bucket": ["<input bucket uid>"],
  "output_bucket": "<output bucket uid>",
  "fetchFiles": [],
  "artifacts": [],
  "payload": {
    "command": "make test\n./package.sh",
    "strict": true,
    "workspace": "ci/${env:PROJECT}/${rand}",
    "cleanup": "auto",
    "env": {"PROJECT": "critical", "PATH": "${env:PATH}:/opt/tools/bin"},
    "inherit_env": true,
    "credentials": [{"name": "DEPLOY_TOKEN", "type": "value", "value": "s3cr3t"}],
    "artifacts": ["dist/**", "reports/*.xml"],
    "artifacts_when": "on_success",
    "runner": "01M8FA5JP53HTEEPP49ZK827G8"
  }
}
```

The response is `201`, with `{"id": {"cap": "shell.bash", "id": "01M8…"}, "status": "pending", …}`.
Keep `id.cap` and `id.id`.

### Task-level fields (OffloadMQ envelope)

| Field | Meaning for a shell step |
|---|---|
| `capability` | `shell.bash`, `shell.posix`, … |
| `urgent` | `false` for pipeline steps. Urgent tasks live only in memory with a 60 s pickup TTL. |
| `runtimeSecs` | **Step timeout.** The agent kills the whole process tree when it expires. Defaults to `timeoutSecs`, else 600 s. |
| `timeoutSecs` | Wall-clock deadline from **creation**, covering queue wait plus execution. Enforced by the server. |
| `maxWaitSecs` | Fail the task if no agent picks it up within this window. |
| `priority` | `0` low, `1` regular (default), `2` high, `3` critical. Within one priority, FIFO. |
| `file_bucket` | Input buckets. Their files are downloaded **into the workspace** before the command runs. |
| `fetchFiles` | Files fetched over HTTP/git and downloaded into the workspace too (see OffloadMQ `docs/tasks-api.md`). Send `[]` when unused. |
| `output_bucket` | Where artifacts go. Required when `payload.artifacts` is non-empty. |
| `artifacts` (top level) | Unused by shell steps (they use `payload.artifacts`). Send `[]`. |

### `payload` fields (the shell job)

| Field | Default | Meaning |
|---|---|---|
| `command` | — | **Required.** One line runs through the chosen shell (`sh -c` style, `pwsh -Command`; cmd.exe always uses a `.cmd` file). Multi-line text is written to a script file (outside the workspace) and executed. |
| `strict` | `false` | Prepends `set -euo pipefail` (bash/zsh), `set -eu` (posix), or `$ErrorActionPreference='Stop'` (PowerShell). **Use `true` for pipeline steps.** |
| `workspace` | fresh temp dir | Working directory. Supports substitutions, see [below](#workspace-env-and-substitutions). |
| `cleanup` | `auto` | `auto` / `always` / `on_success` / `never` |
| `env` | `{}` | Ordered `NAME: value` map. Values support substitutions. `null` unsets a variable. |
| `inherit_env` | `true` | `false` starts from a minimal env (PATH, HOME, USER, LANG, TMPDIR). |
| `credentials` | `[]` | See [Credentials](#credentials). |
| `artifacts` | `[]` | Globs relative to the workspace, uploaded to `output_bucket`. |
| `artifacts_when` | `on_success` | `always` also uploads after a failure (test reports!). |
| `runner` | — | Pin to one agent UID. |

A bare string payload (`"payload": "echo hi"`) is accepted as `{"command": "echo hi"}`.

## Following a step: poll, watch, cancel

### Poll

```http
POST /api/task/poll/shell.bash/01M8…
{"apiKey": "<client key>"}
```

```json
{
  "id": {"cap": "shell.bash", "id": "01M8…"},
  "status": "running",
  "stage": "running",
  "log": "$ make test\n[bash in /home/alex/.offload-agent/shell-workspaces/ci/critical/3fa1c2d4e5b6]\nok 12 tests\n[stderr] warning: unused import\n",
  "output": null
}
```

- **`status`:** `pending` → `queued` → `assigned` → `running` → `completed` | `failed`. A
  cancelled running task ends as `cancelRequested` with its partial output. A cancelled
  queued task ends as `canceled`. If the agent never acknowledges a cancel, the server marks
  the task `failed` after a 120 s grace period.
- **`log`:** the live, **append-only**, masked log. The first lines are the command echo and
  the workspace path. stderr lines are prefixed with `[stderr] `, and the log is capped at
  1 MiB. Stream it to the UI by remembering how much you've already shown (`log[shown:]`).
- **`output`:** the [result](#result-shape), set once the task is terminal.

Poll every 1–2 s. For many concurrent steps use the **watch WebSocket** (`GET /api/task/watch`).
It pushes only diffs and sends log content as deltas. See OffloadMQ `docs/tasks-api.md#watch-tasks-websocket`.

### Cancel

`POST /api/task/cancel/shell.bash/01M8…` with `{"apiKey": …}`. A queued task is removed. A
running task has its **whole process tree killed** (a Unix process group, or a Windows job
object, so `docker build` children die too). The task then resolves with whatever output it
had.

## Result shape

`output` from poll (or `result` from `submit_blocking`):

```json
{
  "exit_code": 0,
  "stdout": "…last 256 KiB…",
  "stderr": "…last 256 KiB…",
  "stdout_truncated": false,
  "stderr_truncated": false,
  "shell": "bash",
  "shell_path": "/usr/bin/bash",
  "workspace": "/home/alex/.offload-agent/shell-workspaces/ci/critical/3fa1c2d4e5b6",
  "duration_ms": 51234,
  "artifacts": [
    {"path": "dist/app.tgz", "file_uid": "a1b2…", "bucket_uid": "5f0e…",
     "size": 1048576, "sha256": "e3b0…", "content_type": "application/gzip"}
  ],
  "artifacts_missing": ["reports/*.xml"],
  "timed_out": false
}
```

- **Non-zero exit:** `exit_code != 0` → `status: "failed"`. The output is still present, and
  `output.error` carries the stderr tail.
- **Missing globs:** patterns that matched nothing are listed in `artifacts_missing`. This
  is not an error, so decide in the engine whether it should fail the step.
- **Skipped artifacts:** `artifacts_skipped: true` means the step failed and
  `artifacts_when` was `on_success`.
- **Timeout:** `timed_out: true` when `runtimeSecs` killed the step.
- **Masking:** every secret value has already been replaced by `[MASKED]` in `log`,
  `stdout`, `stderr` and `error`.

## Workspace, env and substitutions

Evaluation order on the agent:

1. **env:** start from the agent's environment (or the minimal one), then apply `env` in
   order. A later key may reference an earlier one.
2. **workspace:** resolve the `workspace` string against that env and create the directory.
3. **inputs:** download `file_bucket` files into the workspace.
4. **credentials:** resolve them. They are **not** available to workspace substitution, so
   a secret never lands in a path.
5. **built-ins:** add `OMQ_TASK_ID`, `OMQ_CAPABILITY`, `OMQ_SHELL`, `OMQ_WORKSPACE` and
   `OMQ_ARTIFACTS_DIR`.
6. **run:** run the command, then upload artifacts, then clean up.

Substitution tokens (in `env` values and `workspace`):

| Token | Value |
|---|---|
| `${rand}` | 12 hex chars, **the same value everywhere within one task** |
| `${rand:N}` | the first N chars of it |
| `${task_id}` | the OffloadMQ task id |
| `${date}` / `${ts}` | UTC `YYYYMMDD` / unix seconds at task start |
| `${home}` / `${tmp}` | the agent user's home / the temp dir |
| `${env:NAME}` or `${NAME}` | env var. **Fails the task if unset.** |
| `${env:NAME:-default}` | with fallback |
| `$${` | a literal `${` |

Workspace rules:

| `workspace` | Location | Deleted after the step (`cleanup: auto`)? |
|---|---|---|
| omitted | fresh per-task dir | yes |
| `ci/${rand}` (relative, contains `${rand}`) | `~/.offload-agent/shell-workspaces/ci/<rand>` | yes |
| `cache/critical` (relative, stable) | `~/.offload-agent/shell-workspaces/cache/critical` | **no**: a persistent dir you can reuse for warm caches |
| `/abs/path` or `~/x` | as given (the agent may restrict this to its root) | only if this task created it |

A directory that existed before the task is **never** deleted, whatever the `cleanup` value.

Use a stable workspace when consecutive steps must share files on the **same pinned
agent**. Otherwise pass files between steps through buckets (below).

## Files in

1. Create a bucket. `?rm_after_task=true` makes the server delete it once the task that
   used it finishes.
2. Upload each file (multipart field `file`). The original filename is kept.
3. Pass its UID in `file_bucket`. Before the command starts, each file appears at its
   filename relative to the workspace (a name with `/` creates subdirectories). An existing
   file at that path is overwritten.

```bash
S=https://offloadmq.alexgr.space; K=$OMQ_CLIENT_KEY
IN=$(curl -sf -X POST "$S/api/storage/bucket/create?rm_after_task=true" \
       -H "X-API-Key: $K" -H 'Content-Type: application/json' -d '{}' | jq -r .bucket_uid)
curl -sf -X POST "$S/api/storage/bucket/$IN/upload" -H "X-API-Key: $K" -F "file=@source.tar.gz"
curl -sf -X POST "$S/api/storage/bucket/$IN/upload" -H "X-API-Key: $K" -F "file=@config.yaml"
# → task with "file_bucket": ["'$IN'"]; command can do: tar xzf source.tar.gz
```

Limits (per client key, server defaults): 256 buckets, 1 GiB per bucket, 24 h bucket TTL.
For large inputs such as a git repo, prefer letting the step `git clone` itself.

## Files out (artifacts)

1. Create an output bucket **without** `rm_after_task`, because you download from it after
   the task ends.
2. Pass it as `output_bucket` and list globs in `payload.artifacts`.
3. Read `output.artifacts[]` and download each file by `bucket_uid` and `file_uid`.
4. Delete the bucket when you're done (or let the 24 h TTL do it).

Glob rules:
- Paths are relative to the workspace, and `**` recurses.
- A matching **directory** uploads every file under it (`"dist"` ≡ `"dist/**"`).
- Anything resolving outside the workspace, such as a symlink escape, is skipped.
- At most 256 files per step.
- The bucket filename is the workspace-relative path (`dist/app.tgz`), and `path` in the
  result carries it too.

```bash
OUT=$(curl -sf -X POST "$S/api/storage/bucket/create" -H "X-API-Key: $K" \
        -H 'Content-Type: application/json' -d '{}' | jq -r .bucket_uid)
# … submit with "output_bucket": "$OUT", "payload": {"artifacts": ["dist/**"], …}
# after completion:
jq -c '.output.artifacts[]' poll.json | while read -r a; do
  p=$(jq -r .path <<<"$a"); mkdir -p "out/$(dirname "$p")"
  curl -sf "$S/api/storage/bucket/$(jq -r .bucket_uid <<<"$a")/file/$(jq -r .file_uid <<<"$a")" \
       -H "X-API-Key: $K" -o "out/$p"
  echo "$(jq -r .sha256 <<<"$a")  out/$p" | sha256sum -c -
done
curl -sf -X DELETE "$S/api/storage/bucket/$OUT" -H "X-API-Key: $K"
```

To chain steps, a later step can take an earlier step's output bucket as its
`file_bucket`. Each file lands at its bucket filename relative to the workspace, so
`dist/app.tgz` comes back as `dist/app.tgz` (subdirectories are created). Names that would
escape the workspace are rejected.

## Credentials

Each entry is:

```json
{"name": "VAR", "type": "<type>", "as": "env" | "file", "mask": true, …type fields}
```

- **`as: "env"`** (default): the variable holds the value.
- **`as: "file"`**: the value is written to a `0600` file in a per-task scratch dir outside
  the workspace, and the variable holds the **path**, like GitLab "file variables". The
  file is always deleted afterwards. Use this for kubeconfigs, CA certs, SSH keys and JSON
  service-account keys.
- **`mask`** (default `true`): the value (and every line of a multi-line value, ≥ 4 chars) is
  replaced by `[MASKED]` in log, stdout, stderr and errors. Set `false` only for
  non-secret material such as a CA certificate.
- **Errors:** any resolution error (missing env var, unreadable file, failing command) fails
  the step **before** the command runs. The error names the credential but never its value.

### Inline types: the value comes from the client (Critical)

> ⚠ Inline values travel in the task payload. OffloadMQ stores the payload **as is**:
> regular tasks are kept for 7 days, then archived for another 30, and they are visible in
> the management task list. There is no delete API. Send **short-lived** tokens (minutes
> to hours), or values you are willing to rotate. To keep a secret entirely off the
> server, use the `agent_*` types.

**`value`**: one secret.
```json
{"name": "NPM_TOKEN", "type": "value", "value": "npm_abc123"}
```
```bash
echo "//registry.npmjs.org/:_authToken=$NPM_TOKEN" > .npmrc
```

**`value` + `as: file`**: a kubeconfig or certificate.
```json
{"name": "K8S_CA", "type": "value", "value": "-----BEGIN CERTIFICATE-----\n…", "as": "file", "mask": false}
```
```bash
kubectl config set-cluster c --server="$K8S_SERVER" --certificate-authority="$K8S_CA" --embed-certs
```

**`login_password`**: exposes `NAME_LOGIN` and `NAME_PASSWORD`. Override them with
`login_var` / `password_var`.
```json
{"name": "DOCKERHUB", "type": "login_password", "login": "grekodocker", "password": "dckr_pat_…"}
```
```bash
printf '%s' "$DOCKERHUB_PASSWORD" | docker login -u "$DOCKERHUB_LOGIN" --password-stdin
```

**`map`**: several variables in one entry. `name` is only a label.
```json
{"name": "aws", "type": "map", "values": {
  "AWS_ACCESS_KEY_ID": "AKIA…", "AWS_SECRET_ACCESS_KEY": "…", "AWS_DEFAULT_REGION": "eu-central-1"}}
```

### Agent-side types: the value never leaves the runner

These are resolved **on the agent host**. Only the reference (env var name, path, command)
is in the payload.

**`agent_env`**: copy from the agent's own environment (`from` defaults to `name`).
```json
{"name": "GITHUB_TOKEN", "type": "agent_env", "from": "CI_GITHUB_TOKEN"}
```

**`agent_file`**: read a file on the agent (`~` expanded, ≤ 1 MiB, trailing newline
stripped).
```json
{"name": "KUBECONFIG", "type": "agent_file", "path": "~/.kube/local-builder.yaml", "as": "file"}
```
With `as: "file"`, `KUBECONFIG` points to a private per-task copy, so `kubectl` works as is.

**`agent_cmd`**: stdout of a command run on the agent, with the step's env and shell.
`timeout_secs` defaults to 30, max 300.
```json
{"name": "K8S_TOKEN", "type": "agent_cmd", "command": "kubectl create token local-builder -n default --duration=1h"}
{"name": "VAULT_DB", "type": "agent_cmd", "command": "vault kv get -field=password secret/db", "timeout_secs": 10}
```
This is the best option for minting **short-lived** credentials at step start, using a
long-lived identity that only the runner holds.

Use inline types when Critical owns the secret. Use agent types when the runner owns it.
A step may mix both.

## End-to-end examples

### Minimal: blocking hello (curl)

```bash
curl -sf -X POST "$S/api/task/submit_blocking" -H 'Content-Type: application/json' -d '{
  "apiKey": "'$K'", "capability": "shell.posix", "urgent": true,
  "payload": {"command": "uname -a; echo $OMQ_WORKSPACE"}
}' | jq '.result | {exit_code, stdout}'
```

`submit_blocking` returns the result under **`result`**, not `output`, and only suits
steps that finish within about a minute. Use `submit` + poll for anything real.

### Python step runner (submit → stream log → artifacts)

```python
import json, sys, time, pathlib, requests

S, K = "https://offloadmq.alexgr.space", "<client key>"
H = {"X-API-Key": K}

def bucket(rm_after_task=False):
    q = "?rm_after_task=true" if rm_after_task else ""
    return requests.post(f"{S}/api/storage/bucket/create{q}", headers=H, json={}).json()["bucket_uid"]

def run_step(command, *, inputs=(), artifacts=(), credentials=(), env=None,
             runner=None, cap="shell.bash", timeout=1800, workspace="ci/${rand}"):
    body = {"apiKey": K, "capability": cap, "urgent": False, "runtimeSecs": timeout,
            "fetchFiles": [], "artifacts": [],
            "payload": {"command": command, "strict": True, "workspace": workspace,
                        "env": env or {}, "credentials": list(credentials),
                        "artifacts": list(artifacts), "artifacts_when": "always"}}
    if runner:
        body["payload"]["runner"] = runner
    if inputs:
        b = bucket(rm_after_task=True)
        for f in inputs:
            with open(f, "rb") as fh:
                requests.post(f"{S}/api/storage/bucket/{b}/upload", headers=H,
                              files={"file": (pathlib.Path(f).name, fh)}).raise_for_status()
        body["file_bucket"] = [b]
    out_bucket = bucket() if artifacts else None
    if out_bucket:
        body["output_bucket"] = out_bucket

    tid = requests.post(f"{S}/api/task/submit", json=body).json()["id"]
    shown = 0
    while True:
        p = requests.post(f"{S}/api/task/poll/{tid['cap']}/{tid['id']}", json={"apiKey": K}).json()
        log = p.get("log") or ""
        sys.stdout.write(log[shown:]); shown = len(log)
        # a cancelled running task stays "cancelRequested" until the agent reports partial output
        if p["status"] in ("completed", "failed", "canceled") or \
                (p["status"] == "cancelRequested" and p.get("output") is not None):
            break
        time.sleep(2)

    out = p.get("output") or {}
    for a in out.get("artifacts", []):
        dst = pathlib.Path("artifacts") / a["path"]
        dst.parent.mkdir(parents=True, exist_ok=True)
        r = requests.get(f"{S}/api/storage/bucket/{a['bucket_uid']}/file/{a['file_uid']}", headers=H)
        dst.write_bytes(r.content)
    if out_bucket:
        requests.delete(f"{S}/api/storage/bucket/{out_bucket}", headers=H)
    return p["status"], out

status, out = run_step(
    "cargo test --workspace 2>&1 | tee test.log\nmkdir -p dist && cargo build --release && cp target/release/axum-api dist/",
    inputs=["src.tar.gz"], artifacts=["dist/**", "test.log"],
)
print(status, out.get("exit_code"), [a["path"] for a in out.get("artifacts", [])])
```

### Real deploy: build images, push, helm upgrade

This is how `critical` itself was built and deployed to `critical-dev` from a Linux build
agent. The agent has docker+buildx, helm and kubectl, but holds no cluster or registry
credentials. Critical passes a 2-hour SA token plus the cluster CA, and a Docker Hub login.

```json
{
  "apiKey": "<client key>", "capability": "shell.bash", "urgent": false, "runtimeSecs": 3600,
  "payload": {
    "runner": "01M8FA5JP53HTEEPP49ZK827G8",
    "strict": true,
    "workspace": "ci/critical-${rand}",
    "env": {"K8S_SERVER": "https://188.245.76.190:6443", "DH_LOGIN": "grekodocker"},
    "credentials": [
      {"name": "K8S_TOKEN",   "type": "value", "value": "<kubectl create token … --duration=2h>"},
      {"name": "K8S_CA",      "type": "value", "value": "<cluster CA PEM>", "as": "file", "mask": false},
      {"name": "DH_PASSWORD", "type": "value", "value": "<docker hub token>"}
    ],
    "command": "<script below>"
  }
}
```

```bash
git clone --depth 1 https://github.com/AlexGrek/critical.git src && cd src
C=$(git rev-parse --short HEAD)

# kube access in a throwaway kubeconfig; never touch ~/.kube on the runner
export KUBECONFIG=$PWD/.kubeconfig
kubectl config set-cluster c --server="$K8S_SERVER" --certificate-authority="$K8S_CA" --embed-certs >/dev/null
kubectl config set-credentials u --token="$K8S_TOKEN" >/dev/null
kubectl config set-context c --cluster=c --user=u --namespace=critical-dev >/dev/null
kubectl config use-context c >/dev/null

# registry login in a throwaway DOCKER_CONFIG; never touch ~/.docker on the runner
export DOCKER_CONFIG=$(mktemp -d)
printf '%s' "$DH_PASSWORD" | docker login -u "$DH_LOGIN" --password-stdin >/dev/null

docker buildx build --platform linux/amd64 -t grekodocker/cr1t-api:$C      -f backend/Dockerfile  --push .
docker buildx build --platform linux/amd64 -t grekodocker/cr1t-frontend:$C -f frontend/Dockerfile --push frontend

cd dist
helm upgrade --install critical helm/critical -n critical-dev --create-namespace \
  -f helm/values-dev.yaml --set api.image.tag=$C --set frontend.image.tag=$C
kubectl rollout status deploy/critical-api deploy/critical-frontend --timeout=5m
rm -rf "$DOCKER_CONFIG"
```

The same step with **agent-side** credentials, so the payload holds no secrets at all:

```json
"credentials": [
  {"name": "KUBECONFIG", "type": "agent_file", "path": "~/.kube/deployer.yaml", "as": "file"},
  {"name": "DH",         "type": "agent_cmd",  "command": "cat ~/.secrets/dockerhub.json",
   "as": "file"}
]
```

## Mapping to a pipeline engine

How Critical's pipeline engine maps onto OffloadMQ. The engine is implemented in
`backend/src/services/pipelines/`; the language is in [Pipeline JavaScript](pipeline-javascript.md).
Critical submits one task per `run()`/`bash()` call, not per step, each in a fresh
`critical/${rand}` workspace; `checkout()` prepends its git commands to every later call.

| Pipeline concept | OffloadMQ |
|---|---|
| step | one `shell.*` task |
| step `runs_on` / labels | `capability` (shell kind) + optional `payload.runner`. Match OS/arch via `online_ext` attrs (`shell.bash[os:linux;arch:x86_64]`). |
| step script | `payload.command` with `strict: true` |
| step timeout | `runtimeSecs` (execution) and `timeoutSecs` (incl. queue) |
| queue timeout | `maxWaitSecs` |
| step env / variables | `payload.env` (ordered, `${…}` substitutions) |
| secrets | `payload.credentials`: inline short-lived from Critical, or `agent_*` |
| checkout | step runs `git clone`. For private repos, pass a deploy token credential. |
| inputs / upstream artifacts | `file_bucket` (Critical uploads, or reuses an upstream output bucket) |
| outputs / artifacts | `payload.artifacts` + `output_bucket`, then Critical downloads or keeps bucket refs |
| live log | `poll.log` (append-only) or the watch WebSocket |
| status | `completed` ↔ success; `failed` + `output.exit_code` / `timed_out`; `cancelRequested`/`canceled` ↔ cancelled (or `failed` if the agent never acknowledged the cancel) |
| cancel | `POST /api/task/cancel/…` (kills the process tree) |
| cache between runs | stable relative `workspace` (no `${rand}`) on a pinned runner |
| priority | `priority` 0–3 |
| retries | resubmit (OffloadMQ `restartable` is for agent loss, not exit codes) |

Engine-side rules worth enforcing:
- Persist `(cap, id)` per step run, so a restarted Critical can resume polling.
- Store `output.artifacts[]` refs (bucket_uid, file_uid, sha256) and copy anything you
  need to keep past **24 h** into Critical's own storage. Buckets expire.
- Never log submitted payloads: they contain inline credentials. The returned `log` and
  `output` are already masked.
- Mint per-run credentials (short TTL) rather than storing long-lived ones in pipeline
  definitions.

## Pitfalls

- **`strict: false` hides failures.** `make && ./pkg | tail` exits with `tail`'s status. Use
  `strict: true` (pipefail).
- **Multi-line `command` is a script file.** Shebangs are ignored: the chosen shell runs
  it. Use `shell.posix` for portable sh, and `shell.bash` for bash-isms.
- **Agents must opt in.** If nothing ever picks up a `shell.*` task, no online agent has
  that capability opted in, or the pinned `runner` is offline. Check `online_ext`.
- **Runner state persists.** On a shared runner, use a throwaway `DOCKER_CONFIG`,
  `KUBECONFIG` and `HOME`-scoped tool config, or the next step inherits your logins.
- **Docker builds run on the runner's daemon.** Images and build cache accumulate there.
  Prune periodically.
- **Masking is literal-string based.** A secret that the script transforms (base64,
  url-encoded, split) is not masked. Don't print derived secrets.
- **Poll vs blocking key.** Poll returns `output`, `submit_blocking` returns `result`.
- **Cancel's final status.** A cancelled running task ends as `cancelRequested` (with
  output), not `canceled`, or as `failed` when its agent never acknowledged the cancel
  within 120 s.
- **Input file names collide.** `file_bucket` files land at their filename under the
  workspace. Two buckets holding the same name overwrite each other (the last one wins).
