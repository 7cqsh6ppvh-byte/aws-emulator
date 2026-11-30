Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 58f3c68192d0d68057fa7da6fa67acea00c7995a

# StartApplicationRefresh settles the store with a clock reading taken before the awaited EC2 hop

_Filed: 2026-11-30T00:09:03Z_
_Operation: StartApplicationRefresh | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `58f3c68192d0d68057fa7da6fa67acea00c7995a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`StartApplicationRefresh` reads the clock ONCE, before it awaits the cross-service discovery hop, and then uses that pre-hop instant for every timestamped decision it makes afterwards under the store guard: `state.settle(now)`, `application.file_pending(now, ..)` and `record_operation_outcome(.., now, ..)`.

Its sibling `RegisterApplication` performs the SAME hop (`crate::state::discovery::run_document`) and reads the clock AFTER the hop returns, immediately before settling. So two handlers that do the same thing in the same crate disagree about which instant the store is settled at.

Two consequences follow, both of which break rules this crate states about itself:

1. A pending transition whose `due_at` falls INSIDE the hop window is not materialised. `state.settle(now)` is called with the stale `now`, so the application still carries a `pending`, and the very next line's gate (`application_control_available`) refuses the refresh with 409 `ConflictException` — while any other call of this service made at the same wall-clock instant (`GetApplication`, `ListApplications`, …) settles with a fresh `SystemTime::now()` and sees that transition already complete. `RegionState::settle`'s own doc says the opposite is guaranteed.

2. Once the hop costs at least one `TRANSITION_SPAN` (500 ms), everything the refresh then files is already due the moment it is written: `file_pending(now, ..)` sets `due_at = now + TRANSITION_SPAN` in the past, so the `REGISTERING` discovery status the handler just assigned is never observable by any caller and `LastUpdated` is stamped before the response was produced; and `record_operation_outcome(.., now, ..)` sets `terminal_due_at = now + TRANSITION_SPAN` in the past, so the record a caller polls straight after the call is already `SUCCESS`/`ERROR` rather than `INPROGRESS`.

Taking the clock reading after the hop — as `RegisterApplication` does — removes both.

## Evidence

The clock is read BEFORE the await and the store is settled with it —
services/service-com-amazonaws-ssmsap-ssmsap/src/ops/start_application_refresh.rs:157
```
        let now = ::std::time::SystemTime::now();
```
services/service-com-amazonaws-ssmsap-ssmsap/src/ops/start_application_refresh.rs:168-173
```
        let instances = registered_instances(&state, &region, &input.application_id);
        let discovery_refusal =
            crate::state::discovery::run_document(ctx, &region, &instances).await;

        let mut state = state.lock();
        state.settle(now);
```
and that same stale `now` is then what the refresh files with —
services/service-com-amazonaws-ssmsap-ssmsap/src/ops/start_application_refresh.rs:222 `        application.file_pending(` … `            now,`
services/service-com-amazonaws-ssmsap-ssmsap/src/ops/start_application_refresh.rs:251-257
```
        let operation_id = region_state.record_operation_outcome(
            crate::state::OPERATION_TYPE_START_APPLICATION_REFRESH,
            &application,
            ::std::collections::HashMap::new(),
            now,
```

The SIBLING that runs the same hop reads the clock AFTER it —
services/service-com-amazonaws-ssmsap-ssmsap/src/ops/register_application.rs:195-205
```
        let discovery_refusal =
            crate::state::discovery::run_document(ctx, &region, &input.instances).await;

        let state = crate::state::service_state(&*self.engine).ok_or_else(|| { … })?;
        let mut state = state.lock();
        let now = ::std::time::SystemTime::now();
        state.settle(now);
```

The rule the stale settle breaks, stated in this crate —
services/service-com-amazonaws-ssmsap-ssmsap/src/state.rs:2020-2022
```
    /// Every handler calls this first, so each one reports the same thing about a
    /// resource at the same instant.
```
and services/service-com-amazonaws-ssmsap-ssmsap/src/ops/start_application_refresh.rs:216-218 claims the refresh "reaches the next discovery result one `TRANSITION_SPAN` from now".

The rule the stale `terminal_due_at` breaks —
services/service-com-amazonaws-ssmsap-ssmsap/src/state.rs:2600-2603
```
    /// The outcome is known when the record is filed and reached when the clock brings
    /// the record to its terminal status, exactly as a success is: the work is
    /// asynchronous either way, so a caller polling straight after the call still observes
    /// it `INPROGRESS`.
```

Test coverage: `tests/all/application_refresh.rs` deliberately sidesteps the timing by installing the owed change `SystemTime::now() + FAR_FUTURE` (tests/all/application_refresh.rs:575, :608 — "long enough that no machine this suite runs on can reach the due instant between the two calls below"), and `tests/all/refresh_discovery.rs` asserts only the settled outcome, so no existing test pins the pre-hop clock reading.

## Steps to Reproduce

1. Mount ssm-sap with EC2 beside it and `RegisterApplication` an application (`ApplicationId=HDB`, `ApplicationType=HANA`, one running instance); wait for the registration to settle so `DiscoveryStatus` is `SUCCESS`.
2. Call `StartApplication` (or `StopApplication`) on `HDB`; this files a `PendingTransition` due 500 ms later.
3. Approximately 500 ms later — i.e. with the transition about to fall due — call `StartApplicationRefresh` for `HDB`, with the in-process EC2 `DescribeInstances` hop taking long enough that the due instant passes while it is awaited.
4. Observe 409 `ConflictException` ("Application HDB is STARTING and cannot be refreshed until that completes"), while a `GetApplication` issued at the same wall-clock instant reports the application already `ACTIVATED` with no work in flight.
5. Separately, make the EC2 hop cost more than `TRANSITION_SPAN` (500 ms) and call `StartApplicationRefresh` on a settled application: the returned `OperationId` resolves through `GetOperation` as already `SUCCESS` instead of `INPROGRESS`, and `GetApplication` never reports the `REGISTERING` discovery status the refresh set.
6. Compare with `RegisterApplication` under the same slow hop: it reads the clock after the hop (register_application.rs:204), so its record is `INPROGRESS` and its application is `REGISTERING` for a full `TRANSITION_SPAN` after the call returns.
