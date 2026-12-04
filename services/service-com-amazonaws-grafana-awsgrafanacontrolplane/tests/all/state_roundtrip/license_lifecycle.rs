// SPDX-License-Identifier: CC0-1.0

//! A licence change against a workspace whose OWN lifecycle is still in flight, end to end
//! over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! THE RULE UNDER TEST: an accepted licence call writes the workspace's licence record and
//! leaves a lifecycle the service has ALREADY accepted exactly where it was — the workspace
//! keeps the status it reports and the change the clock owes it at the instant that earlier
//! call set, so it never reports a status it was never in and the change it was owed is
//! never deferred. Only a workspace resting in a settled status takes the status and the
//! transition the licence work itself names.
//!
//! The table spans what the rule generalises over: the in-flight status the workspace is in
//! (every value of `IN_FLIGHT_WORKSPACE_STATUSES`, each reached through the call that leaves
//! it there, `CREATING` through the create itself), crossed with the licence call
//! (`AssociateLicense` for each value of the model's `LicenseType`, and
//! `DisassociateLicense`) — and, in the contrast case, the same calls against a workspace
//! the clock has settled, which DO take their own place in the lifecycle.
//!
//! The clock is HELD after the call that starts the lifecycle — the instant the change it
//! owes falls due is pushed out, leaving the status and the owed change exactly as that call
//! wrote them — so no case races [`LIFECYCLE_TRANSITION`] for a transient status; it is then
//! released and the workspace polled until the lifecycle has finished on its own.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::ops::types::LICENSE_TYPE_VALUES;
use service_com_amazonaws_grafana_awsgrafanacontrolplane::state::{
    service_state, OwedChange, IN_FLIGHT_WORKSPACE_STATUSES, LIFECYCLE_TRANSITION,
    WORKSPACE_ACTIVE, WORKSPACE_CREATING, WORKSPACE_DELETING, WORKSPACE_UPDATING,
    WORKSPACE_UPGRADING, WORKSPACE_VERSION_UPDATING,
};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service: it is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/grafana/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The two values the model's `LicenseType` admits, named here so a row can read each one
/// off the catalogue. Source: `smithy_query(query="shape",shape="LicenseType")`, mirrored by
/// [`LICENSE_TYPE_VALUES`] and asserted against it in
/// [`the_rows_cover_every_license_type_the_model_admits`].
const ENTERPRISE: &str = "ENTERPRISE";
const ENTERPRISE_FREE_TRIAL: &str = "ENTERPRISE_FREE_TRIAL";

/// A Grafana Labs token well within `GrafanaToken`'s published length bounds
/// (`@length(min: 1, max: 36)`): the full enterprise licence is refused without one.
/// Source: `smithy_query(query="operation",operation="AssociateLicense")`.
const GRAFANA_TOKEN: &str = "glc-workspace-token-0007";

/// The version the fixture workspace runs, and the newer one a configuration update moves it
/// to — what leaves a workspace `VERSION_UPDATING`. Source: the catalogue `ListVersions`
/// publishes.
const FIXTURE_GRAFANA_VERSION: &str = "9.4";
const NEWER_GRAFANA_VERSION: &str = "10.4";

/// How long a case waits for something the clock owes a workspace before giving up, and how
/// often it looks again. Nothing asserts on how long it actually took.
const CLOCK_DEADLINE: Duration = LIFECYCLE_TRANSITION.saturating_mul(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How far out [`hold_the_clock`] pushes what the clock owes a workspace: far beyond
/// anything any case below waits for, so no read materialises it.
const CLOCK_HOLD: Duration = Duration::from_secs(3_600);

/// The emulator under test: the router a client talks to, beside the one shared engine its
/// handlers write through, so a case can read the state back as stored.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    Emulator { router, engine }
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The `workspace` member a workspace operation answers with.
    fn workspace(&self) -> &Value {
        &self.body["workspace"]
    }

    /// That workspace's reported `status`.
    fn workspace_status(&self) -> &str {
        self.workspace()["status"].as_str().unwrap_or_default()
    }

    /// That workspace's reported `licenseType`, or `None` when it holds no licence.
    fn license_type(&self) -> Option<String> {
        self.workspace()["licenseType"].as_str().map(str::to_string)
    }
}

async fn control(emulator: &Emulator, method: &str, uri: &str, body: Option<Value>) -> Answer {
    control_with_headers(emulator, method, uri, body, &[]).await
}

