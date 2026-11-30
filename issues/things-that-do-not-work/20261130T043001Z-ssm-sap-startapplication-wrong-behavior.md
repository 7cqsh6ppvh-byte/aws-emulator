Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 05965da852462d1b6c894025d6d2718496f48b5e

# StartApplication keeps a failed DiscoveryStatus but discards the StatusMessage that explains it

_Filed: 2026-11-30T04:30:01Z_
_Operation: StartApplication | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `05965da852462d1b6c894025d6d2718496f48b5e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`StartApplication` files the status change it owes the application with `discovery_status: application.discovery_status.clone()` (it does not re-run discovery, so the result the application already reached is kept) but hard-codes `status_message: None`.

This crate's own rule is that `Application$StatusMessage` explains the application's LATEST DISCOVERY RESULT, and that only a *successful* re-discovery clears it. `StartApplicationRefresh` sets both together (a failed re-discovery attaches the refusal; a successful one clears it), and `StopApplication` — the other call that moves an application's own `Status` without re-running discovery — carries the PAIR forward with `owed_discovery_status()` / `owed_status_message()`.

So after a refresh whose re-discovery failed, a `StartApplication` leaves the application reporting `DiscoveryStatus: REFRESH_FAILED` with NO `StatusMessage`: the failed discovery result survives but the sentence explaining it is dropped, and a `StopApplication` issued instead of the start in exactly the same state keeps it. The two sibling control calls therefore disagree about the one record.

The path is reachable: `REFRESH_FAILED` is not `REGISTRATION_FAILED`, so `application_status_move_available` does not refuse the start, and `discovery_completed` stays true so `registered_successfully()` holds.

## Evidence

The handler that drops it — `services/service-com-amazonaws-ssmsap-ssmsap/src/ops/start_application.rs:195-206`:
```rust
application.file_pending(
    now,
    crate::state::PendingChange::Status {
        status: crate::state::APPLICATION_STATUS_ACTIVATED.to_string(),
        // Starting an application does not re-run discovery, so the discovery
        // status it already reached is the one it keeps.
        discovery_status: application.discovery_status.clone(),
        // A start that completes leaves the application ACTIVATED, a status that
        // explains itself: there is nothing for `StatusMessage` to state.
        status_message: None,
    },
);
```

The sibling that keeps it — `services/service-com-amazonaws-ssmsap-ssmsap/src/ops/stop_application.rs:318-335`:
```rust
application.file_pending(
    now,
    crate::state::PendingChange::Status {
        status: crate::state::APPLICATION_STATUS_STOPPED.to_string(),
        // Stopping an application does not re-run discovery, so the discovery
        // status it already reached is the one it keeps ...
        discovery_status: application.owed_discovery_status().to_string(),
        // The explanation goes with the discovery result this stop takes over the
        // delivery of ...
        status_message: application.owed_status_message(),
    },
);
```

The rule the crate states — `services/service-com-amazonaws-ssmsap-ssmsap/src/state.rs:1099-1108`, doc of `owed_status_message`:
> "The counterpart of [`Self::owed_discovery_status`], for the same reason: a control call that supersedes an outstanding status change carries the outcome of the work already running forward, so the sentence explaining that outcome is carried forward with it rather than dropped."

And `services/service-com-amazonaws-ssmsap-ssmsap/src/ops/start_application_refresh.rs:238-244`:
> "`StatusMessage` explains the outcome the application REACHES, so the refusal the re-discovery ran into is attached to the failed discovery result it explains ... A re-discovery that could be carried out leaves nothing to explain, which is also what clears the sentence a previous failed refresh left behind."

Test coverage: `services/service-com-amazonaws-ssmsap-ssmsap/tests/all/refresh_discovery.rs:396-410` pins the rule for the refresh path ("What the application explains its latest discovery result with: the refusal the re-discovery ran into, and nothing for a result that explains itself") and `refresh_discovery.rs:437-440` pins that only a successful re-discovery clears the sentence. No test exercises `StartApplication` after a failed refresh, so nothing pins the current behaviour.

## Steps to Reproduce

1. Mount ssm-sap beside EC2 (the harness in `tests/all/ec2_instance_shutdown.rs`), launch a running instance and register an application on it; wait for the registration to settle to ACTIVATED / SUCCESS.
2. Stop the EC2 instance through EC2's own `StopInstances` so the discovery document can no longer be run on it.
3. POST /start-application-refresh with that ApplicationId and wait for it to settle. GetApplication now reports `DiscoveryStatus: REFRESH_FAILED` together with the relayed refusal in `StatusMessage`.
4. POST /start-application with the same ApplicationId (accepted: the registration did not fail and nothing is in flight) and wait for it to settle.
5. GetApplication again: `DiscoveryStatus` is still `REFRESH_FAILED` but `StatusMessage` is now absent.
6. Repeat from step 3 using POST /stop-application instead of /start-application: the application settles STOPPED, still `REFRESH_FAILED`, and KEEPS the refusal in `StatusMessage` (`owed_status_message()`), showing the two control calls treat the identical state differently.
