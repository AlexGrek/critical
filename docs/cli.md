# CLI (`cr1t`)

`cr1t` is a gitops-style CLI (similar to `kubectl`) that serves as a full alternative to the web frontend. It communicates with the Critical backend API over HTTP.

**Development guide**: See [`cli/README.md`](../cli/README.md) for local development, building, testing, and login flow details.

## Installation

```bash
curl -fsSL https://critical.dcommunity.space/install.sh | bash
```

Or build from source:

```bash
cargo build --bin cr1t
```

## Commands

### `cr1t login`

Authenticate against a Critical server. The JWT is stored in `~/.cr1tical/context.yaml`.

```bash
# Interactive (prompts for URL, username, password)
cr1t login

# Non-interactive
cr1t login --url https://critical.example.com --user alice
```

Registration is **not** supported from the CLI. Use the web frontend or API directly.

### `cr1t context list`

Show all saved contexts.

```bash
cr1t context list
```

### `cr1t context use <name>`

Switch the active context.

```bash
cr1t context use production
```

### `cr1t groups list`

List all groups (default: table format).

```bash
cr1t groups list                      # Table format (default)
cr1t groups list -o json              # JSON format
cr1t groups list -o yaml              # YAML format
```

### `cr1t groups describe <id>`

Show a specific group in full YAML.

```bash
cr1t groups describe g_engineering
```

### `cr1t users list`

List all users (default: table format).

```bash
cr1t users list                       # Table format (default)
cr1t users list -o json               # JSON format
cr1t users list -o yaml               # YAML format
```

### `cr1t users describe <id>`

Show a specific user in full YAML.

```bash
cr1t users describe u_alice
```

### `cr1t get <kind> [id]`

Generic command to list or get a resource by kind and optional ID.

```bash
cr1t get groups                       # List all groups
cr1t get groups g_engineering         # Get a specific group
cr1t get users                        # List all users
cr1t get users u_alice                # Get a specific user
cr1t get projects                     # List all projects
```

Supports all output formats:

```bash
cr1t get groups -o json
cr1t get groups -o yaml
cr1t get groups -o table
```

### `cr1t describe <kind> <id>`

Show a resource in full YAML with `kind` field prepended (useful for `cr1t apply`).

```bash
cr1t describe groups g_engineering
cr1t describe users u_alice
```

### `cr1t apply [-f <file>]`

Create or update resources from YAML. Reads from stdin if no file specified.

```bash
# From a file
cr1t apply -f group.yaml

# From stdin
cat group.yaml | cr1t apply
echo "kind: group\nid: g_ops\nname: Ops" | cr1t apply
```

YAML must have `kind` and `id` fields. Multi-document files (separated by `---`) are supported.

```yaml
kind: group
id: g_engineering
name: Engineering
---
kind: group
id: g_design
name: Design
```

### Project secrets

Use the project flag to read metadata, reveal values, or delete a secret.

```bash
cr1t secrets -p myproject list
cr1t secrets -p myproject get deploy-token -o json
cr1t secrets -p myproject describe deploy-token
cr1t secrets -p myproject delete deploy-token
```

`reveal` decrypts a secret. It needs read access to secrets and permission to start pipeline runs in the project, because every run already receives every secret.

```bash
cr1t secrets -p myproject reveal deploy-token                 # YAML, ready for `cr1t apply`
cr1t secrets -p myproject reveal deploy-token -o table        # VARIABLE / VALUE pairs
cr1t secrets -p myproject reveal deploy-token --raw           # the bare value, byte-exact when piped
cr1t secrets -p myproject reveal registry --field password    # one value: a source field, map key or variable name
cr1t secrets -p myproject reveal deploy-token > s.yaml && $EDITOR s.yaml && cr1t apply -f s.yaml
```

`--raw` fails on secrets with several values (maps, login and password) and lists the fields to pick from.

Create or replace a credential with `cr1t apply` using YAML on stdin or a file. Pass the complete `credential` on each write. For inline credentials, keep the YAML containing values out of source control.

```yaml
kind: secret
project: myproject
id: deploy-token
credential:
  name: DEPLOY_TOKEN
  type: agent_env
  from: RELEASE_TOKEN
```

### Pipelines (`cr1t pipelines`, `cr1t runs`)

Define a pipeline with `cr1t apply` ([language reference](pipeline-javascript.md)):

