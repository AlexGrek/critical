# Pipeline JavaScript

Pipelines are JavaScript. Top-level functions are **steps**; a top-level array of step names is a **pipeline**, run one step after another. Each shell command runs as an OffloadMQ `shell.*` task on a remote agent ([execution backend](offloadmq-shell-jobs.md)). The script itself runs inside Critical, in a WebAssembly sandbox with no file, network or process access.

- [Example](#example)
- [Defining pipelines](#defining-pipelines)
- [Where the script lives](#where-the-script-lives)
- [Running](#running)
- [Function reference](#function-reference)
- [How a step executes](#how-a-step-executes)
- [Limits and pitfalls](#limits-and-pitfalls)
- [Sandbox internals](#sandbox-internals)

## Example

```js
function test() {
  checkout()
  run("task install; task test")
}

function ship() {
  checkout()
  require_cred("DOCKERHUB_PASSWORD")
  const version = run("git describe --tags").stdout.trim()
  env("VERSION", version)
  bash("task ship")
}

SHIP = [test, ship]   // test, then ship; each step may run on a different agent
TEST = [test]
```

## Defining pipelines

Critical finds steps and pipelines by parsing the script, without running it:

- **Step**: a top-level `function name() { … }`. It must be a plain synchronous function. Nested functions are not steps.
- **Pipeline**: a top-level array of step names, either assigned (`SHIP = [test, ship]`) or declared (`const SHIP = [test, ship]`). Arrays that name no steps are ordinary data and are ignored. An array that mixes steps with other identifiers is an error.
- **Entry**: what you run. It is a pipeline name, or the name of a single step (run on its own).

Parallel steps are not supported: a pipeline runs its steps in order and stops at the first failure. The remaining steps are marked `skipped`.

`GET /v1/projects/{project}/pipelines/{id}/entries` (or `cr1t pipelines -p P entries ID`) shows what a script defines.

## Where the script lives

A `pipelines` resource points at the script ([API](api.md#pipelines)):

```yaml
kind: pipeline
project: acme
id: ci
source:
  type: inline
  script: |
    function test() { checkout(); run("task test") }
    CI = [test]
---
kind: pipeline
project: acme
id: from-repo
source:
  type: repo
  repository: app          # project repository URL or name; default: the first repository
  path: ci/pipelines.js    # default: pipelines.js
  branch: main             # optional; see below
```

For a repo source, the file is read when the run starts, from the commit the branch points to. The branch is `source.branch`, else the run's `branch`, else the repository's `default_branch`, else the remote HEAD. A `checkout()` of the same repository and branch later in the run builds exactly that commit.

## Running

```sh
cr1t pipelines -p acme run ci SHIP --follow      # stream logs; exit 1 unless it succeeds
cr1t pipelines -p acme run ci SHIP --branch dev  # prints the run ID
cr1t runs -p acme logs <run-id> --follow
cr1t runs -p acme cancel <run-id>
```

API: `POST /v1/projects/{project}/pipelines/{id}/runs` with `{"entry": "SHIP", "branch": "dev"}`. Starting a run needs `CREATE` on the project's `pipelines` ACL scope.

A run moves through `queued` → `running` → `succeeded` | `failed` | `canceled`. Steps and shell calls have the same statuses, plus `skipped` for steps that never started.

## Function reference

### `run(command, options?)` and `bash(command, options?)`

Run a shell command on an agent and wait for it. `run` needs an agent with the `shell.any` capability (the agent's default shell). `bash` needs `shell.bash`. The step runs in strict mode (`set -euo pipefail` in bash), and a multi-line command runs as a script.

They return a result:

| Property | Meaning |
|---|---|
| `stdout`, `stderr` | Captured output (the last 256 KiB of each) |
| `exitCode` | Exit code, or `null` when the task never produced one |
| `isOk` | `exitCode === 0`, not timed out, no error |
| `timedOut` | The command hit its timeout |
| `error` | Why the task failed without an exit code (e.g. no agent picked it up) |
| `orFail()` | Throws if `!isOk`, otherwise returns the result |

**A failing command throws by default** and fails the step. Pass `{allowFailure: true}` to get the result instead:

```js
const r = run("test -f dist/app.tgz", { allowFailure: true })
if (!r.isOk) run("task build")
run("task lint", { allowFailure: true }).orFail()   // same as plain run(...)
```

The thrown `Error` can be caught with `try/catch`. Its `result` property holds the result.

Options:

| Option | Default | Meaning |
|---|---|---|
| `allowFailure` | `false` | Return the result instead of throwing |
| `timeout` | 1800 | Seconds the command may run (`runtimeSecs`) |
| `env` | `{}` | Extra variables for this call only |
| `runner` | — | OffloadMQ agent id: only that agent may run the call (`payload.runner`). Without it, any online agent with the capability can. |

```js
const BUILDER = "01M8FA5JP53HTEEPP49ZK827G8"   // Linux build box
bash("docker buildx build …", { runner: BUILDER })
```

### `checkout(options?)`

Make the repository available to every **later** shell call in the step. Git only.

`checkout()` runs nothing by itself. Critical resolves the branch to a commit, then appends git commands to `_PRE_SCRIPT`, a string prepended to every later `run`/`bash` command:

```sh
git init -q .
git -C . remote add origin https://github.com/acme/app.git
git -C . fetch -q --depth 1 origin 3f2c…
git -C . checkout -q -B main FETCH_HEAD
```

It returns, sets as globals, and adds to the environment of later calls:

| Name | Value |
|---|---|
| `GIT_BRANCH` | Branch name |
| `GIT_COMMIT` | Full commit SHA |
| `GIT_COMMIT_MESSAGE` | Commit message (empty when `commit` was given explicitly) |
| `REPOSITORY_URL` | Repository URL |

Options:

| Option | Default | Meaning |
|---|---|---|
| `repository` | The pipeline's source repository, else the project's first repository | URL or `name` of a project repository |
| `branch` | The run's `branch` (default repository only), else `default_branch`, else remote HEAD | Branch to check out |
| `commit` | — | A full 40-character SHA, instead of resolving the branch |
| `path` | `.` | Directory in the workspace (use it for a second repository) |

Each `(repository, branch)` is resolved once per run, so every step builds the same commit even if the branch moves during the run.

Private repositories use the project repository's credential (`repo_credentials`). The secret never passes through JavaScript. A GitHub token is sent as an `Authorization` header via `GIT_CONFIG_*` variables. An SSH key is written to a per-task file and used through `GIT_SSH_COMMAND`. Both are OffloadMQ credentials, so the agent masks them in logs. Anyone who can start runs can use the credentials linked to the project's repositories.

### `env(name, value)` / `env({NAME: value, …})`

Set variables for all later shell calls in the step. `null` unsets a variable the agent would otherwise pass through. Values are sent literally: `${…}` is **not** expanded by OffloadMQ. Use the shell (`$HOME`) instead.

### `require_cred(name)`

Throw unless the project has a [secret](api.md) with that credential `name`. **Every** project secret is passed to every shell call as an OffloadMQ credential; `require_cred` only checks that one exists, so a step fails early with a clear message.

### `upload(...)`

Not implemented yet: it always throws.

## How a step executes

- **Fresh sandbox per step.** Each step evaluates the whole script, then calls the step function. Top-level code runs before every step, so a top-level `env(...)`, `require_cred(...)` or `checkout()` applies to all steps. `run`/`bash` at the top level throw: shell calls are only allowed inside steps.
- **Fresh workspace per shell call.** Every `run`/`bash` is an independent OffloadMQ task in a new, empty workspace (`critical/${rand}`, deleted afterwards), on whichever agent picks it up. Files do **not** carry over from one call to the next. Put dependent commands in one call (`run("task install; task test")`), or check out again: `_PRE_SCRIPT` repeats the checkout for every call.
- **Logs.** The masked live log of each call is stored as it streams and served by `GET …/pipeline_runs/{id}/logs/{step}/{call}`.
- **Cancel** (`POST …/pipeline_runs/{id}/cancel`) kills the running OffloadMQ task's process tree and stops the step. Neither the cancel nor an OffloadMQ outage can be caught by `try/catch`.
- **Restarts.** A backend restart fails runs that were still queued or running ("interrupted by a server restart") and cancels their OffloadMQ tasks. This assumes a single backend replica executes pipelines.

## Limits and pitfalls

| Limit | Value |
|---|---|
| Script size | 128 KiB |
| Captured `stdout`/`stderr` per call | Last 256 KiB each |
| Stored log per call | 1 MiB (OffloadMQ's cap) |
| Concurrent runs | `PIPELINE_MAX_CONCURRENT_RUNS` (default 4); others wait `queued` |
| Shell call timeout | `timeout` option, default `PIPELINE_SHELL_TIMEOUT_SECS` (1800) |
| No agent picks up a call | Fails after `PIPELINE_MAX_WAIT_SECS` (600) |
| Script work per step | 300 M sandbox fuel units (waiting on agents is free) |

- **Inline secrets are stored by OffloadMQ.** `value`, `map` and `login_password` secrets travel in the task payload, which OffloadMQ keeps for about 37 days. Prefer the `agent_*` secret types, or short-lived tokens.
- **Re-cloning.** Each shell call after `checkout()` fetches the commit again (`--depth 1`). Fetching a specific commit needs a server that allows it (GitHub, GitLab and Gitea do).
- **Shells.** The checkout commands work in sh, bash, zsh and PowerShell. `shell.any` on a Windows agent may pick PowerShell or cmd: use `bash()` for POSIX scripts.
- **No `Date`/`Math.random` entropy.** The sandbox clock is fixed at 0.

## Sandbox internals

`axum_api::pipeline_js::JavaScriptSandbox` ([source](../backend/src/pipeline_js.rs)) runs Boa (the JavaScript interpreter) and Oxc (the module parser) inside WebAssembly with Wasmi. The validated module is compiled once; every operation gets a fresh instance, so guest memory and JavaScript globals are discarded when the call returns.

| Operation | Purpose |
|---|---|
| `parse_module(source)` | ESTree JSON with UTF-8 byte ranges, without executing anything. Used to discover steps and pipelines. |
| `eval_script(source)` | Evaluate a script with no host access; returns the completion value as JSON. |
| `eval_step(source, handler, fuel)` | Evaluate with one host function, `__crit_host(request) -> reply`. Each call is passed to `handler` synchronously. A handler error aborts evaluation with a trap that JavaScript cannot catch. |

The pipeline engine ([`services/pipelines/`](../backend/src/services/pipelines/)) prepends a prelude ([`prelude.js`](../backend/src/services/pipelines/prelude.js)) that defines the functions above on top of `__crit_host` and then hides it.

The guest has an empty environment and a fixed clock. Its host bindings supply bounded random bytes and the `critical.host_call` / `critical.host_take` bridge, and nothing else: no files, sockets, subprocesses or module loading.

| Limit | `eval_script` / `parse_module` | `eval_step` |
| --- | --- | --- |
| Source | 128 KiB | 128 KiB script + 64 KiB prelude |
| Response payload | 1 MiB | 1 MiB |
| Host request / reply | — | 4 MiB each |
| WebAssembly linear memory | 32 MiB | 32 MiB |
| Wasmi fuel | 30 million | caller-supplied (pipelines: 300 million) |
| Wasmi value stack and call depth | 256 KiB and 1,024 frames | same |

`JavaScriptError::Parse` carries the parser diagnostic, `Execution` an evaluation error, `Aborted` a host handler's reason. `SourceTooLarge`, `OutputTooLarge`, `FuelExhausted` and `ResourceLimit` report the limit that stopped the operation first.

### Build and test

Standard backend builds embed the checked-in `pipeline_js_guest.wasm`. Rebuild it when changing the guest's Rust source or dependencies ([guest build instructions](../backend/pipeline-js-guest/README.md)).

```sh
cargo test -p axum-api --lib pipeline_js                 # sandbox
cargo test -p axum-api --bin axum-api -- services::pipelines   # discovery, prelude, checkout
```
