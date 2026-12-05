Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 5c579ef09e678bd6cd5811a5bbf41e8ce3d9cc40

# The four-step @connections guard sequence (registry → id shape → IAM → addressing) is copy-pasted into all three handlers, so the ORDER rule has three copies that can drift

_Filed: 2026-12-05T20:56:59Z_
_Operation: GetConnection | Class: maintainability_

> _Note: this issue was identified against the code base at commit `5c579ef09e678bd6cd5811a5bbf41e8ce3d9cc40`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::service::manage_connections_authorization::denial` documents itself as "The one entry point the three operations take, so all three apply one decision at the same point of their own walk" — i.e. the POSITION of the IAM decision in the walk (after the `ConnectionId` shape check, before the connection store) is stated as one rule.

But only the three PIECES are factored (`state::service_state`, `state::is_well_formed_connection_id` + `state::invalid_connection_id`, `manage_connections_authorization::denial`, `state::addressed_at`); the SEQUENCE that orders them is implemented three times, once per handler, with the explanatory comments copy-pasted verbatim between `get_connection.rs` and `delete_connection.rs` and near-verbatim into `post_to_connection.rs`. Nothing in the crate holds that order in one place, so editing one handler's preamble (e.g. moving the `denial` call ahead of the shape check, or dropping the `registry_unavailable` guard) leaves the other two unchanged and the stated "same point of their own walk" rule silently false for one operation only.

The four lines that differ between the three handlers are only what comes AFTER the preamble (`connection_at` vs `connection_at_mut` vs `remove_connection_at`), so the duplicated span is pure rule, not operation-specific behaviour. Lifting it into one helper in this crate (returning the state handle and the resolved `addressed_at`, or the refusal) leaves every status, body and header byte-identical.

## Evidence

The rule, stated once as a single decision point — `src/service/manage_connections_authorization.rs:353-360`:
```
/// The sentence THIS request is refused with, or `None` when the caller may manage the
/// connections of the stage it addressed.
///
/// The one entry point the three operations take, so all three apply one decision at the same
/// point of their own walk: after the `ConnectionId`'s own SHAPE is judged — a value that
/// could never have been minted is a malformed request, which the endpoint reads off the path
/// it was addressed with and refuses without asking IAM anything — and before the connection
/// store is consulted, which is the only thing the decision guards.
```

Copy 1 — `src/ops/get_connection.rs:150-171`:
```
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(crate::state::registry_unavailable(Self::NAME));
        };
        // A `ConnectionId` that is not of the shape this service issues names no connection
        // anywhere, so it is refused from the VALUE alone — the request is malformed, which
        // the endpoint reads off the path it was addressed with before it asks IAM anything
        // (`crate::state::invalid_connection_id`).
        if !crate::state::is_well_formed_connection_id(&input.connection_id) {
            return Err(crate::state::invalid_connection_id(&input.connection_id));
        }
        // Every `@connections` call is authorized by IAM on the stage it addressed, and that
        // decision is taken BEFORE the connection store is consulted: a caller holding no
        // `execute-api:ManageConnections` grant learns nothing about which connections exist
        // (`crate::service::manage_connections_authorization`).
        if let Some(denied) =
            crate::service::manage_connections_authorization::denial(&*self.engine, ctx)
        {
            return Err(crate::scaffolded::Scaffolded::access_denied(denied));
        }
        // Which api's connections this request addresses is decided by the endpoint it
        // reached; see `crate::state`.
        let addressed_at = crate::state::addressed_at(ctx.parts());
```

Copy 2 — `src/ops/delete_connection.rs:168-189`, the same span including the same comment text:
```
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(crate::state::registry_unavailable(Self::NAME));
        };
        // A `ConnectionId` that is not of the shape this service issues names no connection
        // anywhere, so it is refused from the VALUE alone — the request is malformed, which
        // the endpoint reads off the path it was addressed with before it asks IAM anything
        // (`crate::state::invalid_connection_id`).
        if !crate::state::is_well_formed_connection_id(&input.connection_id) {
            return Err(crate::state::invalid_connection_id(&input.connection_id));
        }
        ...
        if let Some(denied) =
            crate::service::manage_connections_authorization::denial(&*self.engine, ctx)
        {
            return Err(crate::scaffolded::Scaffolded::access_denied(denied));
        }
        ...
        let addressed_at = crate::state::addressed_at(ctx.parts());
```

Copy 3 — `src/ops/post_to_connection.rs:200-223`, the same four steps in the same order:
```
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(crate::state::registry_unavailable(Self::NAME));
        };
        ...
        if !crate::state::is_well_formed_connection_id(&input.connection_id) {
            return Err(crate::state::invalid_connection_id(&input.connection_id));
        }
        ...
        if let Some(denied) =
            crate::service::manage_connections_authorization::denial(&*self.engine, ctx)
        {
            return Err(crate::scaffolded::Scaffolded::access_denied(denied));
        }
        ...
        let addressed_at = crate::state::addressed_at(ctx.parts());
```

Contrast with how this crate already factors a per-operation rule it wanted stated once — `src/state.rs:366-372`:
```
    /// The ONE place the existence rule this module's docs state is read: ... A connection whose
    /// serving task is gone is answered for here rather than re-decided per handler, so a
    /// `GetConnection`, a `PostToConnection` and a `DeleteConnection` of the same id over
    /// the same state cannot disagree about whether it exists.
```
The existence rule is in one place; the GUARD-ORDER rule is in three.

Test coverage that must stay unchanged (and that would catch a behavioural change to the preamble): `tests/all/connections_error_layer.rs:347` `the_endpoint_is_judged_before_the_request_it_carries`; `tests/all/connection_lifecycle.rs:509` `an_unknown_connection_id_is_refused_by_its_shape_for_every_operation` (400 before anything else, all three methods); `tests/all/manage_connections_authorization.rs` (the whole suite, which pins shape-before-IAM and the 403 envelope for all three methods); `tests/all/connection_endpoint_scope.rs:89` `a_connection_is_addressed_only_at_the_endpoint_it_was_established_at` (the `addressed_at` reading, all three methods).

## Steps to Reproduce

1. Open `src/ops/get_connection.rs:150-171`, `src/ops/delete_connection.rs:168-189` and `src/ops/post_to_connection.rs:200-223` side by side: the same four steps appear in the same order, with the id-shape and IAM comment blocks identical character for character between the first two.
2. Read `src/service/manage_connections_authorization.rs:353-360`, which states the ordering as one rule ("all three apply one decision at the same point of their own walk").
3. Grep the crate for a helper that holds that sequence: `grep -rn "is_well_formed_connection_id" services/service-com-amazonaws-apigatewaymanagementapi-apigatewaymanagementapi/src` returns only `state.rs` (the definition) and the three handler copies — no shared preamble exists, so the order is re-decided per handler.
4. Simulate the drift: in `src/ops/delete_connection.rs` move the `manage_connections_authorization::denial` block above the `is_well_formed_connection_id` block. Only `tests/all/manage_connections_authorization.rs` rows for DELETE change; `get_connection.rs` and `post_to_connection.rs` keep the documented order, so the crate now applies two different orders while `manage_connections_authorization.rs:356` still claims one.
