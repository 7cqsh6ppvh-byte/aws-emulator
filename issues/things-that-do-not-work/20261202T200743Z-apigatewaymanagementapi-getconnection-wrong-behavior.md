Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: e38c76575e8a310f2561f4bd98b123c47f3d6717

# GetConnection reports a connection whose serving task is gone as open, while PostToConnection calls that same state "no longer exists" and prunes it

_Filed: 2026-12-02T20:07:43Z_
_Operation: GetConnection | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `e38c76575e8a310f2561f4bd98b123c47f3d6717`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate holds TWO contradictory definitions of when a registered connection still exists, and two of the three handlers follow different ones.

`crate::state` defines a connection carried on a live socket (`Connection::live`, a `tokio::sync::mpsc::Sender`) and declares that a channel whose receiving task is gone means the connection itself is gone (`DeliveryRefused::Closed`: "The task serving the connection is gone, so the connection no longer exists"). `PostToConnection` acts on exactly that: when `connection.deliver(..)` answers `Closed` it removes the registry entry and answers the modelled `GoneException` (410), with an inline comment stating the record "goes with it so every later call agrees".

`GetConnection` never consults `live` at all: it clones the registry record and answers 200 with `ConnectedAt`, `LastActiveAt` and `Identity` for a connection whose serving task has gone away. `DeleteConnection` likewise answers its modelled 204 for that record. So for ONE AND THE SAME stored state the three operations disagree: a backend that polls `GetConnection` is told the connection is open and reachable, while a `PostToConnection` to the very same id is refused 410 — the signal the crate's own docs say makes a sender prune its record (`state.rs` module docs: "a caller that pushes to a connection prunes its own record of that connection when it is told 410, so the 410 has to mean 'this connection ended' and nothing else"). After that post, `GetConnection` flips from 200 to 410 for a connection nothing deleted, so the "later call agrees" claim only holds for callers who posted first.

The state module states its existence rule "once so no handler has to re-decide it" and that rule does not mention socket liveness at all — `PostToConnection` re-decides it (it removes a record no `DeleteConnection` removed), and `GetConnection` ignores the criterion its sibling applies. Whichever side is made to converge, the two handlers cannot both be right about whether such a connection exists; nothing in the crate justifies the split, and no test exercises it.

## Evidence

The criterion, defined in this crate's state module — `src/state.rs:252-260`:
```
/// Why a payload could not be handed to a connection's live socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryRefused {
    /// The connection's channel is full: the client has stopped reading and
    /// [`CONNECTION_PUSH_DEPTH`] payloads are already waiting.
    Backlogged,
    /// The task serving the connection is gone, so the connection no longer exists.
    Closed,
}
```

Sibling handler APPLYING it — `src/ops/post_to_connection.rs:234-249`:
```
        // * the task serving the socket is gone, so the connection no longer exists:
        //   `GoneException` ("The connection with the provided id no longer exists"), and the
        //   record goes with it so every later call agrees;
...
        match connection.deliver(input.data.clone()) {
            Ok(()) => {}
            Err(crate::state::DeliveryRefused::Closed) => {
                guard.connections.remove(&input.connection_id);
                return Err(PostToConnectionErrorModeled::GoneException(GoneException {}).into());
            }
```

The handler under review SKIPPING it — `src/ops/get_connection.rs:171-190` (no read of `connection.live`, no `Closed` branch):
```
        // Clone the record out under the guard and release the guard before building
        // the response. Nothing here writes: a report must not change what a later
        // caller sees.
        let connection = state
            .lock()
            .connection_at(&input.connection_id, addressed_at.as_deref())
            .cloned();
        let Some(connection) = connection else {
            ...
            return Err(GetConnectionErrorModeled::GoneException(GoneException {}).into());
        };

        // Every member is read back off the stored record; none is generated here.
        Ok(GetConnectionOutput {
            connected_at: Some(::aws_smithy_types::DateTime::from(connection.connected_at)),
            last_active_at: Some(::aws_smithy_types::DateTime::from(connection.last_active_at)),
            identity: Some(connection.identity),
        })
```
`src/ops/delete_connection.rs:192-199` is the same: `remove_connection_at(..)` answers `true` for such a record, so the call answers the modelled 204.

The second, conflicting definition the state module states "once so no handler has to re-decide it" — `src/state.rs:63-70`:
```
//! The rule, stated once so no handler has to re-decide it:
//!
//! * A connection exists **only** after [`register_connection`] registered it, and
//!   stops existing the moment `DeleteConnection` removes it.
```
and why the 410 may not be given loosely — `src/state.rs:24-27`:
```
//! WHY the split matters: a caller that pushes to a connection prunes its own record of
//! that connection when it is told 410, so the 410 has to mean "this connection ended" and
//! nothing else
```

Test coverage: no suite exercises the `Closed` path, so nothing pins either answer. `tests/all/unread_connection_refusal.rs:49-71` is the only place a connection is opened on a live channel, and it drops the receiving end only AFTER every call is made (`tests/all/unread_connection_refusal.rs:150-152`: "// The client's end is released only here, so every call above was made against a connection that was live and unread." / `drop(unread);`). `tests/all/connection_lifecycle.rs:7-13` pins only the registry rule ("a connection exists only from the moment the registration seam registered it until `DeleteConnection` removes it"), i.e. the definition `GetConnection` follows and `PostToConnection` does not.

## Steps to Reproduce

1. Open a connection on a live channel the way `tests/all/unread_connection_refusal.rs:49-71` does: `mgmt::state::open_connection(&registry, id, identity, connected_at, None, Some(pushes))`, keeping the `Receiver` returned by `tokio::sync::mpsc::channel(..)`.
2. Drop the `Receiver` — the task serving the socket is gone, which `src/state.rs:258` defines as "the connection no longer exists".
3. Send `GET /@connections/{id}`: the handler (`src/ops/get_connection.rs:174-190`) answers HTTP 200 with `connectedAt`, `lastActiveAt` and `identity`, reporting the connection as open. `DELETE /@connections/{id}` answers the modelled 204.
4. Send `POST /@connections/{id}` against the same state: `connection.deliver(..)` returns `DeliveryRefused::Closed`, so `src/ops/post_to_connection.rs:246-249` removes the registry entry and answers 410 `GoneException`.
5. Repeat the `GET`: it now answers 410 for a connection no `DeleteConnection` removed. The three operations therefore disagree about whether the same stored connection exists, and which answer a caller gets depends on whether it posted first.
