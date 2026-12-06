Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 69cc5db1b7dfd87845383289aeefe9089cb266c6

# DeleteConnection's "dropping the record closes the socket" rests on an invariant this crate's own read seam breaks: Connection clones its live Sender

_Filed: 2026-12-04T15:25:29Z_
_Operation: DeleteConnection | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `69cc5db1b7dfd87845383289aeefe9089cb266c6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DeleteConnection` claims that removing the registry entry is also what CLOSES the client's WebSocket socket, and `crate::state` states the invariant that makes that true: the registry holds *the only* sender of the connection's push channel, so dropping the record drops the last sender and the serving task sees its channel end.

The same module breaks that invariant. `Connection` derives `Clone` and its `live` member is a `tokio::sync::mpsc::Sender`, which is itself `Clone`, and `crate::state::connection()` — the crate's published read seam — hands out a full CLONE of the record, live sender included. A tokio channel stays open while any sender is alive, so as soon as one caller holds the value `connection()` returned, `DeleteConnection` removes the record, answers its modelled 204, and the client's socket is NOT closed: the serving task's `recv()` never yields `None`, so it never writes the close frame, and the client keeps a socket to a connection the registry says no longer exists. `GetConnection` makes the same clone (including the sender) on every call, so the registry is not the sole sender holder even during ordinary reads.

Nothing in the crate reconciles the two: the invariant is stated as a fact ("Holding the only sender here"), not as a caution, and neither the `Clone` derive nor the `connection()` accessor excludes `live` from what it copies. Either the record must not hand out its sender (e.g. the read seam copies the observable fields rather than the whole record), or the close must not be left to the sender count — but both cannot stand as written.

## Evidence

The invariant, stated in this crate's state module — `src/state.rs:240-249`:
```
    /// The LIVE socket this connection is carried on, when it is carried on one: the
    /// channel the api's own WebSocket data plane serves the connection over
    /// ([`open_connection`]). `None` for a connection registered without one, which is the
    /// emulator-internal registration seam ([`register_connection`]).
    ///
    /// What makes a `PostToConnection` a DELIVERY rather than a record: a payload handed to
    /// this channel is written to the client's socket by the task serving it. Holding the
    /// only sender here is also what closes that socket when the connection is deleted —
    /// dropping the record drops the sender, and the serving task sees its channel end.
    pub live: Option<Sender<Vec<u8>>>,
```

The handler repeating it — `src/ops/delete_connection.rs:188-194`:
```
        // Removing the entry IS the delete: the registry is the only record of the
        // connection, so a second delete of the same id finds nothing. The connection's own
        // live socket is served by the task that holds the other end of its channel, so
        // dropping the record is also what closes that socket.
        let removed = state
            .lock()
            .remove_connection_at(&input.connection_id, addressed_at.as_deref());
```

The code that breaks it — `src/state.rs:199-200`:
```
#[derive(Debug, Clone)]
pub struct Connection {
```
and the published read seam that copies the whole record, sender included — `src/state.rs:590-601`:
```
/// The registry's record for `connection_id`, cloned, or `None` when no such
/// connection is registered.
///
/// The read side of the seam: it is how an emulator-internal caller observes what
/// `PostToConnection` delivered, since the service models no operation that returns
/// a connection's messages.
pub fn connection<Eng: Send + Sync + 'static>(
    engine: &Eng,
    connection_id: &str,
) -> Option<Connection> {
    service_state(engine)?.lock().connections.get(connection_id).cloned()
}
```

The other handler that clones the record (sender included) on every read — `src/ops/get_connection.rs:174-177`:
```
        let connection = state
            .lock()
            .connection_at(&input.connection_id, addressed_at.as_deref())
            .cloned();
```

That clones ARE held across later calls in this crate's own harness — `tests/all/unread_connection_refusal.rs:117-121`:
```
        let before = mgmt::state::connection(&*engine, &connection_id)
            .unwrap_or_else(|| panic!("case {case:?}: the filled connection must be open"));

        let (status, code, message) =
            post(&engine, &connection_id, vec![b'y'; payload_bytes]).await;
```

What depends on the invariant actually holding (cited, not a sibling): `services/service-com-amazonaws-apigatewayv2-apigatewayv2/src/service/websocket/transport.rs:1380-1382` — "The registry holds the only\n    // sender, so a `DeleteConnection` that removes the record also ends this loop and closes\n    // the socket." — and the loop that acts on it, `…/transport.rs:1413-1422`, which sends `Message::Close` only when `pushed.recv()` answers `None`.

Test coverage: no suite deletes a connection while a clone of its record is held, so nothing pins either side. `tests/all/connection_lifecycle.rs:444-468` (`delete_connection_removes_the_record_and_every_later_call_is_gone`) asserts only the 204 and that the registry entry is gone; `tests/all/unread_connection_refusal.rs:49-71` is the only place a live channel is opened and it never deletes the connection.

## Steps to Reproduce

1. Open a connection on a live channel the way `tests/all/unread_connection_refusal.rs:49-71` does: `let (pushes, pushed) = tokio::sync::mpsc::channel(PUSH_DEPTH);` then `mgmt::state::open_connection(&registry, id.clone(), identity, connected_at, None, Some(pushes))`, keeping `pushed` as the serving task's end.
2. Call the crate's published read seam and KEEP the value: `let held = mgmt::state::connection(&*engine, &id).expect("registered");` (`src/state.rs:596-601`). `held.live` is now a second `Sender` on the same channel, because `Connection` derives `Clone` (`src/state.rs:199`).
3. Send `DELETE /@connections/{id}`: the handler removes the registry entry and answers the modelled 204 (`src/ops/delete_connection.rs:192-199`).
4. Poll the serving end: `pushed.recv().await` does NOT return `None` — the channel is still open because `held.live` exists — so the task serving the socket never sees its channel end and never closes the client's socket, contradicting `src/ops/delete_connection.rs:188-191` and `src/state.rs:245-248`.
5. Drop `held`, then poll again: `pushed.recv().await` now returns `None`. The close therefore depends on who is holding a clone of the record rather than on the delete.