```yaml
kind: pipeline
project: myproject
id: ci
source:
  type: inline            # or: type: repo, repository: app, path: pipelines.js
  script: |
    function test() { checkout(); run("task test") }
    function ship() { checkout(); bash("task ship") }
    SHIP = [test, ship]
```

```bash
cr1t pipelines -p myproject list
cr1t pipelines -p myproject entries ci [--branch dev]    # steps and pipelines the script defines
cr1t pipelines -p myproject run ci SHIP --follow         # stream logs; non-zero exit unless it succeeds
cr1t pipelines -p myproject run ci test --branch dev     # a single step; prints the run ID
cr1t pipelines -p myproject describe ci                  # apply-ready YAML
cr1t pipelines -p myproject delete ci

cr1t runs -p myproject list
cr1t runs -p myproject get <run-id> [-o json]            # steps, calls, exit codes (YAML by default)
cr1t runs -p myproject logs <run-id> [--follow]
cr1t runs -p myproject cancel <run-id>
```

`--follow` writes command output to stdout and step/call headers to stderr.

### Project images (`cr1t images`)

Upload, list, download, and delete project-scoped WebP image attachments (for example, screenshots referenced in ticket descriptions). Uploaded JPEG, PNG, and WebP files are converted inline on the server into metadata-stripped lossy WebP derivatives (`large`, `preview`, `small`, `thumb`).

```bash
cr1t images -p myproject list                         # Table format (default)
cr1t images -p myproject list -o json                 # JSON format
cr1t images -p myproject upload screenshot.png        # Prints ULID + Markdown snippet
cr1t images -p myproject upload screenshot.png -o json
cr1t images -p myproject download 01jxyz... -s preview -O preview.webp
cr1t images -p myproject delete 01jxyz...
```

### Principal media (`cr1t media`)

Upload an `avatar` or `wallpaper` for a principal (`users`, `groups`, `service_accounts`, or `pipeline_accounts` — singular or plural accepted).

```bash
cr1t media upload users u_alice avatar ./alice.jpg
cr1t media upload groups g_engineering avatar ./eng-logo.png
cr1t media upload users u_alice wallpaper ./banner.webp -o json
```

### `cr1t debug events`

Show recent events from the event log (requires godmode permissions).

```bash
cr1t debug events                     # Table format (default)
cr1t debug events -o json             # JSON output
cr1t debug events -o yaml             # YAML format
```

**Table format** displays a structured view of events with the following columns:
- **ID**: Event unique identifier (UUIDv4)
- **MOMENT**: Timestamp (UTC)
- **PRIORITY**: Event priority level (Lifecycle, Important, Expected, Note, Minor)
- **KIND**: Event category (Server, Error, Background, EntityManagement, Stats, Database, ObjectStorage)
- **PRINCIPAL**: User/principal that triggered the event (or `-` if system-triggered)

Additional details (event metadata and affected resources) are shown below each event.

**Note**: This command requires `ADM_GODMODE` super-permission. Non-godmode users will receive a 403 Forbidden error.

## Context System

Contexts work like kubeconfigs — authenticate against multiple servers and switch between them.

**Contexts are created automatically by `cr1t login`.** The context name is derived from the server URL by stripping the scheme and replacing `/` and `:` with `-`. For example:

| Server URL | Context name |
|------------|--------------|
| `https://critical-dev.example.com` | `critical-dev.example.com` |
| `http://localhost:3742` | `localhost-3742` |

Logging in to the same URL again updates the existing context (upsert). Each login also sets the new context as current.

**Context file**: `~/.cr1tical/context.yaml`

```yaml
current: critical-dev.example.com
contexts:
  - name: critical-dev.example.com
    url: https://critical-dev.example.com
    token: <jwt>
  - name: critical.example.com
    url: https://critical.example.com
    token: <jwt>
```

## Key Files

| File | Purpose |
|------|---------|
| `cli/src/main.rs` | Clap-based entrypoint and command routing |
| `cli/src/context.rs` | Context file load/save |
| `cli/src/api.rs` | HTTP client calls to backend API |
| `cli/src/commands/` | Command implementations (one file per command group) |

## Tickets

Use `cr1t tickets -p PROJECT list|get|describe|edit|transition|delete` for
project-scoped tickets. `list` and `get` accept `-o table|yaml|json`.
`list -i` opens an interactive picker. `describe ID` exports a manifest.
Use `cr1t apply -f FILE` to create or update a manifest with `kind: ticket`,
`project`, and a stable ticket ID. See [Tickets](tickets.md) for examples and schemas.
