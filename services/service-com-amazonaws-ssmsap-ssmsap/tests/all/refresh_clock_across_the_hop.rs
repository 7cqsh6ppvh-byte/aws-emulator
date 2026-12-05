// SPDX-License-Identifier: CC0-1.0

//! WHICH INSTANT a call that awaits another service settles this service's store at.
//!
//! RULE under test: a handler reads the clock at the instant its own store access happens —
//! under the store guard, after every cross-service hop it awaits — so the instant it
//! materialises the changes the clock already owes at, and the instants it stamps the work
//! it files with, are the instant the store was reached and never an older reading. Two
//! things follow, and both are asserted below: a change that fell due while the hop was in
//! flight is materialised by this call exactly as it is by every other call of this service
//! made at that instant (`RegionState::settle`), and the work the call files is dated from
//! the store write, so the transient state a caller is meant to observe straight after the
//! call is still ahead of it rather than already over.
//!
//! `StartApplicationRefresh` is the call driven here because it is the one that awaits a
//! hop before settling. Every case goes through the real router, so the restJson1 routing,
//! the boundary constraint walk, the handler and the response serialization all run exactly
//! as they do in the emulator binary.
//!
//! The rows span what the rule generalises over: WHAT the clock owed the application while
//! the hop was in flight — the next status each asynchronous call of this service leaves
//! outstanding (a registration, a start, a stop), and nothing at all.
//!
//! The hop window is a RENDEZVOUS, not a duration: the owner of the instances is mounted
//! behind a stand-in that reports when the discovery hop reaches it and holds it there
//! until this test lets it go, so the test does its work strictly inside the window on any
//! machine. Nothing here sleeps for an instant to pass or measures how long anything took.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use serde_json::{json, Value};
use service_com_amazonaws_ssmsap_ssmsap::state::{
    service_state, ComAmazonawsSsmsapSsmsapState, StoredOperation, APPLICATION_STATUS_ACTIVATED,
    APPLICATION_STATUS_STOPPED, DISCOVERY_STATUS_REGISTERING, DISCOVERY_STATUS_SUCCESS,
    OPERATION_STATUS_INPROGRESS, OPERATION_TYPE_START_APPLICATION_REFRESH, TRANSITION_SPAN,
};
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, ErasedServiceDefinition, MultiServiceRouter, OperationContext,
    ServerHttpProtocol, Service,
};

use crate::application_lifecycle::{dispatch, is_operation_id, valid_registration, Reply, REGION};

/// The application every row registers; one row per application, each on its own emulator.
const APPLICATION_ID: &str = "HDB";

/// How long the test waits for a condition: the registration the clock owes an application,
/// and the arrival of the held hop.
///
/// Generous on purpose: every wait below looks again for the CONDITION rather than for an
/// instant to pass, so this is only the deadline that stops a broken build waiting forever.
/// It pins nothing about how fast the host runs.
fn wait_budget() -> Duration {
    TRANSITION_SPAN + Duration::from_secs(60)
}

/// How long each poll of a change the clock owes waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The rendezvous the held discovery hop and the test meet at.
///
/// The rule is about which instant the handler reads the clock at RELATIVE to the hop it
/// awaits, so the test has to act strictly inside that hop's window: the hop reports that it
/// has arrived and waits there until the test releases it, and the test waits for that
/// report before it does anything. Both sides wait for the other's flag — nothing sleeps
/// and nothing is timed — so the ordering is identical on a fast host and a loaded one.
#[derive(Debug, Default)]
struct HopGate {
    /// Whether the hop is to be held at all: the setup's own hops run through
    /// untouched, and only the one the refresh under test makes is held.
    armed: AtomicBool,
    /// Set by the hop when it reaches the gate.
    arrived: AtomicBool,
    /// Set by the test when the hop may go on.
    released: AtomicBool,
}

impl HopGate {
    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    fn is_armed(&self) -> bool {
        self.armed.load(Ordering::SeqCst)
    }

    /// The hop's side: report the arrival, then wait to be let go.
    async fn hold(&self) {
        self.arrived.store(true, Ordering::SeqCst);
        while !self.released.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    }

    /// The test's side: wait until the hop is being held.
    async fn await_arrival(&self, case: &str) {
        let deadline = Instant::now() + wait_budget();
        while !self.arrived.load(Ordering::SeqCst) {
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the refresh must reach the discovery hop"
            );
            tokio::task::yield_now().await;
        }
    }

    fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
    }
}

