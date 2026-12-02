// SPDX-License-Identifier: CC0-1.0

//! The status an ACCEPTED change leaves a workspace in, end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! THE RULE UNDER TEST: a call this service ACCEPTS (HTTP 202) leaves the workspace
//! carrying the `WorkspaceStatus` value that NAMES the work it started, and falls back to
//! the generic progressive value `UPDATING` ("Workspace is being updated") only where the
//! enum names no value for that work — so a move to another Grafana version reports
//! `VERSION_UPDATING` ("Workspace version is being updated") and a Grafana Enterprise
//! licence association reports `UPGRADING` ("Workspace is being upgraded to enterprise").
//! Whichever value it is, it is the one every projection of the stored workspace reports
//! (`DescribeWorkspace` and the `ListWorkspaces` summary), it is in flight, so a further
//! change to the workspace is refused with the modelled `ConflictException` naming it, and
//! the clock owes the workspace `ACTIVE` out of it.
//!
//! The table spans what the rule generalises over: the operation that started the work
//! (`UpdateWorkspaceConfiguration`, `UpdateWorkspace`, `AssociateLicense`,
//! `DisassociateLicense`), and — for the one operation that carries a `grafanaVersion` —
//! whether the request moves that version at all, over several forms of version (a minor
//! move, a major move, one with an added component, and one from an unnumbered version),
//! because that is what decides which of the two values names the work.
//!
//! The clock is HELD after each accepted call — the instant the change it owes falls due is
//! pushed out, leaving the status the handler wrote exactly as written — so nothing here
//! races [`LIFECYCLE_TRANSITION`] for a transient status; it is then released and the
//! workspace polled until the clock has settled it.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::ops::types::WORKSPACE_STATUS_VALUES;
use service_com_amazonaws_grafana_awsgrafanacontrolplane::state::{
    service_state, OwedChange, IN_FLIGHT_WORKSPACE_STATUSES, LIFECYCLE_TRANSITION,
    WORKSPACE_ACTIVE, WORKSPACE_UPDATING, WORKSPACE_UPGRADING, WORKSPACE_VERSION_UPDATING,
};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service: it is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/grafana/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// One of the two values `LicenseType` admits, the one whose association carries no
/// Grafana Labs token. Source: `smithy_query(query="shape", shape="LicenseType")`.
const ENTERPRISE_FREE_TRIAL: &str = "ENTERPRISE_FREE_TRIAL";

/// How long a case waits for a status the clock owes a workspace before giving up, and how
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
    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        self.body["__type"].as_str().unwrap_or_default()
    }

    /// The error message, or the empty string when the answer carries none.
    fn message(&self) -> &str {
        self.body["message"].as_str().unwrap_or_default()
    }

    /// The reported `status` of the `workspace` member a workspace operation answers with.
    fn workspace_status(&self) -> &str {
        self.body["workspace"]["status"].as_str().unwrap_or_default()
    }

    /// The reported `grafanaVersion`, wherever the answer carries one.
    fn grafana_version(&self) -> &str {
        self.body["grafanaVersion"].as_str().unwrap_or_default()
    }
}

