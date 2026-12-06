// SPDX-License-Identifier: CC0-1.0

//! WHEN the asynchronous work a call of this control plane starts falls due, as the client the
//! documentation addresses experiences it.
//!
//! RULE under test: a transition this control plane owes for work one of its own calls STARTED
//! — provisioning a new connector (`PENDING` -> `ACTIVE`), a configuration update
//! (`LastUpdateStatus` `InProgress` -> `Successful`, with the version it appends provisioning
//! in turn), the cleanup a delete starts (`DELETING` -> the record is gone) and the
//! asynchronous half of a runtime version's, or a runtime alias's, create or update
//! (`CREATING` / `UPDATING` -> `ACTIVE`) — falls due inside a window the loop a client is told
//! to run cannot outlast, and not before the call that armed it. The model states the
//! client's side of each of those windows: `CreateNetworkConnector` is asynchronous and a
//! client is told to "use `GetNetworkConnector` to poll the connector state until it reaches
//! `ACTIVE`", and an update's status "transitions through `InProgress` to `Successful`". A
//! window a client's poll cannot outlast is therefore part of the contract: a resource that
//! never leaves its transient state is one no caller can use, because attaching it, updating
//! it and deleting it are all stated over the state it is supposed to reach.
//!
//! Both halves have to hold at once, and the rows below assert both:
//!
//! 1. The window is OPEN ACROSS THE REQUESTS A CLIENT SENDS NEXT ([`STAYS_OPEN_FOR`]): the
//!    record carries the transient and answers it to whatever reaches it inside the window — the
//!    probe each row takes next does — which is what makes the transient a state the reads
//!    report and the refusals the model states over it reachable rather than values nothing can
//!    observe.
//! 2. The window still CLOSES: the instant the record carries is no further ahead than
//!    [`CLOSES_WITHIN`], so the documented loop converges well inside the budget a client gives
//!    it instead of expiring against a transient.
//!
//! A deletion a CALLER scheduled is a different thing and is not a row here: the runtime
//! family's `Delete…` executes after the `RecoveryWindowInDays` the request named, a duration
//! the caller chose, which keeps its value.
//!
//! The rows span what the rule generalises over: WHICH transition, started by WHICH call, on
//! WHICH of this service's two resource families. Each row reads the armed instant off the
//! store, so what is asserted is the arithmetic the service itself did rather than how long
//! anything took to run; every wait is the harness's poll for the CONDITION.
//!
//! No case here is decided by how fast the host runs. A record keeps the transient until a call
//! settles it, so a look that has to find the work STILL in flight is taken with the instant
//! that record carries held open ([`owed_changes_held_open`]) and never inside a span the host
//! might outrun; the instants are then put back exactly where the service armed them
//! ([`owed_changes_released`]), so the convergence half still runs over the service's own
//! arithmetic with nothing arranged. What rule 1 asserts is therefore taken off the record: the
//! instant the service armed lies strictly ahead of the call that armed it, and the transient
//! that record carries is answered to a call reaching it before that instant. How WIDE the span
//! between the two is is the service's own arithmetic, and nothing here times it.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::json;
use service_com_amazonaws_lambdacore_lambdacoreapiservice::state::{
    service_state, PendingTransition,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::lifecycle_convergence::{ALREADY_DUE, NOT_YET_DUE};
use crate::network_connector_lifecycle::{
    at, call, create, delete, emulator_with_engine, get, list, minimal_create, poll_until,
    provisioned, text, update, vpc_egress, Answer,
};

/// How far past the call that arms it the outcome of work that call STARTED may fall due.
///
/// The emulator's own window has no documented length — no document states how long AWS takes
/// to provision ENIs in a VPC — so what the rule fixes are its two ends. The CEILING is the loop
/// the documentation prescribes: a client told to "poll the connector state until it reaches
/// `ACTIVE`" has to see that loop converge, so the window may not outlast the budget a client
/// gives it, and a poll budget is counted in minutes. A few seconds is therefore the order the
/// ceiling sits at: anything wider is a window a client's poll can outlast.
const CLOSES_WITHIN: Duration = Duration::from_secs(5);

/// How far past the call that arms it the window has to STILL BE OPEN.
///
/// The transient a starting call reports is a state the record carries, and everything the model
/// states over it — the reads that report it, and the `ResourceConflictException` a mutation of a
/// connector that is not `ACTIVE` is refused with — is answered to a REQUEST, which costs a
/// client a network round trip and which a workflow follows with several more. A window narrower
/// than that sequence is one no request can arrive inside, so every behaviour stated over the
/// transient would be unobservable however promptly a client called. The floor is therefore a
/// client exchange rather than a single hop: a second past the call that armed the work, with the
/// service's own span (a few seconds) leaving generous room above it.
const STAYS_OPEN_FOR: Duration = Duration::from_secs(1);

/// The connector a connector row works on.
const CONNECTOR: &str = "owed-transitions";

/// The `SubnetIds` a connector row's update asks for: never the one the create stored, so the
/// update is a configuration CHANGE and therefore starts work.
const UPDATED_SUBNET: &str = "subnet-0fedcba9876543210";

/// The URI prefix the customer-managed runtime family is bound under (`CreateRuntime` is
/// `POST /2026-10-01/runtimes`).
const RUNTIME_PREFIX: &str = "/2026-10-01/runtimes";

/// The runtime a runtime row's version and alias hang under, and the two versions and the
/// alias themselves — each spelled as its own `@pattern` admits.
const RUNTIME: &str = "owed.runtime";
const FIRST_VERSION: &str = "v1";
const SECOND_VERSION: &str = "v2_0";
const ALIAS: &str = "live";

/// Which transition a row is about: every one a call of this control plane arms.
#[derive(Clone, Copy, Debug)]
enum Owed {
    /// `CreateNetworkConnector`: "the network connector starts in `PENDING` state while ENIs
    /// are provisioned in your VPC".
    ConnectorProvisioning,
    /// `UpdateNetworkConnector`: `LastUpdateStatus` "transitions through `InProgress` to
    /// `Successful`".
    ConnectorUpdate,
    /// `DeleteNetworkConnector`: "the connector transitions to `DELETING` state", and after the
    /// deletion completes a read answers `ResourceNotFoundException`.
    ConnectorDeletion,
    /// `CreateRuntimeVersion`: `RuntimeVersionState$CREATING`, "being created".
    RuntimeVersionCreation,
    /// `CreateRuntimeAlias`: `RuntimeAliasState$CREATING`, "not yet available for use".
    RuntimeAliasCreation,
    /// `UpdateRuntimeAlias`: `RuntimeAliasState$UPDATING`, "being updated to point to a new
    /// runtime version".
    RuntimeAliasUpdate,
}

/// Every transition, so no row's resource or starting call can be special-cased.
const EVERY_OWED: [Owed; 6] = [
    Owed::ConnectorProvisioning,
    Owed::ConnectorUpdate,
    Owed::ConnectorDeletion,
    Owed::RuntimeVersionCreation,
    Owed::RuntimeAliasCreation,
    Owed::RuntimeAliasUpdate,
];

/// Every change the clock owes, as the STORE records it: what it belongs to, and the instant it
/// falls due.
fn owed_due_instants(engine: &Arc<engine::InMemoryEngine>) -> Vec<(String, SystemTime)> {
    let store = service_state(&**engine).expect("the shared engine holds this service's store");
    let store = store.lock();
    let mut owed = Vec::new();
    for (name, connector) in &store.connectors {
        if let Some(pending) = connector.pending.as_ref() {
            owed.push((format!("the connector {name:?}"), pending.due));
        }
        if let Some(pending) = connector.pending_update.as_ref() {
            owed.push((format!("the update of the connector {name:?}"), pending.due));
        }
        for version in connector.versions.values() {
            if let Some(pending) = version.pending.as_ref() {
                owed.push((
                    format!("version {} of the connector {name:?}", version.version),
                    pending.due,
                ));
            }
        }
    }
    for (name, runtime) in &store.runtimes {
        if let Some(pending) = runtime.pending.as_ref() {
            owed.push((format!("the runtime {name:?}"), pending.due));
        }
        for version in runtime.versions.values() {
            if let Some(pending) = version.pending.as_ref() {
                owed.push((
                    format!("version {:?} of the runtime {name:?}", version.name),
                    pending.due,
                ));
            }
        }
        for alias in runtime.aliases.values() {
            if let Some(pending) = alias.pending.as_ref() {
                owed.push((
                    format!("the alias {:?} of the runtime {name:?}", alias.name),
                    pending.due,
                ));
            }
        }
    }
    owed
}

/// Hold every change the clock owes open, by moving the instant each one falls due a
/// [`NOT_YET_DUE`] further ahead, and answer how many instants were moved.
///
/// Only the due INSTANT is touched, and only by a shift [`owed_changes_released`] undoes
/// exactly: the state each record is in, and what the clock owes it, stay what the service
/// itself wrote. A record keeps its transient until a call settles it, so this is what lets a
/// case ask "what does a call taken while this change is still owed report?" without racing the
/// span the service chose — the answer follows the instant the record carries rather than how
/// fast the host got the next request in.
fn owed_changes_held_open(engine: &Arc<engine::InMemoryEngine>) -> usize {
    owed_due_instants_moved(engine, |due| due + NOT_YET_DUE)
}

/// Put every owed instant back exactly where the service armed it, undoing
/// [`owed_changes_held_open`], so what follows runs over the service's own arithmetic.
fn owed_changes_released(engine: &Arc<engine::InMemoryEngine>) -> usize {
    owed_due_instants_moved(engine, |due| due - NOT_YET_DUE)
}

/// Put every change the clock owes at `due`, for a case that needs them already reached.
fn owed_changes_fall_due_at(engine: &Arc<engine::InMemoryEngine>, due: SystemTime) -> usize {
    owed_due_instants_moved(engine, |_| due)
}

/// Apply `moved` to the instant every change the clock owes falls due — each connector's
/// provisioning and update and each of its versions, each runtime and the versions and aliases
/// it parents — and answer how many instants it was applied to.
///
/// The store-wide walk is this suite's because its rows span BOTH resource families and it
/// arranges them by the same two words: the per-resource arrangements the sibling suites use
/// (`crate::lifecycle_convergence::reschedule` for one connector by name, the runtime-tree
/// suite's for one runtime by name) each take the name of the record a case is about, which a
/// row whose resource family varies has no single one of.
fn owed_due_instants_moved(
    engine: &Arc<engine::InMemoryEngine>,
    moved: impl Fn(SystemTime) -> SystemTime,
) -> usize {
    let store = service_state(&**engine).expect("the shared engine holds this service's store");
    let mut store = store.lock();
    let mut count = 0;
    {
        let mut apply = |owed: &mut Option<PendingTransition>| {
            if let Some(owed) = owed.as_mut() {
                owed.due = moved(owed.due);
                count += 1;
            }
        };
        for connector in store.connectors.values_mut() {
            apply(&mut connector.pending);
            apply(&mut connector.pending_update);
            for version in connector.versions.values_mut() {
                apply(&mut version.pending);
            }
        }
        for runtime in store.runtimes.values_mut() {
            apply(&mut runtime.pending);
            for version in runtime.versions.values_mut() {
                apply(&mut version.pending);
            }
            for alias in runtime.aliases.values_mut() {
                apply(&mut alias.pending);
            }
        }
    }
    count
}

/// `CreateRuntime` for `RUNTIME`.
async fn create_runtime(router: &MultiServiceRouter) -> Answer {
    call(
        router,
        "POST",
        RUNTIME_PREFIX,
        Some(json!({ "Name": RUNTIME })),
    )
    .await
}

/// `CreateRuntimeVersion` for `version` of `RUNTIME`.
async fn create_version(router: &MultiServiceRouter, version: &str) -> Answer {
    call(
        router,
        "POST",
        &format!("{RUNTIME_PREFIX}/{RUNTIME}/versions"),
        Some(json!({ "Name": version, "ImageUri": format!("registry/image:{version}") })),
    )
    .await
}

/// `CreateRuntimeAlias` for `ALIAS`, pointing at `version`.
async fn create_alias(router: &MultiServiceRouter, version: &str) -> Answer {
    call(
        router,
        "POST",
        &format!("{RUNTIME_PREFIX}/{RUNTIME}/aliases"),
        Some(json!({ "Name": ALIAS, "RuntimeVersion": version })),
    )
    .await
}

/// `GetRuntimeVersion` / `GetRuntimeAlias`, whichever `uri` names.
async fn read(router: &MultiServiceRouter, uri: &str) -> Answer {
    call(router, "GET", uri, None).await
}

/// The URI of `ALIAS` under `RUNTIME`.
fn alias_uri() -> String {
    format!("{RUNTIME_PREFIX}/{RUNTIME}/aliases/{ALIAS}")
}

/// The URI of `version` under `RUNTIME`.
fn version_uri(version: &str) -> String {
    format!("{RUNTIME_PREFIX}/{RUNTIME}/versions/{version}")
}

/// Assert `answer` carries `status`, naming `what`.
fn assert_status(case: &str, what: &str, answer: &Answer, status: u16) {
    assert_eq!(
        answer.status, status,
        "case {case:?}: {what} must answer HTTP {status}, got {} with {:?}",
        answer.status, answer.body
    );
}

/// What the row reports about its resource: the member the transition moves, or the HTTP status
/// when the resource is no longer there — the outcome a deletion's window reaches.
fn reported(answer: &Answer, pointer: &str) -> String {
    if answer.status < 300 {
        text(&answer.body, pointer)
    } else {
        format!("HTTP {}", answer.status)
    }
}

/// Bring the row's resource to the point its starting call needs, leaving the clock owing
/// nothing: each wait is the harness's poll for the condition.
async fn prepare(router: &MultiServiceRouter, owed: Owed, case: &str) {
    match owed {
        Owed::ConnectorProvisioning => {}
        Owed::ConnectorUpdate | Owed::ConnectorDeletion => {
            let created = create(router, minimal_create(CONNECTOR)).await;
            assert_status(case, "the create the row starts from", &created, 202);
            // Both calls under test are stated over an ACTIVE connector.
            provisioned(router, CONNECTOR).await;
        }
        Owed::RuntimeVersionCreation => {
            let created = create_runtime(router).await;
            assert_status(case, "the runtime the row starts from", &created, 202);
        }
        Owed::RuntimeAliasCreation => {
            let created = create_runtime(router).await;
            assert_status(case, "the runtime the row starts from", &created, 202);
            let version = create_version(router, FIRST_VERSION).await;
            assert_status(case, "the version the alias points at", &version, 201);
            active(router, &version_uri(FIRST_VERSION), case).await;
        }
        Owed::RuntimeAliasUpdate => {
            let created = create_runtime(router).await;
            assert_status(case, "the runtime the row starts from", &created, 202);
            for version in [FIRST_VERSION, SECOND_VERSION] {
                let answer = create_version(router, version).await;
                assert_status(case, "a version the alias can point at", &answer, 201);
                active(router, &version_uri(version), case).await;
            }
            let alias = create_alias(router, FIRST_VERSION).await;
            assert_status(case, "the alias the row updates", &alias, 201);
            active(router, &alias_uri(), case).await;
        }
    }
}

/// The resource `uri` names once the clock has settled it: the convergence this suite is
/// about, polled for as a condition.
async fn active(router: &MultiServiceRouter, uri: &str, case: &str) -> Answer {
    poll_until(
        &format!("case {case:?}: {uri} reaches ACTIVE"),
        move || read(router, uri),
        |answer| answer.status == 200 && text(&answer.body, "/State") == "ACTIVE",
    )
    .await
}

/// Make the call that starts the row's work, and assert it was accepted.
async fn start(router: &MultiServiceRouter, owed: Owed, case: &str) {
    let (answer, status) = match owed {
        Owed::ConnectorProvisioning => (create(router, minimal_create(CONNECTOR)).await, 202),
        Owed::ConnectorUpdate => (
            update(
                router,
                CONNECTOR,
                json!({ "Configuration": vpc_egress(&[UPDATED_SUBNET], &[], None, None) }),
            )
            .await,
            202,
        ),
        Owed::ConnectorDeletion => (delete(router, CONNECTOR).await, 202),
        Owed::RuntimeVersionCreation => (create_version(router, FIRST_VERSION).await, 201),
        Owed::RuntimeAliasCreation => (create_alias(router, FIRST_VERSION).await, 201),
        Owed::RuntimeAliasUpdate => (
            call(
                router,
                "PUT",
                &alias_uri(),
                Some(json!({ "RuntimeVersion": SECOND_VERSION })),
            )
            .await,
            200,
        ),
    };
    assert_status(case, "the call that starts the work", &answer, status);
    let (pointer, transient, _) = expected(owed);
    assert_eq!(
        reported(&answer, pointer),
        transient,
        "case {case:?}: the call that starts the work carries the transient at {pointer} in its \
         own answer, got {:?}",
        at(&answer.body, pointer)
    );
}

/// Read the row's resource back, through the operation a client watches it with.
async fn probe(router: &MultiServiceRouter, owed: Owed) -> Answer {
    match owed {
        Owed::ConnectorProvisioning | Owed::ConnectorUpdate | Owed::ConnectorDeletion => {
            get(router, CONNECTOR).await
        }
        Owed::RuntimeVersionCreation => read(router, &version_uri(FIRST_VERSION)).await,
        Owed::RuntimeAliasCreation | Owed::RuntimeAliasUpdate => read(router, &alias_uri()).await,
    }
}

/// The operation that reports EVERY record of the row's family at once —
/// `ListNetworkConnectors` for a connector row, `ListRuntimes` for a runtime one — which is the
/// call that materialises what the clock owes the whole family rather than one record.
async fn sweeping_read(router: &MultiServiceRouter, owed: Owed) -> Answer {
    match owed {
        Owed::ConnectorProvisioning | Owed::ConnectorUpdate | Owed::ConnectorDeletion => {
            list(router, "").await
        }
        _ => read(router, RUNTIME_PREFIX).await,
    }
}

/// What the row's probe reports: the member the transition moves, the value it carries while
/// the work is in flight, and the value the work reaches.
fn expected(owed: Owed) -> (&'static str, &'static str, &'static str) {
    match owed {
        Owed::ConnectorProvisioning => ("/State", "PENDING", "ACTIVE"),
        // The status of the update in flight, which is the member the model says transitions.
        Owed::ConnectorUpdate => ("/LastUpdateStatus", "InProgress", "Successful"),
        // The outcome of a deletion's window is that the identifier names nothing, which the
        // read answers `ResourceNotFoundException` (HTTP 404) for.
        Owed::ConnectorDeletion => ("/State", "DELETING", "HTTP 404"),
        Owed::RuntimeVersionCreation | Owed::RuntimeAliasCreation => {
            ("/State", "CREATING", "ACTIVE")
        }
        Owed::RuntimeAliasUpdate => ("/State", "UPDATING", "ACTIVE"),
    }
}

/// RULE: every transition a call of this control plane arms falls due after that call, no sooner
/// than the requests a client sends next ([`STAYS_OPEN_FOR`]) and inside the budget the
/// documented poll gives it ([`CLOSES_WITHIN`]), so the work is in flight to whatever reaches the
/// record inside that window and the documented poll still converges on the value it reaches.
///
/// The window a row asserts is read off the record ([`owed_due_instants`]) and the look that has
/// to find the work still in flight is taken with that instant held open
/// ([`owed_changes_held_open`]), so neither half is decided by how long the host took between
/// two calls; the instants are put back exactly where the service armed them before the
/// convergence half, which therefore runs with nothing arranged.
#[tokio::test]
async fn every_transition_a_call_arms_falls_due_inside_a_client_poll_window() {
    for owed in EVERY_OWED {
        let case = format!("{owed:?}");
        let (router, engine) = emulator_with_engine();
        prepare(&router, owed, &case).await;
        let settled = owed_due_instants(&engine);
        assert!(
            settled.is_empty(),
            "case {case:?}: the row's setup must leave the clock owing nothing before the call \
             under test, but it still owes {settled:?}"
        );

        let started = SystemTime::now();
        start(&router, owed, &case).await;

        // What the call armed, read off the record: the arithmetic the service did, not a span
        // anything measured.
        let armed = owed_due_instants(&engine);
        assert!(
            !armed.is_empty(),
            "case {case:?}: the call under test must leave the clock a transition to owe, but \
             the store carries none"
        );
        for (what, due) in &armed {
            // Rule 1 off the record: what the call armed is owed FORWARD from it, so the
            // instant lies strictly ahead of the call rather than at or before it. The span
            // between the two is the service's arithmetic; nothing here times it.
            assert!(
                *due > started,
                "case {case:?}: the transition of {what} must fall due AFTER the call that \
                 armed it, but it is owed {:?} before it",
                started.duration_since(*due).unwrap_or_default()
            );
            let ahead = due.duration_since(started).unwrap_or_default();
            assert!(
                ahead <= CLOSES_WITHIN,
                "case {case:?}: the transition of {what} must fall due inside a window the \
                 documented poll cannot outlast (at most {CLOSES_WITHIN:?} past the call that \
                 armed it), but it is owed {ahead:?} after it"
            );
            // Rule 2 off the record: the window is still open to the requests the client sends
            // after the one that armed the work, which is what makes the transient, and the
            // refusals stated over it, observable at all.
            assert!(
                ahead >= STAYS_OPEN_FOR,
                "case {case:?}: the transition of {what} must leave the window open across the \
                 requests a client sends next (at least {STAYS_OPEN_FOR:?} past the call that \
                 armed it), but it is owed {ahead:?} after it"
            );
        }

        // Half one: the window is open to whatever reaches the record inside it, so the
        // transient is a value the reads report and not only the starting call's own answer.
        // The record keeps that transient until a call settles it, so the look is taken with
        // the instant the record carries held open: what it finds follows the record rather
        // than how fast the host got this request in.
        let held = owed_changes_held_open(&engine);
        assert_eq!(
            held,
            armed.len(),
            "case {case:?}: holding the owed changes open must move every instant the store \
             carries, and it carries {armed:?}"
        );
        let (pointer, transient, reached) = expected(owed);
        let next = probe(&router, owed).await;
        assert_eq!(
            reported(&next, pointer),
            transient,
            "case {case:?}: a report taken inside the window must still carry the work in flight \
             at {pointer}, got {} with {:?}",
            next.status,
            next.body
        );

        // Half two: the documented loop converges on what the work reached, with nothing
        // arranged and no call that brings it forward — every instant is back exactly where the
        // service armed it, so the convergence is the service's own arithmetic.
        let released = owed_changes_released(&engine);
        assert_eq!(
            released, held,
            "case {case:?}: releasing the owed changes must put back every instant that was \
             held open"
        );
        let converged = poll_until(
            &format!("case {case:?}: {pointer} reaches {reached}"),
            || probe(&router, owed),
            |answer| reported(answer, pointer) == reached,
        )
        .await;
        assert_eq!(
            reported(&converged, pointer),
            reached,
            "case {case:?}: the poll must converge on {pointer} being {reached:?}, got {} with \
             {:?}",
            converged.status,
            converged.body
        );
    }
}

/// RULE: which value a report carries is decided by the DUE INSTANT the record carries and by
/// nothing else — not by how much of the wall clock has passed since the call that armed the
/// change, and not by how many calls reached the record in between. A change the clock does not
/// owe yet is reported in flight however often the record is read, including by the operation
/// that reports every record of its family at once; and the FIRST report at or after that
/// instant carries what the work reached, with no poll and no call to bring it forward.
///
/// This is the property every case that has to be on a named side of one of these windows rests
/// on — the half-one look above, and the sibling suites that move the instant their records
/// carry ([`crate::lifecycle_convergence`], `crate::state_roundtrip::runtime_tree`) — so it is
/// pinned here rather than assumed: a case arranged that way is decided by the record, which is
/// what keeps it from passing or failing by how fast the host runs.
///
/// The rows span every transition a call of this control plane arms, across both of this
/// service's resource families ([`EVERY_OWED`]), and each row looks several times with the
/// family-wide listing in between.
#[tokio::test]
async fn what_a_report_carries_follows_the_due_instant_and_not_elapsed_time() {
    for owed in EVERY_OWED {
        let case = format!("{owed:?}");
        let (router, engine) = emulator_with_engine();
        prepare(&router, owed, &case).await;
        start(&router, owed, &case).await;

        let held = owed_changes_held_open(&engine);
        assert!(
            held > 0,
            "case {case:?}: the call under test must leave the clock a change to owe, but the \
             store carries none"
        );

        let (pointer, transient, reached) = expected(owed);
        for look in 1..=3 {
            // The call that materialises what the clock owes the WHOLE family, which is the
            // strongest chance a read has to bring a change forward.
            let swept = sweeping_read(&router, owed).await;
            assert_eq!(
                swept.status,
                200,
                "case {case:?}: look {look}: the listing of the whole family must answer HTTP \
                 200, got {} with {:?}",
                swept.status,
                swept.body
            );
            let report = probe(&router, owed).await;
            assert_eq!(
                reported(&report, pointer),
                transient,
                "case {case:?}: look {look} at a change the clock does not owe yet must still \
                 carry the work in flight at {pointer}, got {} with {:?}",
                report.status,
                report.body
            );
        }

        // The instant decides it, and nothing else: the first report at or after it carries
        // what the work reached.
        let moved = owed_changes_fall_due_at(&engine, SystemTime::now() - ALREADY_DUE);
        assert_eq!(
            moved, held,
            "case {case:?}: the reads must have left every owed change standing, but {held} were \
             held open and {moved} are still owed"
        );
        let settled = probe(&router, owed).await;
        assert_eq!(
            reported(&settled, pointer),
            reached,
            "case {case:?}: the first report once the change falls due must carry what the work \
             reached at {pointer}, got {} with {:?}",
            settled.status,
            settled.body
        );
    }
}
