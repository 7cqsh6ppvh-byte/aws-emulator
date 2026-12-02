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
//! 1. The window is NEVER of zero length: the record carries the transient and answers it to
//!    whatever reaches it inside the window — the probe each row takes next does — which is
//!    what makes the transient a state the reads report and the refusals the model states over
//!    it reachable.
//! 2. The window is SHORT: the instant the record carries is no further ahead than
//!    [`closes_within`] allows for its kind of work, so the documented loop converges on the
//!    look it takes next instead of expiring against a transient.
//!
//! A deletion a CALLER scheduled is a different thing and is not a row here: the runtime
//! family's `Delete…` executes after the `RecoveryWindowInDays` the request named, a duration
//! the caller chose, which keeps its value.
//!
//! The rows span what the rule generalises over: WHICH transition, started by WHICH call, on
//! WHICH of this service's two resource families. Each row reads the armed instant off the
//! store, so what is asserted is the arithmetic the service itself did rather than how long
//! anything took to run; every wait is the harness's poll for the CONDITION.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::json;
use service_com_amazonaws_lambdacore_lambdacoreapiservice::state::service_state;
use smithy_server_runtime::MultiServiceRouter;

use crate::network_connector_lifecycle::{
    at, call, create, delete, emulator_with_engine, get, minimal_create, poll_until, provisioned,
    text, update, vpc_egress, Answer,
};

/// How far past the call that arms it the outcome of work that call STARTED may fall due.
///
/// The emulator's own window has no documented length — no document states how long AWS takes
/// to provision ENIs in a VPC — so what the rule fixes is its CEILING: the loop the
/// documentation prescribes has to converge, so the look a client takes after the call that
/// started the work must already report what that work reached, whatever interval that client
/// polls at. The window therefore has to be closed by the time the client's NEXT REQUEST
/// arrives, and a request round trip is tens of milliseconds, so a tenth of a second is the
/// order the ceiling sits at: anything wider is a window a client's poll can outlast. This is
/// the one tight limit in the suite; every other wait here is the harness's generous poll for
/// the condition.
const CLOSES_WITHIN: Duration = Duration::from_millis(100);

/// The same ceiling for a deletion's cleanup, the one window the model states a behaviour OVER:
/// `DeleteNetworkConnector` is `idempotent: true` and "calling delete on a connector that is
/// already deleting or has been deleted succeeds without error", so the repeat that succeeds is
/// the one arriving while the record is still there and the window needs a length a caller can
/// reach. Its ceiling is therefore a client's poll BUDGET rather than a request: a client that
/// polls for "subsequent calls to GetNetworkConnector return `ResourceNotFoundException`" still
/// has to see the record go, so the cleanup may not outlast the loop either.
const DELETION_CLOSES_WITHIN: Duration = Duration::from_secs(1);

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

/// How far past the call that armed it the row's transition may fall due: a window nothing is
/// stated over has to be closed by the client's next request ([`CLOSES_WITHIN`]), while the
/// deletion the model states its idempotent repeat over keeps the longer ceiling
/// ([`DELETION_CLOSES_WITHIN`]).
fn closes_within(owed: Owed) -> Duration {
    match owed {
        Owed::ConnectorDeletion => DELETION_CLOSES_WITHIN,
        _ => CLOSES_WITHIN,
    }
}

/// RULE: every transition a call of this control plane arms falls due after that call and
/// inside the window its kind allows ([`closes_within`]), so the work is in flight to whatever
/// reaches the record inside that window and the documented poll still converges on the value
/// it reaches.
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
            assert!(
                *due >= started,
                "case {case:?}: the transition of {what} cannot fall due before the call that \
                 armed it, but it is owed {:?} before it",
                started.duration_since(*due).unwrap_or_default()
            );
            let ahead = due.duration_since(started).unwrap_or_default();
            let ceiling = closes_within(owed);
            assert!(
                ahead <= ceiling,
                "case {case:?}: the transition of {what} must fall due inside a window the \
                 documented poll cannot outlast (at most {ceiling:?} past the call that armed \
                 it), but it is owed {ahead:?} after it"
            );
        }

        // Half one: the window is open to whatever reaches the record inside it, so the
        // transient is a value the reads report and not only the starting call's own answer.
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
        // arranged and no call that brings it forward.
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