async fn control(emulator: &Emulator, method: &str, uri: &str, body: Option<Value>) -> Answer {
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

async fn describe(emulator: &Emulator, id: &str) -> Answer {
    control(emulator, "GET", &format!("/workspaces/{id}"), None).await
}

async fn describe_configuration(emulator: &Emulator, id: &str) -> Answer {
    control(
        emulator,
        "GET",
        &format!("/workspaces/{id}/configuration"),
        None,
    )
    .await
}

/// The `status` the `ListWorkspaces` summary reports for the workspace `id`.
async fn listed_status(emulator: &Emulator, id: &str) -> String {
    let listed = control(emulator, "GET", "/workspaces", None).await;
    listed.body["workspaces"]
        .as_array()
        .unwrap_or_else(|| panic!("ListWorkspaces must answer a list, got {:?}", listed.body))
        .iter()
        .find(|summary| summary["id"].as_str() == Some(id))
        .unwrap_or_else(|| panic!("ListWorkspaces must report the workspace {id}"))["status"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// A settled workspace running `grafana_version`: created through the API, then polled
/// until the clock has made it `ACTIVE`, so each case starts its own change from there.
async fn active_workspace(emulator: &Emulator, grafana_version: &str) -> String {
    let created = control(
        emulator,
        "POST",
        "/workspaces",
        Some(json!({
            "accountAccessType": "CURRENT_ACCOUNT",
            "permissionType": "CUSTOMER_MANAGED",
            "authenticationProviders": ["AWS_SSO"],
            "grafanaVersion": grafana_version,
        })),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "the workspace this case needs must be created, got {} with {:?}",
        created.status, created.body
    );
    let id = created.body["workspace"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateWorkspace must answer an id: {:?}", created.body))
        .to_string();
    await_status(emulator, &id, WORKSPACE_ACTIVE, "the fixture workspace").await;
    id
}

/// Look again at the workspace `id` until it reports `status`, or the deadline passes: the
/// wait for something the clock owes, with nothing asserted about how long it took.
async fn await_status(emulator: &Emulator, id: &str, status: &str, what: &str) {
    let deadline = std::time::Instant::now() + CLOCK_DEADLINE;
    loop {
        let described = describe(emulator, id).await;
        if described.workspace_status() == status {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{what}: workspace {id} never reached {status}, last read {} with {:?}",
            described.status,
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Hold the clock on the workspace `id`: push the instant the change it owes falls due far
/// enough out that no read below materialises it, leaving the status the handler wrote
/// exactly as it wrote it — so a case asserting on a status that is IN FLIGHT does not race
/// [`LIFECYCLE_TRANSITION`] for it. Answers what the clock owes, which an accepted call must
/// have left behind.
fn hold_the_clock(emulator: &Emulator, id: &str, case: &str) -> OwedChange {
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
    pending.owed.clone()
}

/// Release the clock held by [`hold_the_clock`]: what it owes falls due from now on, so the
/// next read materialises it.
fn release_the_clock(emulator: &Emulator, id: &str, case: &str) {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let mut store = state.lock();
    let workspace = store
        .workspaces
        .get_mut(id)
        .unwrap_or_else(|| panic!("case {case:?}: the store holds the workspace {id}"));
    if let Some(pending) = workspace.pending.as_mut() {
        pending.due = SystemTime::now();
    }
}

/// The `status` the store holds for the workspace `id`, as persisted.
fn stored_status(emulator: &Emulator, id: &str, case: &str) -> String {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let store = state.lock();
    store
        .workspaces
        .get(id)
        .unwrap_or_else(|| panic!("case {case:?}: the store holds the workspace {id}"))
        .status
        .clone()
}

/// Put a Grafana Enterprise free-trial licence on the stored workspace `id`, so a removal
/// case starts from a workspace that HOLDS one — written straight into the store, because
/// the case under test is the removal, not the association.
fn hold_license(emulator: &Emulator, id: &str, case: &str) {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let mut store = state.lock();
    let workspace = store
        .workspaces
        .get_mut(id)
        .unwrap_or_else(|| panic!("case {case:?}: the store holds the workspace {id}"));
    workspace.license_type = Some(ENTERPRISE_FREE_TRIAL.to_string());
}

/// The change a row starts on its workspace: one accepted (202) call of the operation that
/// starts asynchronous work on a workspace.
#[derive(Debug)]
enum Change {
    /// `UpdateWorkspaceConfiguration`, carrying the `grafanaVersion` member the row names
    /// (and none when it names none).
    Configuration { grafana_version: Option<&'static str> },
    /// `UpdateWorkspace`, which carries no version member at all.
    Workspace,
    /// `AssociateLicense` for a Grafana Enterprise free trial.
    AssociateLicense,
    /// `DisassociateLicense`, on a workspace that holds that licence.
    DisassociateLicense,
}

/// Start `change` on the workspace `id` and answer what the service said.
async fn start(emulator: &Emulator, id: &str, change: &Change, case: &str) -> Answer {
    match change {
        Change::Configuration { grafana_version } => {
            let mut body = json!({ "configuration": json!({ "was": case }).to_string() });
            if let Some(version) = grafana_version {
                body["grafanaVersion"] = json!(version);
            }
            control(
                emulator,
                "PUT",
                &format!("/workspaces/{id}/configuration"),
                Some(body),
            )
            .await
        }
        Change::Workspace => {
            control(
                emulator,
                "PUT",
                &format!("/workspaces/{id}"),
                Some(json!({ "workspaceDescription": case })),
            )
            .await
        }
        Change::AssociateLicense => {
            control(
                emulator,
                "POST",
                &format!("/workspaces/{id}/licenses/{ENTERPRISE_FREE_TRIAL}"),
                None,
            )
            .await
        }
        Change::DisassociateLicense => {
            control(
                emulator,
                "DELETE",
                &format!("/workspaces/{id}/licenses/{ENTERPRISE_FREE_TRIAL}"),
                None,
            )
            .await
        }
    }
}

/// One row of the table: the change a case starts, the version the workspace runs before
/// it, the status the service must then report, and the version it must run afterwards.
struct Row {
    case: &'static str,
    created_version: &'static str,
    change: Change,
    expected_status: &'static str,
    expected_version: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a configuration change naming no version starts no version work",
            created_version: "9.4",
            change: Change::Configuration {
                grafana_version: None,
            },
            expected_status: WORKSPACE_UPDATING,
            expected_version: "9.4",
        },
        Row {
            case: "naming the version the workspace already runs moves it nowhere",
            created_version: "9.4",
            change: Change::Configuration {
                grafana_version: Some("9.4"),
            },
            expected_status: WORKSPACE_UPDATING,
            expected_version: "9.4",
        },
        Row {
            case: "a minor version move",
            created_version: "9.4",
            change: Change::Configuration {
                grafana_version: Some("9.10"),
            },
            expected_status: WORKSPACE_VERSION_UPDATING,
            expected_version: "9.10",
        },
        Row {
            case: "a major version move",
            created_version: "9.4",
            change: Change::Configuration {
                grafana_version: Some("12.4"),
            },
            expected_status: WORKSPACE_VERSION_UPDATING,
            expected_version: "12.4",
        },
        Row {
            case: "a version move that only adds a component",
            created_version: "10.4",
            change: Change::Configuration {
                grafana_version: Some("10.4.1"),
            },
            expected_status: WORKSPACE_VERSION_UPDATING,
            expected_version: "10.4.1",
        },
        Row {
            case: "a version move off an unnumbered version",
            created_version: "preview",
            change: Change::Configuration {
                grafana_version: Some("13.2"),
            },
            expected_status: WORKSPACE_VERSION_UPDATING,
            expected_version: "13.2",
        },
        Row {
            case: "an update of the workspace itself, which carries no version",
            created_version: "9.4",
            change: Change::Workspace,
            expected_status: WORKSPACE_UPDATING,
            expected_version: "9.4",
        },
        Row {
            case: "a licence association, which the enum names UPGRADING",
            created_version: "9.4",
            change: Change::AssociateLicense,
            expected_status: WORKSPACE_UPGRADING,
            expected_version: "9.4",
        },
        Row {
            case: "a licence removal, which the enum names no value for",
            created_version: "9.4",
            change: Change::DisassociateLicense,
            expected_status: WORKSPACE_UPDATING,
            expected_version: "9.4",
        },
    ]
}

/// Each accepted change leaves the workspace in the status NAMING the work it started: the
/// value is what both projections of the record report, what the in-flight gate refuses a
/// further change with, and what the clock owes `ACTIVE` out of.
#[tokio::test]
async fn an_accepted_change_reports_the_status_naming_the_work_it_started() {
    let emulator = emulator();

    for row in rows() {
        let case = row.case;
        let id = active_workspace(&emulator, row.created_version).await;
        if matches!(row.change, Change::DisassociateLicense) {
            hold_license(&emulator, &id, case);
        }

        let answer = start(&emulator, &id, &row.change, case).await;
        assert_eq!(
            answer.status, 202,
            "case {case:?}: the change must be accepted, got {} with {:?}",
            answer.status, answer.body
        );

        // From here the status under test is pinned, so every assertion below reads the
        // value the handler wrote rather than racing the clock for it.
        let owed = hold_the_clock(&emulator, &id, case);
        assert_eq!(
            stored_status(&emulator, &id, case),
            row.expected_status,
            "case {case:?}: expected the stored status {:?}, got {:?}",
            row.expected_status,
            stored_status(&emulator, &id, case)
        );
        assert_eq!(
            owed,
            OwedChange::Status(WORKSPACE_ACTIVE.to_string()),
            "case {case:?}: the clock must owe the workspace ACTIVE, got {owed:?}"
        );
        assert!(
            IN_FLIGHT_WORKSPACE_STATUSES.contains(&row.expected_status),
            "case {case:?}: {:?} must be one of the statuses a change in flight leaves \
             behind, which are {IN_FLIGHT_WORKSPACE_STATUSES:?}",
            row.expected_status
        );

        // Both projections of the record report that value.
        let described = describe(&emulator, &id).await;
        assert_eq!(
            described.workspace_status(),
            row.expected_status,
            "case {case:?}: DescribeWorkspace must report {:?}, got {:?}",
            row.expected_status,
            described.workspace_status()
        );
        let listed = listed_status(&emulator, &id).await;
        assert_eq!(
            listed, row.expected_status,
            "case {case:?}: the ListWorkspaces summary must report {:?}, got {listed:?}",
            row.expected_status
        );

        // The configuration document's version member is what the change moved, or kept.
        let configuration = describe_configuration(&emulator, &id).await;
        assert_eq!(
            configuration.grafana_version(),
            row.expected_version,
            "case {case:?}: expected the workspace to run {:?}, got {:?}",
            row.expected_version,
            configuration.grafana_version()
        );

        // A change on top of one still in flight is refused, and says which status the
        // workspace is in.
        let refused = control(
            &emulator,
            "PUT",
            &format!("/workspaces/{id}/configuration"),
            Some(json!({ "configuration": "{}" })),
        )
        .await;
        assert_eq!(
            refused.status, 409,
            "case {case:?}: a change while one is in flight must be refused, got {} with \
             {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "ConflictException",
            "case {case:?}: expected ConflictException, got {:?}",
            refused.body
        );
        assert!(
            refused.message().contains(row.expected_status),
            "case {case:?}: the refusal must name the status the workspace is in ({:?}), \
             got {:?}",
            row.expected_status,
            refused.message()
        );

        // And what the clock owes is `ACTIVE`: released, the workspace settles out of the
        // in-flight status on its own.
        release_the_clock(&emulator, &id, case);
        await_status(&emulator, &id, WORKSPACE_ACTIVE, case).await;
        assert_eq!(
            describe_configuration(&emulator, &id)
                .await
                .grafana_version(),
            row.expected_version,
            "case {case:?}: settling must not move the version the workspace runs"
        );
    }
}

/// Every status this crate leaves an accepted change in is a value the model's
/// `WorkspaceStatus` admits — the generated value list is the model's own
/// (`smithy_query(query="shape", shape="WorkspaceStatus")`) — so no read reports a status
/// no client can interpret.
#[tokio::test]
async fn every_in_flight_status_is_a_value_the_model_admits() {
    for status in IN_FLIGHT_WORKSPACE_STATUSES {
        assert!(
            WORKSPACE_STATUS_VALUES.contains(status),
            "case {status:?}: a status a change in flight leaves behind must be a \
             WorkspaceStatus value, which are {WORKSPACE_STATUS_VALUES:?}"
        );
    }
    for status in [
        WORKSPACE_UPDATING,
        WORKSPACE_UPGRADING,
        WORKSPACE_VERSION_UPDATING,
    ] {
        assert!(
            IN_FLIGHT_WORKSPACE_STATUSES.contains(&status),
            "case {status:?}: a status an accepted change leaves behind is in flight, so it \
             must be listed among {IN_FLIGHT_WORKSPACE_STATUSES:?}"
        );
    }
}