/// The owner of the application's Amazon EC2 instances, mounted beside this service with
/// the discovery hop into it HELD at the gate.
///
/// It is the real EC2 service: its own model-derived half is what claims the hop and names
/// its protocol, so the request this service's client sends is routed exactly as it is with
/// EC2 mounted plainly. What the stand-in adds is the hold, and the answer the hop gets
/// while the gate is armed: the framework's own refusal for a request that named no
/// operation of that service, which says nothing about any instance — so the discovery is
/// left unjudged, exactly as it is for a hop that reached no service that could answer it,
/// and so is the discovery of the registration each row's setup makes, whose hop the gate
/// does not claim at all. Every row therefore turns on the clock alone and on nothing the
/// re-discovery found.
struct HeldEc2 {
    inner: service_com_amazonaws_ec2_amazonec2::EmulatedService<engine::InMemoryEngine>,
    gate: Arc<HopGate>,
}

impl Service for HeldEc2 {
    fn definition(&self) -> &dyn ErasedServiceDefinition {
        self.inner.definition()
    }

    fn can_handle(&self, parts: &http::request::Parts) -> bool {
        // Only the held hop is claimed. A hop made while the gate is not armed reaches no
        // claimant, which is the "the owner could not be asked" case this service leaves a
        // discovery unjudged for.
        self.gate.is_armed() && self.inner.can_handle(parts)
    }

    fn override_protocol(&self) -> Option<&dyn ServerHttpProtocol> {
        self.inner.override_protocol()
    }

    fn override_operation(&self, _req: &RtRequest) -> Option<&dyn ErasedOperation> {
        Some(self as &dyn ErasedOperation)
    }
}

impl ErasedOperation for HeldEc2 {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        _ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            self.gate.hold().await;
            // Read, used and dropped after the hold: `&dyn ErasedServiceDefinition` is not
            // `Sync`, so holding it across the await above would make this future non-`Send`.
            svc.definition().routing_error_response(req)
        })
    }
}