/// Like [`control`], carrying the extra `headers` an operation's `@httpHeader` members
/// travel in.
async fn control_with_headers(
    emulator: &Emulator,
    method: &str,
    uri: &str,
    body: Option<Value>,
    headers: &[(&str, &str)],
) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "grafana.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_EU_WEST_1);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = emulator.router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

async fn describe(emulator: &Emulator, id: &str) -> Answer {
    control(emulator, "GET", &format!("/workspaces/{id}"), None).await
}

/// Create a workspace running [`FIXTURE_GRAFANA_VERSION`] and answer its id. The create is
/// accepted, not finished, so the workspace is `CREATING` when this returns.
async fn create_workspace(emulator: &Emulator, case: &str) -> String {
    let created = control(
        emulator,
        "POST",
        "/workspaces",
        Some(json!({
            "accountAccessType": "CURRENT_ACCOUNT",
            "permissionType": "CUSTOMER_MANAGED",
            "authenticationProviders": ["AWS_SSO"],
            "grafanaVersion": FIXTURE_GRAFANA_VERSION,
        })),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "case {case:?}: the fixture workspace must be created, got {} with {:?}",
        created.status, created.body
    );
    assert_eq!(
        created.workspace_status(),
        WORKSPACE_CREATING,
        "case {case:?}: an accepted create must leave the workspace {WORKSPACE_CREATING}, got \
         {:?}",
        created.body
    );
    created.workspace()["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateWorkspace must answer an id"))
        .to_string()
}

/// A workspace the clock has settled: created, then polled until it reports `ACTIVE`.
async fn active_workspace(emulator: &Emulator, case: &str) -> String {
    let id = create_workspace(emulator, case).await;
    await_status(emulator, &id, WORKSPACE_ACTIVE, case).await;
    id
}

