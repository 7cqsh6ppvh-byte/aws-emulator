// SPDX-License-Identifier: CC0-1.0

//! Every `CreateWorkspaceServiceAccount` SUCCESS is readable back, end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! THE RULE UNDER TEST: a service account is created only on a workspace that rests in a
//! settled status, so a create sent at a workspace whose previous accepted change the clock
//! still owes a further change out of is refused with HTTP 409 `ConflictException` naming
//! the status the workspace is in and stores nothing; once the workspace is settled the very
//! same request is served, and the account a success reported is then read back through
//! `ListWorkspaceServiceAccounts`. No success is ever answered for an account a later read
//! cannot confirm — the account the accepted deletion of a workspace would take down with
//! the record among them.
//!
//! This is the READBACK side of the gate the sibling
//! `workspace_mutation_gating::subresource_conflict_gating` suite spans over every operation:
//! here only this one create is driven, and what a client can read afterwards is what each
//! row asserts.
//!
//! The table spans what the rule generalises over: the status the workspace is in when the
//! create arrives (every value of `IN_FLIGHT_WORKSPACE_STATUSES`, each reached through the
//! call that leaves it there, beside the settled control row), and the name and role the
//! request carries.
//!
//! The clock is HELD while a row drives its refused create — the instant the change the
//! workspace owes falls due is pushed out, leaving the status the accepted call wrote
//! exactly as written — and RELEASED afterwards, so no row races
//! [`LIFECYCLE_TRANSITION`] either way and nothing asserts on how long anything took.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::state::{
    service_state, IN_FLIGHT_WORKSPACE_STATUSES, LIFECYCLE_TRANSITION, WORKSPACE_ACTIVE,
    WORKSPACE_CREATING, WORKSPACE_DELETING, WORKSPACE_UPDATING, WORKSPACE_UPGRADING,
    WORKSPACE_VERSION_UPDATING,
};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service: it is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/grafana/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The error codes and the `resourceType` the refusals carry, spelled out here rather than
/// imported so a wrong code or type in the implementation fails this test.
const CONFLICT_CODE: &str = "ConflictException";
const NOT_FOUND_CODE: &str = "ResourceNotFoundException";
const WORKSPACE_TYPE: &str = "Workspace";

/// The version the fixture workspace runs, and the newer one a configuration update moves it
/// to. The fixture version is above the documented Grafana floor for service accounts
/// ("version 9 and above") and below the newest the service offers, so it has an upgrade
/// target at all. Source: the catalogue `ListVersions` publishes.
const FIXTURE_GRAFANA_VERSION: &str = "9.4";
const NEWER_GRAFANA_VERSION: &str = "10.4";

/// One of the two values `LicenseType` admits, the one whose association carries no Grafana
/// Labs token. Source: `smithy_query(query="shape", shape="LicenseType")`.
const ENTERPRISE_FREE_TRIAL: &str = "ENTERPRISE_FREE_TRIAL";

/// How long a row waits for something the clock owes a workspace before giving up, and how
/// often it looks again. Nothing asserts on how long it actually took.
const CLOCK_DEADLINE: Duration = LIFECYCLE_TRANSITION.saturating_mul(240);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How far out [`hold_the_clock`] pushes what the clock owes a workspace: far beyond
/// anything any row below waits for, so no read materialises it.
const CLOCK_HOLD: Duration = Duration::from_secs(3_600);

