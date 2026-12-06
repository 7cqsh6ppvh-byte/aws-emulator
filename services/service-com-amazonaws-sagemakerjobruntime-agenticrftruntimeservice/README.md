# service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice

Emulator implementation for the `com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice` service. This crate is
self-contained: building it does NOT rebuild the other services.

```bash
cargo build -p service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice
cargo test  -p service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice
```

## Layout

```
service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice/
├── build.rs              # calls emulator_core_build_support::generate(...)
├── smithy-model/
│   └── com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice.json      # the Smithy model — drives routing + wire shapes
├── OPERATIONS.md         # every operation's contract, re-rendered from the model
├── tests/
│   └── state_roundtrip.rs  # compiled example of the state API
└── src/
    ├── lib.rs            # #[smithy_service] decl (generated — do not hand-edit)
    ├── service.rs        # impl Service — can_handle + routing/refusal overrides (yours to edit)
    ├── state.rs          # ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState — this service's in-memory state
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
    // Mounted on an engine that holds no state, this answers the operation's own
    // modelled server error: the branch lives in `state.rs`, beside the lookup.
    let state = crate::state::require_service_state(&*self.engine, internal_service_error)?;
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
`crate::state::require_service_state`, the one lookup that answers an engine holding
no state with the calling operation's own modelled server error; it wraps
`crate::state::service_state`, which `src/state.rs` generates.

Do not add a second engine crate — the router and every service must share
one `InMemoryEngine` type or the engine the router injects cannot be handed to this
service's operations.

A sampling call's response body is rendered by this crate, and a body it could not
render WHOLE is reported as the calling operation's own modelled
`500 InternalServiceError` (`state::ResponseBodyFailure`), with nothing captured: a
client that concatenates the chunks of a streamed completion reconstructs exactly the
text the one-document framing reports, so a body with a chunk missing is neither served
as a success nor retained on the trajectory.

## Job resolution

This service is a DATA plane: it serves the rollouts of an AgenticRFT job that is
already running, and its model binds no operation that creates, lists or deletes
one. The `JobArn` every operation carries is therefore the ARN the caller's own job
execution was handed, and WHAT IT NAMES is read in two steps, in this order.

First the ARN itself, which is a property of the request and of nothing it names, so
it is settled before any lookup and is the same rule on all four operations
(`state::unservable_job_arn_message`, reached through `state::serve_sampling_turn`
and `state::serve_rollout_trajectory`, over the rules `service::job_arn_scope` holds
— one home for the three of them, beside the other things this service decides about
the request):

- an ARN of a partition this emulator does not serve names a resource of another
  endpoint, and is refused `400 ValidationException` stating `Input arn <jobArn> has
  unsupported partition <partition>`;
- an ARN addressed to a Region other than the one serving the call names a resource of
  another endpoint, and is refused `400 ValidationException` carrying
  `service::job_arn_scope::region_mismatch_message` — the Region the call is served in
  is the Region of its SigV4 credential scope (`state::serving_region`), and the Region
  field is read as the request spelled it, so the EMPTY field the `@pattern` admits is a
  Region of no endpoint like any other;
- an ARN whose resource path names a job category no job is created under
  (`service_common::agentic_rft_jobs::JOB_CATEGORIES`) names no job of any category,
  and is refused `400 ValidationException` carrying
  `service::job_arn_scope::unrecognized_job_category_message`.

Then the JOB, for the calls that have to route the request to it. A job becomes
addressable here only because the SageMaker control plane minted it, which it records
in the SHARED job directory (`service_common::agentic_rft_jobs::JobDirectory`, reached
from this crate through `state::job_directory` and `state::job_exists`), so that
directory is the only place an ARN resolves:

- `Sample` and `SampleWithResponseStream` route a turn to the job's model session, so
  a `JobArn` no create ever minted is refused `400 ValidationException` carrying
  `state::job_not_found_message`, before any turn is captured
  (`state::serve_sampling_turn`);
- `CompleteRollout` and `UpdateReward` route nothing — they move the lifecycle status
  of a trajectory THIS service owns — so they are served from this service's own
  records whatever the directory holds, and the only absence they report is the
  trajectory's: `404 ResourceNotFoundException` carrying
  `state::trajectory_not_found_message`, which names the trajectory and the ACCOUNT
  the call is served for (`state::serve_rollout_trajectory`).

Which partition and account an ARN was addressed through identifies no job, so a job
the control plane created resolves however a caller addresses it within its Region, and
a trajectory is keyed by the job that resolution identifies together with the request's
`TrajectoryId` (`state::trajectory_key`). The same holds for what a served turn
REPORTS: the per-job values of its completion envelope — the turn's `id` and the
`model` that served it — are derived from the job that resolution identifies
(`state::job_identity`) and never from the ARN string one call spelled it with, so
every turn of one rollout, and every response body retained for it, names one job
(`tests/all/served_turn_reports_the_job.rs`).

A value that misses the modelled constraints never gets that far: it is refused
`400 ValidationException` by the front door (`Input arn … is malformed`), and so is a
sampling request carrying no `Body` at all — that member is `@httpPayload`, so the
whole request body is its value and a request without one carries no member, which is
reported as the `@required` violation it is (`service::required_payload`). The input
ARN is read BEFORE the rest of the request is, so a value that is not an ARN at all is
refused on that fact alone — the bare malformed-ARN sentence, with no clause count in
front of it and no clause about any other member, the absent `Body` included, since an
ARN that cannot be parsed says nothing about what the rest of the request would have
been checked against. Once the ARN parses, a request that misses SEVERAL constraints at
once is told about every one of them: the clauses are counted and joined into the one
carrying member. Whatever a
refusal says, it has to fit the member that carries it — every error shape of this
model declares one `Message` member targeting `FailureReason`, `@length` max 1024 — so
no single value a clause quotes passes that maximum less one clause's own prose
(`service::LARGEST_QUOTED_VALUE_BYTES`), the clauses of a sentence that states several
are held to what its prose leaves them together (`service::refusal_message`), and a
value longer than its room keeps the shortened rendering naming its byte count.

Beside job resolution, a sampling call is refused on state this service owns: a
trajectory `CompleteRollout` has already sealed, and the emulator's own store bounds
(`state::MAX_TURNS_PER_TRAJECTORY`, `MAX_TRAJECTORIES`, `MAX_TURN_BODY_BYTES`,
`MAX_RETAINED_BODY_BYTES`).

This section states the rule `src/state.rs` implements, and
`tests/all/job_resolution_is_documented_once.rs` reads it back and drives it over the
wire on every operation, so the two statements of it cannot drift apart again.

## Rollout lifecycle

Inside a job, a trajectory runs forwards once: `in_progress` while sampling calls
append turns, then the terminal status `CompleteRollout` sealed it with (`ready` or
`failed`), then `reward_received` once `UpdateReward` has recorded the scores. Each of
the last two is ONE transition of the stored trajectory, admitted only from a status
that allows it (`state::TrajectoryStatus::admits`) and otherwise refused
`400 ValidationException` with the one sentence the lifecycle words such a refusal with
(`state::transition_message`) — including a seal asking for the status the trajectory
already holds, and a reward submission replaying the scores already recorded. A seal
that would make a trajectory the platform already FAILED eligible for reward submission
again is answered by naming that termination instead
(`state::platform_termination_message`, chosen between the two by
`state::seal_refusal_message`).

A captured turn is NOT a precondition of marking a rollout FAILED: a rollout that
failed before it issued any inference call is the normal case of it, so that mark is
what establishes the trajectory and its terminal status, under the same lock the
transition is applied in (`state::MissingTrajectory::for_seal`). That is what makes the
create-and-seal atomic: of any number of simultaneous marks of one rollout exactly one
commits, and every other is refused by the transition the winner made. A seal claiming
the rollout completed successfully (`ready`, which is also what an omitted `Status`
means) is a claim ABOUT a rollout that ran, and `UpdateReward` only ever SCORES a
trajectory, so each of those is served only by a record this store already holds and a
pair it holds nothing under is reported absent to them
(`state::MissingTrajectory::Refuse`).
