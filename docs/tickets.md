# Tickets

Enable the `tasks` feature in project settings and open **Tickets**. The board groups tickets by status category. The list and board can be filtered by group and searched by ticket key or title. Open a ticket to edit its details, including the status, assignee, priority, and custom fields.

## Implementation plan

1. Reuse project-scoped ticket groups as the configuration and access boundary. Each group defines the ticket types, their ordered statuses, and custom fields.
2. Store tickets as project-scoped resources. Validate writes against the workflow, generate per-group keys, and protect concurrent edits with the existing resource hash and database revision pattern.
3. Provide a list, board, and linkable ticket editor in the browser. Use the same endpoints for CLI operations and declarative YAML.
4. Verify lifecycle, workflow validation, key allocation, and ACL isolation through API, CLI, and browser integration tests.

## Group access

A nonempty `acl.list` on a ticket group governs access to that group and every ticket in it. New tickets use the same ACL automatically, and ACL changes apply to existing tickets. With an empty or omitted list, the group inherits the project's unscoped, wildcard, and `ticketgroups` ACL grants.

| Permission | Value | Operations |
| --- | ---: | --- |
| FETCH | 1 | Open a group or ticket by key |
| LIST | 2 | Include a group or its tickets in lists and boards |
| CREATE | 8 | Create tickets in that group |
| MODIFY | 16 | Update or delete tickets in that group |

Creating a ticket group requires project `CREATE` in the `ticketgroups` scope or an unscoped grant. Changing or deleting a group requires both group and project `MODIFY`. Godmode can manage all groups. A group ACL has no effect on project-level permissions. Deleting a group soft-deletes its configuration and removes its tickets from normal access.

For example, give Engineering `31` for ticket writing and Support `7` for reading. Include a group administrator with `MODIFY` and the matching project grant to manage the workflow and ACL. The group editor's **Edit YAML** action accepts the same ACL structure as the CLI manifest.

## Workflow and keys

The first configured status is the default. A ticket can move to any named status in its workflow. The ticket keeps the type definition from creation, including status categories and custom fields. Changes to the group workflow apply to new tickets.

The browser gets the next available sequence number from the server, such as `BUG-1`. A YAML manifest supplies a stable key. Explicit keys advance the sequence when necessary. Deleted or reserved numbers can leave gaps.

## CLI and YAML

Use the [example manifests](examples/tickets.yaml) with an existing project. Apply the group before its tickets. Replace the project and principal IDs with values from your workspace.

```sh
cr1t apply -f tickets.yaml
cr1t tickets -p example-project list
cr1t tickets -p example-project list -i
cr1t tickets -p example-project get BUG-1 -o json
cr1t tickets -p example-project describe BUG-1
cr1t tickets -p example-project edit BUG-1
cr1t tickets -p example-project transition BUG-1 Resolved
cr1t tickets -p example-project delete BUG-1
```

The schemas describe [ticket manifests](schemas/ticket.schema.yaml) and [ticket group manifests](schemas/ticketgroup.schema.yaml). The API additionally checks project and group membership, the key prefix, allowed statuses, and field values against the configured type.