/// This service and the owner of its instances on ONE engine, with the discovery hop held.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
    gate: Arc<HopGate>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let gate = Arc::new(HopGate::default());
        let mut router = MultiServiceRouter::new();
        router.register_service(
            service_com_amazonaws_ssmsap_ssmsap::EmulatedService::new(Arc::clone(&engine)),
        );
        router.register_service(HeldEc2 {
            inner: service_com_amazonaws_ec2_amazonec2::EmulatedService::new(Arc::clone(&engine)),
            gate: Arc::clone(&gate),
        });
        Self {
            router,
            engine,
            gate,
        }
    }

    /// One call to this service's [`REGION`] endpoint, over the wire every other suite of
    /// this target drives.
    async fn send(&self, path: &str, body: Value) -> Reply {
        dispatch(&self.router, "POST", REGION, path, Some(body)).await
    }

    /// Read the store the mounted service reads, WITHOUT settling it: a snapshot taken here
    /// reports what the call under test wrote, whatever the clock has owed since.
    fn with_state(&self, read: impl FnOnce(&mut ComAmazonawsSsmsapSsmsapState)) {
        let state = service_state(&*self.engine).expect("the mounted service's own store");
        let mut state = state.lock();
        read(&mut state);
    }

    async fn register(&self, case: &str, id: &str) {
        let reply = self
            .send("/register-application", valid_registration(id, "HANA"))
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected 200 from RegisterApplication, got {reply:?}"
        );
    }

    async fn read_application(&self, id: &str) -> Reply {
        self.send("/get-application", json!({"ApplicationId": id}))
            .await
    }

    /// Wait until the registration of `id` has settled: the application is activated and
    /// discovered, so a control call made on it is not refused for work already in flight.
    async fn await_registered(&self, case: &str, id: &str) {
        let deadline = Instant::now() + wait_budget();
        loop {
            let reply = self.read_application(id).await;
            if (reply.app_str("Status"), reply.app_str("DiscoveryStatus"))
                == (APPLICATION_STATUS_ACTIVATED, DISCOVERY_STATUS_SUCCESS)
            {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the registration of {id} must settle, it reports {reply:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Ask for a refresh of `id` and, while its discovery hop is held, do `inside` — then
    /// let the hop go. Answers the refresh's own reply and the instant the hop was released
    /// at, which is an instant the handler's own store access is at or after.
    async fn refresh_across_the_hop(
        &self,
        case: &str,
        id: &str,
        inside: impl FnOnce(),
    ) -> (Reply, SystemTime) {
        self.gate.arm();
        let refresh = self.send(
            "/start-application-refresh",
            json!({"ApplicationId": id}),
        );
        let inside_the_window = async {
            self.gate.await_arrival(case).await;
            inside();
            let released_at = SystemTime::now();
            self.gate.release();
            released_at
        };
        tokio::join!(refresh, inside_the_window)
    }
}

/// What the refresh wrote, read off the store without settling it.
#[derive(Debug)]
struct Written {
    /// The `ApplicationStatus` the application holds: the one the change the clock owed it
    /// moved it to, materialised by the refresh itself.
    status: String,
    /// The `ApplicationDiscoveryStatus` the refresh assigned.
    discovery_status: String,
    /// When the application's record last changed.
    last_updated: SystemTime,
    /// When the next discovery result the refresh filed falls due.
    due_at: SystemTime,
    /// The refresh's own operation record.
    record: StoredOperation,
}

/// What the clock owed the application while the discovery hop was in flight.
#[derive(Debug, Clone, Copy)]
enum Owed {
    /// Nothing: the application is settled when the refresh is asked for.
    Nothing,
    /// The outcome of its own registration, which the setup does not wait out.
    Registration,
    /// The next status a `StartApplication` left outstanding.
    Start,
    /// The next status a `StopApplication` left outstanding.
    Stop,
}

impl Owed {
    /// The path of the call that leaves the change outstanding, and nothing for the row
    /// that leaves none.
    fn filed_by(self) -> Option<&'static str> {
        match self {
            Owed::Nothing | Owed::Registration => None,
            Owed::Start => Some("/start-application"),
            Owed::Stop => Some("/stop-application"),
        }
    }
}

/// One refresh asked for across the hop, and what the clock owed the application meanwhile.
#[derive(Debug)]
struct Row {
    case: &'static str,
    owed: Owed,
    /// The `ApplicationStatus` the application reports once the owed change has been
    /// materialised — which is what the refresh must report it in, because it settles the
    /// store at the instant it reaches it.
    settled_status: &'static str,
}

/// The rows: every change an asynchronous call of this service leaves outstanding, and the
/// application that has none. A deregistration leaves none either: it ends the registration
/// as it is accepted, so there is no application left to refresh.
const ROWS: &[Row] = &[
    Row {
        case: "nothing owed",
        owed: Owed::Nothing,
        settled_status: APPLICATION_STATUS_ACTIVATED,
    },
    Row {
        case: "the outcome of the application's own registration",
        owed: Owed::Registration,
        settled_status: APPLICATION_STATUS_ACTIVATED,
    },
    Row {
        case: "the outcome of a start",
        owed: Owed::Start,
        settled_status: APPLICATION_STATUS_ACTIVATED,
    },
    Row {
        case: "the outcome of a stop",
        owed: Owed::Stop,
        settled_status: APPLICATION_STATUS_STOPPED,
    },
];

/// What the refresh wrote for `id`, and the record it filed, read in ONE store snapshot.
///
/// The store is read rather than driven over the wire for exactly the instants no API of
/// this service reports — when the next discovery result falls due, and when the record's
/// outcome does — and for the transient values a reporting call would settle out from under
/// the assertion. Everything a read of this service does report is asserted over the wire
/// beside it.
fn written(emulator: &Emulator, case: &str, id: &str) -> Written {
    let mut written = None;
    emulator.with_state(|state| {
        let region = state.region(REGION);
        let application = region
            .applications
            .get(id)
            .unwrap_or_else(|| panic!("case {case:?}: the application {id} must be registered"));
        let pending = application
            .pending
            .as_ref()
            .unwrap_or_else(|| panic!("case {case:?}: the refresh must file its own change"));
        let record = region
            .operations
            .values()
            .find(|record| record.op_type == OPERATION_TYPE_START_APPLICATION_REFRESH)
            .unwrap_or_else(|| panic!("case {case:?}: the refresh must file its own record"))
            .clone();
        written = Some(Written {
            status: application.status.clone(),
            discovery_status: application.discovery_status.clone(),
            last_updated: application.last_updated,
            due_at: pending.due_at,
            record,
        });
    });
    written.expect("the snapshot above")
}

/// RULE: the refresh settles the store at the instant it reaches it — after the discovery
/// hop it awaits — so a change that fell due while that hop was in flight is materialised by
/// this call, and everything the call then files is dated from that same instant.
#[tokio::test]
async fn a_refresh_settles_the_store_at_the_instant_it_reaches_it() {
    for row in ROWS {
        let case = row.case;
        let emulator = Emulator::new();
        emulator.register(case, APPLICATION_ID).await;
        if !matches!(row.owed, Owed::Registration) {
            emulator.await_registered(case, APPLICATION_ID).await;
        }
        if let Some(path) = row.owed.filed_by() {
            let filed = emulator
                .send(path, json!({"ApplicationId": APPLICATION_ID}))
                .await;
            assert_eq!(
                filed.status, 200,
                "case {case:?}: expected 200 from {path}, got {filed:?}"
            );
        }

        // Inside the hop's window, the change the clock owes the application is brought
        // due. The due instant is MOVED rather than waited out — every asynchronous call of
        // this service places it one `TRANSITION_SPAN` out, which no test can outrun
        // deterministically — and nothing else about the application is touched: what is
        // outstanding here is what the call above filed, and everything asserted below is
        // the service's own answer.
        let bring_due = || {
            if matches!(row.owed, Owed::Nothing) {
                return;
            }
            emulator.with_state(|state| {
                let application = state
                    .region_entry(REGION)
                    .applications
                    .get_mut(APPLICATION_ID)
                    .expect("the application registered above");
                let pending = application
                    .pending
                    .as_mut()
                    .expect("the call above left a change outstanding");
                pending.due_at = SystemTime::now();
            });
        };
        let (refreshed, released_at) = emulator
            .refresh_across_the_hop(case, APPLICATION_ID, bring_due)
            .await;

        // The change the clock owed is one this call materialised, so the refresh is served
        // rather than refused for work in flight on an application every other call of this
        // service reports as settled.
        assert_eq!(
            refreshed.status, 200,
            "case {case:?}: a change that fell due while the hop was in flight is \
             materialised by the refresh, so it is served, got {refreshed:?}"
        );
        let record_id = refreshed
            .member("OperationId")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: expected an OperationId, got {refreshed:?}"))
            .to_string();
        assert!(
            is_operation_id(&record_id),
            "case {case:?}: the OperationId must be the modelled UUID form, got {record_id:?}"
        );

        let written = written(&emulator, case, APPLICATION_ID);
        assert_eq!(
            (written.status.as_str(), written.discovery_status.as_str()),
            (row.settled_status, DISCOVERY_STATUS_REGISTERING),
            "case {case:?}: the refresh reports the application in the status the owed \
             change moved it to, discovering again, got {written:?}"
        );

        // Everything the refresh filed is dated from the store write, so the transient state
        // it put the application in is still ahead of the instant the hop returned rather
        // than already over: the next discovery result, and this record's own outcome, fall
        // due a whole `TRANSITION_SPAN` after that instant.
        let earliest_due = released_at + TRANSITION_SPAN;
        assert!(
            written.due_at >= earliest_due,
            "case {case:?}: the next discovery result must fall due no earlier than one \
             TRANSITION_SPAN after the hop returned, got {written:?}"
        );
        assert!(
            written.last_updated >= released_at,
            "case {case:?}: the application's record is stamped with the instant of the \
             store write, got {written:?}"
        );
        assert_eq!(
            (written.record.id.as_str(), written.record.status.as_str()),
            (record_id.as_str(), OPERATION_STATUS_INPROGRESS),
            "case {case:?}: the record the call handed out is the one it filed, and the \
             work it tracks is still running, got {written:?}"
        );
        assert!(
            written.record.start_time >= released_at,
            "case {case:?}: the record starts at the instant of the store write, got \
             {written:?}"
        );
        assert!(
            written.record.terminal_due_at >= earliest_due,
            "case {case:?}: the record's outcome must fall due no earlier than one \
             TRANSITION_SPAN after the hop returned, got {written:?}"
        );

        // The same thing over the wire: the application every reader sees is the one the
        // owed change moved it to, and the record the call handed out resolves.
        let read_back = emulator.read_application(APPLICATION_ID).await;
        assert_eq!(
            (read_back.status, read_back.app_str("Status")),
            (200, row.settled_status),
            "case {case:?}: every reader reports the application in the status the owed \
             change moved it to, got {read_back:?}"
        );
        let record = emulator
            .send("/get-operation", json!({"OperationId": record_id}))
            .await;
        assert_eq!(
            (record.status, record.op_str("Type")),
            (200, OPERATION_TYPE_START_APPLICATION_REFRESH),
            "case {case:?}: the record of the refresh resolves, got {record:?}"
        );
    }
}
