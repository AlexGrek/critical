# Critical Documentation

## Contents

| Document | Description |
|----------|-------------|
| [Models](models.md) | Resource model, `#[crit_resource]` macro, JSON shapes, API and Rust usage examples |
| [Access Control](access-control.md) | Permissions, ACLs, and what each user role can do |
| [Architecture](architecture.md) | System architecture, workspace structure, component overview |
| [Pipeline JavaScript](pipeline-javascript.md) | Pipeline language (steps, pipelines, `run`/`bash`/`checkout`/`env`/`require_cred`), runs, limits, and the Wasm sandbox |
| [OffloadMQ Shell Jobs](offloadmq-shell-jobs.md) | Pipeline step execution backend: running `shell.*` tasks on OffloadMQ agents, files in/out via buckets, credentials, live logs, cancel |
| [API](api.md) | Backend API routes, authentication, configuration |
| [Gitops Controller](gitops-controller.md) | Handler lifecycle, response contracts, `doc_snapshot` pattern, `to_external`/`to_list_external` implementation guide |
| [CLI](cli.md) | `cr1t` CLI usage, commands, context management |
| [Database](database.md) | ArangoDB schema, collections, conventions |
| [Deployment](deployment.md) | Docker Compose stack, Helm/Kubernetes, cross-compilation |
| [Development](development.md) | Local setup, build commands, testing |