/// The emulator under test: the router a client talks to, beside the one shared engine its
/// handlers write through, so a row can read the stored records back as stored.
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
    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        self.body["__type"].as_str().unwrap_or_default()
    }

    /// The error message, or the empty string when the answer carries none.
    fn message(&self) -> &str {
        self.body["message"].as_str().unwrap_or_default()
    }

    /// That workspace's reported `status`.
    fn workspace_status(&self) -> &str {
        self.body["workspace"]["status"].as_str().unwrap_or_default()
    }

    /// A top-level string member, or the empty string when the answer carries none.
    fn string(&self, member: &str) -> String {
        self.body[member].as_str().unwrap_or_default().to_string()
    }

    /// The `(id, name, grafanaRole)` of every account a `ListWorkspaceServiceAccounts`
    /// answer reports, in the order it reported them.
    fn listed_accounts(&self) -> Vec<(String, String, String)> {
        self.body["serviceAccounts"]
            .as_array()
            .map(|accounts| {
                accounts
                    .iter()
                    .map(|account| {
                        (
                            account["id"].as_str().unwrap_or_default().to_string(),
                            account["name"].as_str().unwrap_or_default().to_string(),
                            account["grafanaRole"]
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

async fn call(emulator: &Emulator, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "grafana.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_EU_WEST_1);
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

/// How a row puts the workspace into the status the create arrives in: the call whose answer
/// leaves it there, or nothing at all for the settled control row.
#[derive(Debug, Clone, Copy)]
enum StartedBy {
    /// Nothing: the workspace rests in `ACTIVE`, which is what a create is served in.
    Nothing,
    /// The create itself, which leaves the workspace `CREATING`.
    Create,
    Update,
    ConfigurationUpdate,
    LicenseAssociation,
    Delete,
}

/// `CreateWorkspace` over HTTP, answering the id of the workspace it accepted.
async fn create_workspace(emulator: &Emulator, case: &str) -> String {
    let created = call(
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
    created.body["workspace"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateWorkspace must answer an id"))
        .to_string()
}

/// Build the workspace this row addresses and leave it in the status the create is about,
/// with the clock held so the status stays as the call that wrote it left it.
async fn fixture_workspace(emulator: &Emulator, started_by: StartedBy, case: &str) -> String {
    let id = create_workspace(emulator, case).await;
    if matches!(started_by, StartedBy::Create) {
        hold_the_clock(emulator, &id, case);
        return id;
    }

    await_status(emulator, &id, WORKSPACE_ACTIVE, case).await;
    let started = match started_by {
        StartedBy::Nothing => None,
        StartedBy::Update => Some((
            "PUT",
            format!("/workspaces/{id}"),
            Some(json!({"workspaceDescription": "started-by-the-case"})),
        )),
        StartedBy::ConfigurationUpdate => Some((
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
        StartedBy::Create => unreachable!("handled above"),
    };
    if let Some((method, uri, body)) = started {
        let accepted = call(emulator, method, &uri, body).await;
        assert_eq!(
            accepted.status, 202,
            "case {case:?}: the change this row starts must be accepted, got {} with {:?}",
            accepted.status, accepted.body
        );
        hold_the_clock(emulator, &id, case);
    }
    id
}

/// Hold the clock on the workspace `id`: push the instant the change it owes falls due far
/// enough out that no read below materialises it, so a row asserting on a status that is IN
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

/// Release the clock held by [`hold_the_clock`]: what it owes falls due from now on.
fn release_the_clock(emulator: &Emulator, id: &str) {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let mut store = state.lock();
    if let Some(workspace) = store.workspaces.get_mut(id) {
        if let Some(pending) = workspace.pending.as_mut() {
            pending.due = SystemTime::now();
        }
    }
}

/// Look again at the workspace `id` until `DescribeWorkspace` reports `status`, or the
/// deadline passes: the wait for something the clock owes, with nothing asserted about how
/// long it took.
async fn await_status(emulator: &Emulator, id: &str, status: &str, case: &str) {
    let deadline = Instant::now() + CLOCK_DEADLINE;
    loop {
        let described = call(emulator, "GET", &format!("/workspaces/{id}"), None).await;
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

/// Look again until the workspace `id` names nothing: the removal an accepted delete owes
/// the store, which the clock makes due.
async fn await_removed(emulator: &Emulator, id: &str, case: &str) {
    let deadline = Instant::now() + CLOCK_DEADLINE;
    loop {
        let described = call(emulator, "GET", &format!("/workspaces/{id}"), None).await;
        if described.status == 404 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the deleted workspace {id} was never released, last read {} with \
             {:?}",
            described.status,
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// `CreateWorkspaceServiceAccount` over HTTP.
async fn create_account(emulator: &Emulator, workspace_id: &str, name: &str, role: &str) -> Answer {
    call(
        emulator,
        "POST",
        &format!("/workspaces/{workspace_id}/serviceaccounts"),
        Some(json!({"name": name, "grafanaRole": role})),
    )
    .await
}

/// `ListWorkspaceServiceAccounts` over HTTP: what a client can read back.
async fn list_accounts(emulator: &Emulator, workspace_id: &str) -> Answer {
    call(
        emulator,
        "GET",
        &format!("/workspaces/{workspace_id}/serviceaccounts"),
        None,
    )
    .await
}

/// The service accounts the shared store holds for `workspace_id`, as persisted: the id,
/// name and role of each.
fn stored_accounts(emulator: &Emulator, workspace_id: &str) -> Vec<(String, String, String)> {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let store = state.lock();
    store
        .workspaces
        .get(workspace_id)
        .map(|workspace| {
            workspace
                .service_accounts
                .iter()
                .map(|account| {
                    (
                        account.id.clone(),
                        account.name.clone(),
                        account.grafana_role.clone(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// THE RULE: a create sent at a workspace whose previous accepted change is still in flight
/// is refused with HTTP 409 `ConflictException` naming the status the workspace is in and
/// stores nothing; once that change has settled the same request is served and the account
/// it reported is read back through `ListWorkspaceServiceAccounts`. A workspace whose
/// deletion was accepted is released instead, so no success was ever answered for an account
/// that read would not confirm.
#[tokio::test]
async fn a_created_service_account_is_always_readable_back() {
    // (how the workspace got where it is, the status it reports, the account name, the role)
    // — one row per value of `IN_FLIGHT_WORKSPACE_STATUSES`, beside the settled control row.
    let rows: [(StartedBy, &str, &str, &str); 6] = [
        (StartedBy::Nothing, WORKSPACE_ACTIVE, "settled-create", "ADMIN"),
        (StartedBy::Create, WORKSPACE_CREATING, "during.create", "EDITOR"),
        (StartedBy::Update, WORKSPACE_UPDATING, "during update", "VIEWER"),
        (
            StartedBy::ConfigurationUpdate,
            WORKSPACE_VERSION_UPDATING,
            "during-version-update-2026",
            "ADMIN",
        ),
        (
            StartedBy::LicenseAssociation,
            WORKSPACE_UPGRADING,
            "обзор-сервис",
            "EDITOR",
        ),
        (StartedBy::Delete, WORKSPACE_DELETING, "g", "ADMIN"),
    ];
    assert_eq!(
        rows.iter()
            .filter(|(started_by, ..)| !matches!(started_by, StartedBy::Nothing))
            .count(),
        IN_FLIGHT_WORKSPACE_STATUSES.len(),
        "every in-flight status must have a row: {IN_FLIGHT_WORKSPACE_STATUSES:?}"
    );

    for (started_by, status, name, role) in rows {
        // A fresh store per row: no row can pass on another's write.
        let emulator = emulator();
        let case = format!("a create at a workspace in {status} (started by {started_by:?})");
        let workspace_id = fixture_workspace(&emulator, started_by, &case).await;

        let described = call(&emulator, "GET", &format!("/workspaces/{workspace_id}"), None).await;
        assert_eq!(
            described.workspace_status(),
            status,
            "case {case:?}: the workspace must report {status} before the create, got {:?}",
            described.body
        );

        let answered = create_account(&emulator, &workspace_id, name, role).await;
        if matches!(started_by, StartedBy::Nothing) {
            // The settled row: the create is served, and what it reported is read back.
            assert_eq!(
                answered.status, 200,
                "case {case:?}: expected HTTP 200, got {} with {:?}",
                answered.status, answered.body
            );
            let id = answered.string("id");
            assert_eq!(
                (
                    answered.string("name").as_str(),
                    answered.string("grafanaRole").as_str(),
                    answered.string("workspaceId").as_str(),
                ),
                (name, role, workspace_id.as_str()),
                "case {case:?}: the success must report the record it stored, got {:?}",
                answered.body
            );
            let listed = list_accounts(&emulator, &workspace_id).await;
            assert_eq!(
                listed.status, 200,
                "case {case:?}: the accounts must be readable, got {} with {:?}",
                listed.status, listed.body
            );
            assert_eq!(
                listed.listed_accounts(),
                vec![(id, name.to_string(), role.to_string())],
                "case {case:?}: the account the success reported must read back, got {:?}",
                listed.body
            );
            continue;
        }

        // Every in-flight row: refused, naming the status the workspace is in, with nothing
        // stored.
        assert_eq!(
            answered.status, 409,
            "case {case:?}: expected HTTP 409, got {} with {:?}",
            answered.status, answered.body
        );
        assert_eq!(
            answered.error_code(),
            CONFLICT_CODE,
            "case {case:?}: expected {CONFLICT_CODE}, got {:?}",
            answered.body
        );
        assert_eq!(
            answered.message(),
            format!("Workspace operation failed. Workspace is currently in the {status} state."),
            "case {case:?}: expected the conflict to name the status, got {:?}",
            answered.message()
        );
        assert_eq!(
            (
                answered.body["resourceId"].as_str().unwrap_or_default(),
                answered.body["resourceType"].as_str().unwrap_or_default(),
            ),
            (workspace_id.as_str(), WORKSPACE_TYPE),
            "case {case:?}: the conflict must name the workspace in the way, got {:?}",
            answered.body
        );
        assert!(
            stored_accounts(&emulator, &workspace_id).is_empty(),
            "case {case:?}: a refused create must store no account, got {:?}",
            stored_accounts(&emulator, &workspace_id)
        );

        // What the clock owes now falls due, and the row reads back what a client could.
        release_the_clock(&emulator, &workspace_id);
        if matches!(started_by, StartedBy::Delete) {
            // The record is released, so the workspace — and any account the refused create
            // would have written onto it — names nothing from that instant on.
            await_removed(&emulator, &workspace_id, &case).await;
            let listed = list_accounts(&emulator, &workspace_id).await;
            assert_eq!(
                (listed.status, listed.error_code()),
                (404, NOT_FOUND_CODE),
                "case {case:?}: the released workspace must answer {NOT_FOUND_CODE}, got {} \
                 with {:?}",
                listed.status,
                listed.body
            );
            continue;
        }

        // Every other row: the same request is served once the workspace has settled, and
        // the account it reports reads back.
        await_status(&emulator, &workspace_id, WORKSPACE_ACTIVE, &case).await;
        let accepted = create_account(&emulator, &workspace_id, name, role).await;
        assert_eq!(
            accepted.status, 200,
            "case {case:?}: the same create must be served once the workspace settled, got {} \
             with {:?}",
            accepted.status, accepted.body
        );
        let expected = vec![(
            accepted.string("id"),
            name.to_string(),
            role.to_string(),
        )];
        let listed = list_accounts(&emulator, &workspace_id).await;
        assert_eq!(
            listed.listed_accounts(),
            expected,
            "case {case:?}: the account the success reported must read back, got {:?}",
            listed.body
        );
        assert_eq!(
            stored_accounts(&emulator, &workspace_id),
            expected,
            "case {case:?}: the store must hold exactly the account that was reported"
        );
    }
}
