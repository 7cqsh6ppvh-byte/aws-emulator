# service-com-amazonaws-personalizeevents-amazonpersonalizeevents

Emulator implementation for the `com-amazonaws-personalizeevents-amazonpersonalizeevents` service. This crate is
self-contained: building it does NOT rebuild the other services.

```bash
cargo build -p service-com-amazonaws-personalizeevents-amazonpersonalizeevents
cargo test  -p service-com-amazonaws-personalizeevents-amazonpersonalizeevents
```

## Layout

```
service-com-amazonaws-personalizeevents-amazonpersonalizeevents/
├── build.rs              # calls emulator_core_build_support::generate(...)
├── smithy-model/
│   └── com-amazonaws-personalizeevents-amazonpersonalizeevents.json      # the Smithy model — drives routing + wire shapes
├── OPERATIONS.md         # every operation's contract, re-rendered from the model
├── tests/
│   └── state_roundtrip.rs  # compiled example of the state API
└── src/
    ├── lib.rs            # #[smithy_service] decl (generated — do not hand-edit)
    ├── service.rs        # impl Service — can_handle + routing/refusal overrides (yours to edit)
    ├── state.rs          # ComAmazonawsPersonalizeeventsAmazonpersonalizeeventsState — this service's in-memory state
    ├── scaffolded.rs     # Scaffolded<E> — the 501 stubs return, and `validation` for a 400
    └── ops/              # ONE FILE PER OPERATION
```

## Implementing an operation

Each file in `src/ops/` owns exactly one operation and declares which one
via an `@op` header comment. `build.rs` globs this directory and generates
both the module list and the operation set, so adding a file is all that
is needed — there is no central registry to update.

Every generated stub starts out **scaffolded, not implemented**: it is fully typed
and registered, and it answers **HTTP 501 `NotImplemented`** until you write it. It
deliberately does not return an empty success — a hollow `200` with a zeroed body is
indistinguishable from a real implementation to a client, and to any check that only
asserts the call succeeded.

Each operation is a struct that owns the shared engine (constructor-injected) and
implements `smithy_server_runtime::Operation`. The framework constructs one per
service via `OpName::new(engine)` and drives it through the centralized request walk:
deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.

To implement an operation, replace the `Err(..)` in `handle` with real behaviour and
delete the `SCAFFOLDED, NOT IMPLEMENTED` marker line at the top of the file. That
marker is how the still-stubbed operations are counted:

```sh
grep -rl '^//! SCAFFOLDED, NOT IMPLEMENTED:' */src/ops/
```

```rust
//! @op CreateThing

impl<Eng: Send + Sync + 'static> smithy_server_runtime::Operation for CreateThing<Eng> {
    type Input = CreateThingInput;
    type Output = CreateThingOutput;
    type Error = CreateThingError;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // Scaffolded: `Err(crate::scaffolded::Scaffolded::not_implemented("CreateThing"))`.
        // Modeled failures: `Err(CreateThingErrorModeled::Variant(..).into())`.
        /* ... */
    }
}
```

## State

A handler reaches this service's store through the engine held on `self`
(constructor-injected). The framework builds ONE shared engine and hands it to every
operation of this crate through its `new(engine)` constructor, so every handler in
this crate sees the same store:

```rust
async fn handle(
    &self,
    input: Self::Input,
    ctx: &smithy_server_runtime::OperationContext<'_>,
) -> Result<Self::Output, Self::Error> {
    let Some(state) = crate::state::service_state(&*self.engine) else {
        return Err(/* mounted on an engine that holds no state: a modelled server error */);
    };
    // A LOCKABLE handle, not the value — read and mutate through the guard:
    state.lock().your_field = /* ... */;
}
```

> **Never write `engine::InMemoryEngine::new()` inside a handler.** `engine` is the
> name of a CRATE as well as of the field, so that line compiles — and silently
> gives the request a private, empty store that is dropped when it returns. The write
> looks like it succeeded and the next call sees nothing. Reach the shared store
> through `self.engine`, never a fresh engine.

State lives in the SINGLE shared engine, keyed by type. Reach it through
`crate::state::service_state`, which `src/state.rs` generates.

Do not add a second engine crate — the router and every service must share
one `InMemoryEngine` type or the engine the router injects cannot be handed to this
service's operations.

## Seeding the event trackers and datasets this service ingests into

This service is pure ingestion and models no control-plane operation: a `trackingId`
comes from `CreateEventTracker` — or, for an Action interactions dataset, from
`CreateDataset`, which provides one with the dataset — and a `datasetArn` from
`CreateDataset`, all in the *Amazon Personalize* service
(`service-com-amazonaws-personalize-amazonpersonalize`), not here. So all five
operations serve only a target that is in this crate's registry and refuse anything
else: a metadata put answers `InvalidInputException` (400) with the fixed field-level
message `Invalid datasetArn` for a `datasetArn` that resolves to no dataset, and the
event streams refuse an unresolvable `trackingId`. A `datasetArn` resolving to a dataset
of a type the operation does not write is the same status and error class with its own
message: `PutActions` names the submitted dataset and the `ACTIONS` type it ingests,
while `PutItems` and `PutUsers` state the field-level message there too.

The registry is seeded through the two seam methods on the state struct:

```rust
let state = engine.state::<ComAmazonawsPersonalizeeventsAmazonpersonalizeeventsState>();
state.lock().register_event_tracker("tracker-1", None);
state.lock().register_dataset("arn:aws:personalize:us-east-1:123456789012:dataset/demo/ITEMS");
```

Both are idempotent and never discard what was already ingested; each answers `None`
once the store holds its documented maximum, and `forget_dataset` / `forget_event_tracker`
drop a target whose resource is gone. The Personalize control plane calls them over the
SAME shared engine: `CreateDataset` registers the dataset ARN it mints (and the tracking
id of an Action interactions dataset) and `DeleteDataset` forgets them, so a client
talking to the running emulator creates its target over the wire. `CreateEventTracker`
is still a scaffolded 501 there, so a tracker of its own has no wire path yet (filed as
`issues/things-that-do-not-work/20261022T000000Z-personalize-control-plane-does-not-register-event-trackers-or-datasets-for-ingestion.md`).
`tests/all/ingestion.rs` drives this service alone, and
`core/router/tests/all/personalize_ingestion_targets.rs` drives the whole create-then-ingest
path over the wire.
