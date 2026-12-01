Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 098be5e72d282cf7157f17d78b4e1cb8ac2453d9

# A version upgrade reports status UPDATING, and the crate's own VERSION_UPDATING in-flight status is unreachable

_Filed: 2026-12-01T20:39:10Z_
_Operation: UpdateWorkspaceConfiguration | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `098be5e72d282cf7157f17d78b4e1cb8ac2453d9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateWorkspaceConfiguration` is the one operation of this service that moves a workspace's Grafana VERSION (`workspace.grafana_version = requested`). Whatever it changed, it sets the in-flight status to `UPDATING` unconditionally, so a version upgrade is reported with the generic "Workspace is being updated" value.

This crate states the rule it applies when choosing that status, and applies it on every other asynchronous path: pick the `WorkspaceStatus` value that NAMES the work the call started, and fall back to `UPDATING` only when the enum names no value for it. `AssociateLicense` picks `UPGRADING` because "`WorkspaceStatus` names the work it starts"; `DisassociateLicense` falls back to `UPDATING` and says so explicitly, "`WorkspaceStatus` names no value for that work in particular". For a version update the enum DOES name the work: `WorkspaceStatus$VERSION_UPDATING` is documented "Workspace version is being updated."

The crate already knows that value and already treats it as a progressive status: `IN_FLIGHT_WORKSPACE_STATUSES` lists `"VERSION_UPDATING"` among the statuses "a `202 Accepted` leaves the workspace in, each of which the clock owes a further change out of", so a workspace in it would be refused a further change with `ConflictException`. But no code path in the crate ever writes it — it is the only entry of that table spelled as a bare string literal rather than through a named constant, and `grep` finds no assignment of it — so the entry is dead and the one call whose work it names reports a different status. A client polling `DescribeWorkspace` after an accepted version upgrade cannot tell it from a plain configuration update.

## Evidence

The model names the value for exactly this work — `smithy_query(query="shape", shape="WorkspaceStatus")`:
```
"VERSION_UPDATING": {"doc": "Workspace version is being updated.", "value": "VERSION_UPDATING"}
```
and `"UPDATING": {"doc": "Workspace is being updated."}`.

The handler moves the version and then sets `UPDATING` whatever it moved — services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/update_workspace_configuration.rs:230-242:
```
        workspace.configuration = input.configuration;
        // "If not specified, keeps the current version of the workspace."
        if let Some(requested) = input.grafana_version {
            workspace.grafana_version = requested;
        }
        workspace.modified = now;
        // Accepted, not applied: the workspace restarts with the new configuration, so
        // it reports `UPDATING` until the clock owes it `ACTIVE`.
        workspace.status = crate::state::WORKSPACE_UPDATING.to_string();
```

The rule the siblings state and follow — src/ops/associate_license.rs:253-261:
```
            // Associating a licence is ACCEPTED, not finished — the model answers 202 for
            // it — and `WorkspaceStatus` names the work it starts: `UPGRADING`, "Workspace
            // is being upgraded to enterprise", until the clock owes it `ACTIVE` again.
            ...
                workspace.status = crate::state::WORKSPACE_UPGRADING.to_string();
```
and src/ops/disassociate_license.rs:191-202, the fallback case stated as a fallback:
```
            // `WorkspaceStatus` names no value for that work in particular, so the
            // workspace carries the progressive value for a change in flight, `UPDATING`
            // ("Workspace is being updated"), until the clock owes it `ACTIVE` again.
            ...
                workspace.status = crate::state::WORKSPACE_UPDATING.to_string();
```

The crate already carries `VERSION_UPDATING` as an in-flight status nothing can produce — src/state.rs:162-177:
```
/// The `WorkspaceStatus` values naming work on a workspace that is still IN
/// FLIGHT: the statuses a `202 Accepted` leaves the workspace in, each of which
/// the clock owes a further change out of.
...
pub const IN_FLIGHT_WORKSPACE_STATUSES: &[&str] = &[
    WORKSPACE_CREATING,
    WORKSPACE_DELETING,
    WORKSPACE_UPDATING,
    WORKSPACE_UPGRADING,
    "VERSION_UPDATING",
];
```
`grep -rn 'VERSION_UPDATING|WORKSPACE_UPGRADING|WORKSPACE_UPDATING' src/` returns only: state.rs:151,160,174,175,176 (the constants and the table), associate_license.rs:261 (`UPGRADING`), update_workspace_configuration.rs:238, disassociate_license.rs:202, update_workspace.rs:447 (all `UPDATING`), and ops/types/shared_types.rs:244 (the generated value list, which does carry `"VERSION_UPDATING"`). No handler assigns it.

Test coverage: nothing pins `UPDATING` for a version change. tests/all/workspace_configuration.rs:619-653 (`an_accepted_update_leaves_the_workspace_updating_until_the_clock_owes_it_active`) asserts `UPDATING` for an update whose body is `{"configuration": document}` with NO `grafanaVersion`; the version table `the_version_member_upgrades_only` (workspace_configuration.rs:337-441) asserts only status codes, the stored document and the stored version, never `workspace.status`, and uses a fresh workspace per row. tests/all/workspace_mutation_gating.rs:212-224 drives `UpdateWorkspaceConfiguration` with `{"configuration": ...}` only. tests/all/workspace_grafana_api.rs:1111-1117 keys the data plane's 503 on `status != ACTIVE`, so a new in-flight value needs no change there.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. POST /workspaces with {"accountAccessType":"CURRENT_ACCOUNT","permissionType":"CUSTOMER_MANAGED","authenticationProviders":["AWS_SSO"],"grafanaVersion":"9.4"} and wait out state::LIFECYCLE_TRANSITION until DescribeWorkspace reports ACTIVE.
3. PUT /workspaces/{id}/configuration with {"configuration":"{}","grafanaVersion":"10.4"} — observe 202 Accepted (the version upgrade is accepted).
4. Immediately GET /workspaces/{id} — observe workspace.status == "UPDATING" ("Workspace is being updated") rather than "VERSION_UPDATING" ("Workspace version is being updated"), which the model declares for this work and which src/state.rs:171-177 already lists as an in-flight status.
5. Repeat step 3 with no grafanaVersion member and observe the same "UPDATING": the two kinds of accepted work are indistinguishable to a poller.
6. grep -rn VERSION_UPDATING src/ — observe it occurs only in the in-flight table (state.rs:176) and the generated value list (ops/types/shared_types.rs:244), never as an assignment, so no request can put a workspace into the status the crate's own gate is prepared for.
