Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 54b3a92cd774a49fbfbeafd8ca2d8d6b1e34e9f7

# The "a record in the terminal deleted state is no longer a resource the account holds" predicate is implemented twice, once with a bare state literal

_Filed: 2026-11-30T17:58:59Z_
_Operation: CreateConnection | Class: maintainability_

> _Note: this issue was identified against the code base at commit `54b3a92cd774a49fbfbeafd8ca2d8d6b1e34e9f7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`state.rs` owns the rule that decides whether a stored record still counts as a resource of the account, and it spells the terminal state in exactly one place:

* the constant `DELETED_CONNECTION_STATE` (state.rs:1728) is the only spelling of the terminal `ConnectionState`, and every other reader of it goes through a named predicate — `is_deleted_or_deleting` (state.rs:1741) and `exists_as_resource` (state.rs:1749), the latter being literally `stored.connection.state != DELETED_CONNECTION_STATE`;
* `DeleteConnection` reaches the rule through the shared predicate (`crate::state::is_deleted_or_deleting(&stored.connection.state)`, delete_connection.rs:179), and the ARN-addressed tag writers reach it through `connection_in_for_arn_mut`'s `.filter(|stored| exists_as_resource(stored))` (state.rs:575).

`CreateConnection`'s quota count is the one site that re-implements that same predicate inline, with the state spelled as a bare string literal rather than through the constant or the existing helper (create_connection.rs:482). The two copies compute the same thing today — "this record is still a resource the account holds" — so they can silently drift: a change to the spelling of the terminal state, or to the rule (for example if a second terminal state ever had to stop consuming the quota, the way `exists_as_resource` and `is_deleted_or_deleting` already differ on `deleting`), would be picked up by the helper and missed by the hand-rolled filter. This is the same class of duplication the crate has already collapsed for the bandwidth rule, the tag merge, the transient-state write and the region-scoped lookup.

No response and no test needs to change: the fix is for the quota count to ask the state module the same question the other sites ask (expose the existing predicate, or count through it), leaving the computed value identical.

## Evidence

Hand-rolled copy — services/service-com-amazonaws-interconnect-interconnect/src/ops/create_connection.rs:474-484:
```
        // The account's connection quota, which counts the connections the account
        // HOLDS: a quota is about live resources, so a record already in the
        // terminal `deleted` state does not consume it, even though the store keeps
        // it readable until its retention elapses. Checked BEFORE anything is
        // stored, so an accepted call is the only thing that can grow the store.
        let live_connections = store
            .connections
            .values()
            .filter(|stored| stored.connection.state != "deleted")
            .count();
        if live_connections >= crate::state::MAX_CONNECTIONS {
```

The rule the crate already owns — services/service-com-amazonaws-interconnect-interconnect/src/state.rs:1745-1751:
```
/// Whether `stored` is still a resource of this account WRITES can be made on: a
/// connection that has reached the terminal `deleted` state is gone, while the record
/// itself stays readable by its identifier so a caller polling a delete sees that
/// terminal state — and so every READER of that record reports what it holds.
fn exists_as_resource(stored: &StoredConnection) -> bool {
    stored.connection.state != DELETED_CONNECTION_STATE
}
```

The single spelling of the state — services/service-com-amazonaws-interconnect-interconnect/src/state.rs:1727-1728:
```
/// The terminal `ConnectionState` a completed `DeleteConnection` settles into.
pub const DELETED_CONNECTION_STATE: &str = "deleted";
```

Sibling sites that do go through the shared predicate:
* services/service-com-amazonaws-interconnect-interconnect/src/ops/delete_connection.rs:179 — `if !crate::state::is_deleted_or_deleting(&stored.connection.state) {`
* services/service-com-amazonaws-interconnect-interconnect/src/state.rs:573-575 — `self.connection_in_mut(region, id)\n            .filter(|stored| exists_as_resource(stored))`

Test coverage that pins both sides, and that a refactor must leave passing:
* services/service-com-amazonaws-interconnect-interconnect/tests/all/connection_lifecycle.rs:824-825 — `#[tokio::test]` / `async fn create_connection_stops_at_the_connection_quota()`, which also asserts "A quota counts the connections the account HOLDS: deleting one frees a place" (connection_lifecycle.rs:880-897);
* services/service-com-amazonaws-interconnect-interconnect/tests/all/tag_resource.rs:654-655 — "still `deleting` succeeds, and once the clock has settled it into the terminal `deleted` state the resource is gone", the `exists_as_resource` side of the same rule.

## Steps to Reproduce

1. Open services/service-com-amazonaws-interconnect-interconnect/src/state.rs:1745-1751 and read `exists_as_resource`, the crate's named predicate for "this record is still a resource of the account", built on `DELETED_CONNECTION_STATE` (state.rs:1728).
2. Open services/service-com-amazonaws-interconnect-interconnect/src/ops/create_connection.rs:479-483 and see the same predicate re-written inline as `stored.connection.state != "deleted"`, with the state spelled as a literal instead of through the constant or the helper.
3. Compare with the sibling sites that do share the rule: delete_connection.rs:179 (`is_deleted_or_deleting`) and state.rs:575 (`exists_as_resource`) — every other reader of the terminal state goes through a named predicate.
4. Confirm the behaviour is identical today, so collapsing the copy leaves every response and the tests `create_connection_stops_at_the_connection_quota` (connection_lifecycle.rs:825) and the deleted-record tag tests (tag_resource.rs:654) unchanged.