/// Look again at the workspace `id` until it reports `status`, or the deadline passes: the
/// wait for something the clock owes, with nothing asserted about how long it took.
async fn await_status(emulator: &Emulator, id: &str, status: &str, case: &str) {
    let deadline = Instant::now() + CLOCK_DEADLINE;
    loop {
        let described = describe(emulator, id).await;
        if described.workspace_status() == status {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: workspace {id} never reached {status}, last read {} with {:?}",
            described.status,
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look again at the workspace `id` until it is gone, or the deadline passes.
async fn await_removed(emulator: &Emulator, id: &str, case: &str) {
    let deadline = Instant::now() + CLOCK_DEADLINE;
    loop {
        let described = describe(emulator, id).await;
        if described.status == 404 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: workspace {id} was never removed, last read {} with {:?}",
            described.status,
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Put the licence `license_type` on the stored workspace `id`.
///
/// Written straight into the store, not through `AssociateLicense`, so a removal row starts
/// from a workspace that HOLDS a licence without a second accepted call of its own moving
/// the lifecycle the row is about.
fn hold_license(emulator: &Emulator, id: &str, license_type: &str, case: &str) {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let mut store = state.lock();
    let workspace = store
        .workspaces
        .get_mut(id)
        .unwrap_or_else(|| panic!("case {case:?}: the store holds the workspace {id}"));
    workspace.license_type = Some(license_type.to_string());
}

/// What the clock owes the stored workspace `id`: the instant it falls due and the change it
/// makes then, beside the status the workspace reports now.
#[derive(Debug, PartialEq, Eq)]
struct Lifecycle {
    status: String,
    due: Option<SystemTime>,
    owed: Option<OwedChange>,
}

/// The lifecycle of the stored workspace `id`, as persisted.
fn lifecycle_of(emulator: &Emulator, id: &str, case: &str) -> Lifecycle {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let store = state.lock();
    let workspace = store
        .workspaces
        .get(id)
        .unwrap_or_else(|| panic!("case {case:?}: the store holds the workspace {id}"));
    Lifecycle {
        status: workspace.status.clone(),
        due: workspace.pending.as_ref().map(|pending| pending.due),
        owed: workspace.pending.as_ref().map(|pending| pending.owed.clone()),
    }
}

/// The `licenseType` the store holds for the workspace `id`, as persisted.
fn stored_license_type(emulator: &Emulator, id: &str, case: &str) -> Option<String> {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let store = state.lock();
    store
        .workspaces
        .get(id)
        .unwrap_or_else(|| panic!("case {case:?}: the store holds the workspace {id}"))
        .license_type
        .clone()
}

/// Hold the clock on the workspace `id`: push the instant the change it owes falls due far
/// enough out that no read below materialises it, leaving the status and the owed change
/// exactly as the accepted call wrote them — so a case asserting on a lifecycle that is IN
/// FLIGHT does not race [`LIFECYCLE_TRANSITION`] for it.
fn hold_the_clock(emulator: &Emulator, id: &str, case: &str) {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let mut store = state.lock();
    let workspace = store
        .workspaces
        .get_mut(id)
        .unwrap_or_else(|| panic!("case {case:?}: the store holds the workspace {id}"));
    let pending = workspace.pending.as_mut().unwrap_or_else(|| {
        panic!(
            "case {case:?}: an accepted change must leave the clock owing the workspace a \
             further change, got status {:?} and nothing pending",
            workspace.status
        )
    });
    pending.due = SystemTime::now() + CLOCK_HOLD;
}

/// Release the clock held by [`hold_the_clock`]: what it owes falls due from now on, so the
/// next read materialises it.
fn release_the_clock(emulator: &Emulator, id: &str) {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let mut store = state.lock();
    if let Some(workspace) = store.workspaces.get_mut(id) {
        if let Some(pending) = workspace.pending.as_mut() {
            pending.due = SystemTime::now();
        }
    }
}

/// How a row puts the workspace into the in-flight status it is about: the operation whose
/// `202` leaves it there.
#[derive(Debug, Clone, Copy)]
enum StartedBy {
    /// The create itself, which leaves the workspace `CREATING`.
    Create,
    Update,
    ConfigurationVersionUpdate,
    LicenseAssociation,
    Delete,
}

/// The licence call under test.
#[derive(Debug, Clone, Copy)]
enum LicenseCall {
    /// `AssociateLicense` for the licence named, carrying the Grafana Labs token the full
    /// enterprise licence requires.
    Associate(&'static str),
    /// `DisassociateLicense` for the licence named, on a workspace that holds it.
    Disassociate(&'static str),
}

impl LicenseCall {
    /// The licence the workspace holds once this call has been accepted.
    fn license_after(self) -> Option<&'static str> {
        match self {
            LicenseCall::Associate(license) => Some(license),
            LicenseCall::Disassociate(_) => None,
        }
    }

    /// The licence the workspace must HOLD for this call to have something to remove, which
    /// a removal row puts on it before the lifecycle under test starts.
    fn license_before(self) -> Option<&'static str> {
        match self {
            LicenseCall::Associate(_) => None,
            LicenseCall::Disassociate(license) => Some(license),
        }
    }
}

/// Make the licence call `call` against the workspace `id`.
async fn license_call(emulator: &Emulator, id: &str, call: LicenseCall) -> Answer {
    match call {
        LicenseCall::Associate(license) => {
            control_with_headers(
                emulator,
                "POST",
                &format!("/workspaces/{id}/licenses/{license}"),
                None,
                &[("grafana-token", GRAFANA_TOKEN)],
            )
            .await
        }
        LicenseCall::Disassociate(license) => {
            control(
                emulator,
                "DELETE",
                &format!("/workspaces/{id}/licenses/{license}"),
                None,
            )
            .await
        }
    }
}

/// Every licence call the rule covers: an association of each `LicenseType` the model
/// admits, and a removal.
fn license_calls() -> Vec<LicenseCall> {
    vec![
        LicenseCall::Associate(ENTERPRISE),
        LicenseCall::Associate(ENTERPRISE_FREE_TRIAL),
        LicenseCall::Disassociate(ENTERPRISE_FREE_TRIAL),
        LicenseCall::Disassociate(ENTERPRISE),
    ]
}

/// Every in-flight lifecycle the rule covers: one per value of
/// [`IN_FLIGHT_WORKSPACE_STATUSES`], with the call that leaves the workspace in it.
fn in_flight_lifecycles() -> Vec<(StartedBy, &'static str)> {
    vec![
        (StartedBy::Create, WORKSPACE_CREATING),
        (StartedBy::Update, WORKSPACE_UPDATING),
        (
            StartedBy::ConfigurationVersionUpdate,
            WORKSPACE_VERSION_UPDATING,
        ),
        (StartedBy::LicenseAssociation, WORKSPACE_UPGRADING),
        (StartedBy::Delete, WORKSPACE_DELETING),
    ]
}

/// Build a workspace left in the in-flight status `started_by` leaves behind, holding
/// `license_before` when the row names one, with the clock held so the lifecycle stays
/// exactly as the accepted call wrote it.
async fn in_flight_workspace(
    emulator: &Emulator,
    started_by: StartedBy,
    license_before: Option<&str>,
    case: &str,
) -> String {
    let id = match started_by {
        StartedBy::Create => create_workspace(emulator, case).await,
        _ => active_workspace(emulator, case).await,
    };
    let started = match started_by {
        StartedBy::Create => None,
        StartedBy::Update => Some((
            "PUT",
            format!("/workspaces/{id}"),
            Some(json!({ "workspaceDescription": "started-by-the-case" })),
        )),
        StartedBy::ConfigurationVersionUpdate => Some((
            "PUT",
            format!("/workspaces/{id}/configuration"),
            Some(json!({
                "configuration": "{\"started\":\"by-the-case\"}",
                "grafanaVersion": NEWER_GRAFANA_VERSION,
            })),
        )),
        StartedBy::LicenseAssociation => Some((
            "POST",
            format!("/workspaces/{id}/licenses/{ENTERPRISE_FREE_TRIAL}"),
            None,
        )),
        StartedBy::Delete => Some(("DELETE", format!("/workspaces/{id}"), None)),
    };
    if let Some((method, uri, body)) = started {
        let accepted = control(emulator, method, &uri, body).await;
        assert_eq!(
            accepted.status, 202,
            "case {case:?}: the lifecycle this row starts must be accepted, got {} with {:?}",
            accepted.status, accepted.body
        );
    }
    // After the lifecycle has started, so that a licence the row needs the workspace to
    // hold is the one it holds whatever the starting call wrote onto the record.
    if let Some(license) = license_before {
        hold_license(emulator, &id, license, case);
    }
    hold_the_clock(emulator, &id, case);
    id
}

/// THE RULE: a licence call against a workspace whose own lifecycle is still in flight
/// changes the licence and leaves that lifecycle — the status reported and the change the
/// clock owes, at the instant it was owed — exactly where it was.
#[tokio::test]
async fn a_license_call_does_not_displace_a_lifecycle_already_in_flight() {
    assert_eq!(
        in_flight_lifecycles().len(),
        IN_FLIGHT_WORKSPACE_STATUSES.len(),
        "every in-flight status must have a row: {IN_FLIGHT_WORKSPACE_STATUSES:?}"
    );

    for (started_by, status) in in_flight_lifecycles() {
        for call in license_calls() {
            // A fresh store per case: no case can pass on another's write.
            let emulator = emulator();
            let case_name =
                format!("{call:?} against a workspace in {status} (started by {started_by:?})");
            let case = case_name.as_str();
            let id = in_flight_workspace(&emulator, started_by, call.license_before(), case).await;

            let before = lifecycle_of(&emulator, id.as_str(), case);
            assert_eq!(
                before.status, status,
                "case {case:?}: the workspace must report {status} before the licence call, \
                 got {:?}",
                before
            );
            assert!(
                IN_FLIGHT_WORKSPACE_STATUSES.contains(&before.status.as_str()),
                "case {case:?}: {:?} must be one of the statuses a change in flight leaves \
                 behind, which are {IN_FLIGHT_WORKSPACE_STATUSES:?}",
                before.status
            );

            let answered = license_call(&emulator, id.as_str(), call).await;
            assert_eq!(
                answered.status, 202,
                "case {case:?}: the licence call must be accepted, got {} with {:?}",
                answered.status, answered.body
            );
            assert_eq!(
                answered.workspace_status(),
                status,
                "case {case:?}: expected the answered workspace to keep reporting {status}, \
                 got {:?}",
                answered.workspace_status()
            );
            assert_eq!(
                answered.license_type().as_deref(),
                call.license_after(),
                "case {case:?}: expected the answered licence {:?}, got {:?}",
                call.license_after(),
                answered.license_type()
            );

            // The stored lifecycle is the one the earlier accepted call wrote, down to the
            // instant the change it owes falls due.
            let after = lifecycle_of(&emulator, id.as_str(), case);
            assert_eq!(
                after, before,
                "case {case:?}: expected the stored lifecycle {before:?}, got {after:?}"
            );
            assert_eq!(
                stored_license_type(&emulator, id.as_str(), case).as_deref(),
                call.license_after(),
                "case {case:?}: expected the stored licence {:?}, got {:?}",
                call.license_after(),
                stored_license_type(&emulator, id.as_str(), case)
            );

            // And a read reports the same: no status the workspace was never in.
            let described = describe(&emulator, id.as_str()).await;
            assert_eq!(
                described.workspace_status(),
                status,
                "case {case:?}: DescribeWorkspace must report {status}, got {:?}",
                described.body
            );
            assert_eq!(
                described.license_type().as_deref(),
                call.license_after(),
                "case {case:?}: DescribeWorkspace must report the licence {:?}, got {:?}",
                call.license_after(),
                described.license_type()
            );

            // Released, the lifecycle finishes as the call that started it owed: the
            // workspace reaches the status that call registered, or — for an accepted
            // deletion — is removed.
            release_the_clock(&emulator, id.as_str());
            match before.owed {
                Some(OwedChange::Removal) => await_removed(&emulator, id.as_str(), case).await,
                _ => {
                    await_status(&emulator, id.as_str(), WORKSPACE_ACTIVE, case).await;
                    assert_eq!(
                        stored_license_type(&emulator, id.as_str(), case).as_deref(),
                        call.license_after(),
                        "case {case:?}: settling the lifecycle must not move the licence the \
                         call wrote, got {:?}",
                        stored_license_type(&emulator, id.as_str(), case)
                    );
                }
            }
        }
    }
}

/// The contrast: a workspace the clock has SETTLED has no lifecycle in the way, so a licence
/// call takes its own place in it — the status naming the licence work, and a transition of
/// its own the clock owes `ACTIVE` out of.
#[tokio::test]
async fn a_license_call_on_a_settled_workspace_starts_its_own_lifecycle() {
    // (the licence call, the status the work it starts is named by)
    let rows: [(LicenseCall, &str); 4] = [
        (LicenseCall::Associate(ENTERPRISE), WORKSPACE_UPGRADING),
        (
            LicenseCall::Associate(ENTERPRISE_FREE_TRIAL),
            WORKSPACE_UPGRADING,
        ),
        (
            LicenseCall::Disassociate(ENTERPRISE_FREE_TRIAL),
            WORKSPACE_UPDATING,
        ),
        (LicenseCall::Disassociate(ENTERPRISE), WORKSPACE_UPDATING),
    ];

    for (call, status) in rows {
        let emulator = emulator();
        let case_name = format!("{call:?} against a settled workspace");
        let case = case_name.as_str();
        let id = active_workspace(&emulator, case).await;
        if let Some(license) = call.license_before() {
            hold_license(&emulator, id.as_str(), license, case);
        }

        let settled = lifecycle_of(&emulator, id.as_str(), case);
        assert_eq!(
            (settled.status.as_str(), settled.owed.as_ref()),
            (WORKSPACE_ACTIVE, None),
            "case {case:?}: a settled workspace rests in {WORKSPACE_ACTIVE} with nothing \
             owed, got {settled:?}"
        );

        let answered = license_call(&emulator, id.as_str(), call).await;
        assert_eq!(
            (answered.status, answered.workspace_status()),
            (202, status),
            "case {case:?}: expected 202 and the status {status}, got {} with {:?}",
            answered.status,
            answered.body
        );

        let started = lifecycle_of(&emulator, id.as_str(), case);
        assert_eq!(
            (started.status.as_str(), started.owed.as_ref()),
            (
                status,
                Some(&OwedChange::Status(WORKSPACE_ACTIVE.to_string()))
            ),
            "case {case:?}: the licence work must be in flight with {WORKSPACE_ACTIVE} owed, \
             got {started:?}"
        );
        assert_eq!(
            stored_license_type(&emulator, id.as_str(), case).as_deref(),
            call.license_after(),
            "case {case:?}: expected the stored licence {:?}, got {:?}",
            call.license_after(),
            stored_license_type(&emulator, id.as_str(), case)
        );

        await_status(&emulator, id.as_str(), WORKSPACE_ACTIVE, case).await;
    }
}

/// The rows name every `LicenseType` the model admits as a licence a call can carry, so no
/// value of it is left out of the rule. The catalogue is the model's own
/// (`smithy_query(query="shape",shape="LicenseType")`, mirrored by [`LICENSE_TYPE_VALUES`]).
#[tokio::test]
async fn the_rows_cover_every_license_type_the_model_admits() {
    for license in LICENSE_TYPE_VALUES {
        assert!(
            license_calls().iter().any(|call| matches!(
                call,
                LicenseCall::Associate(named) | LicenseCall::Disassociate(named)
                    if *named == *license
            )),
            "case {license:?}: every licence the model admits must be named by a row, which \
             name {:?}",
            license_calls()
        );
    }
    for license in [ENTERPRISE, ENTERPRISE_FREE_TRIAL] {
        assert!(
            LICENSE_TYPE_VALUES.contains(&license),
            "case {license:?}: a licence a row names must be a LicenseType value, which are \
             {LICENSE_TYPE_VALUES:?}"
        );
    }
}
