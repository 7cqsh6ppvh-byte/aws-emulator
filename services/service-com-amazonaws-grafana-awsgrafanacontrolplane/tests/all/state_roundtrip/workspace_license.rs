// SPDX-License-Identifier: CC0-1.0

//! `DisassociateLicense`, end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! THE RULE UNDER TEST: a removal takes the Grafana Enterprise licence the request path
//! NAMES off the workspace the request path names and reports that workspace, and a
//! workspace holding no licence of the named type keeps every member it had. What was
//! removed is removed from the stored record, so every later read of the workspace reports
//! it without the licence — and a free trial that has been used up stays used up, because
//! removing a licence does not hand the trial back. A workspace id naming no workspace
//! removes nothing and is refused with the modelled 404 `ResourceNotFoundException`.
//!
//! The table spans what the rule generalises over: every value of the model's `LicenseType`
//! as the licence the workspace HOLDS (and holding none at all), crossed with every value
//! as the licence the request NAMES — so both the matching and the mismatching pairings are
//! rows — plus the lifecycle the accepted removal leaves behind and the ids that name no
//! workspace.
//!
//! The licence a case starts from is written straight into the store: `AssociateLicense`,
//! the operation that associates one, is still a scaffold stub with an issue of its own, so
//! there is no request that puts a licence on a workspace yet.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::ops::types::LICENSE_TYPE_VALUES;
use service_com_amazonaws_grafana_awsgrafanacontrolplane::state::{
    service_state, LIFECYCLE_TRANSITION,
};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service: it is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/grafana/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The two values the model's `LicenseType` admits, named here so a case can read each one
/// off the catalogue above. Source: `smithy_query(query="shape",shape="LicenseType")`.
const ENTERPRISE: &str = "ENTERPRISE";
const ENTERPRISE_FREE_TRIAL: &str = "ENTERPRISE_FREE_TRIAL";

/// A `workspaceId` satisfying `WorkspaceId`'s published `^g-[0-9a-f]{10}$` pattern that no
/// create ever minted. Source: `smithy_query(query="operation",
/// operation="DisassociateLicense")` — `workspaceId` carries that pattern.
const UNMINTED_WORKSPACE_ID: &str = "g-ffffffffff";

/// How long a case waits for a status the clock owes a workspace before giving up, and how
/// often it looks again. Nothing asserts on how long it actually took.
const CLOCK_DEADLINE: Duration = LIFECYCLE_TRANSITION.saturating_mul(40);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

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

    /// The `workspace` member a workspace operation answers with.
    fn workspace(&self) -> &Value {
        &self.body["workspace"]
    }

    /// That workspace's reported `licenseType`, or `None` when it holds no licence.
    fn license_type(&self) -> Option<String> {
        self.workspace()["licenseType"]
            .as_str()
            .map(str::to_string)
    }

    /// That workspace's reported `freeTrialConsumed`.
    fn free_trial_consumed(&self) -> Option<bool> {
        self.workspace()["freeTrialConsumed"].as_bool()
    }

    /// That workspace's reported `status`.
    fn workspace_status(&self) -> &str {
        self.workspace()["status"].as_str().unwrap_or_default()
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

/// A settled workspace: created through the API, then waited out until the clock has made
/// it `ACTIVE`, so each case decides what state it is in from there.
async fn active_workspace(emulator: &Emulator) -> String {
    let created = control(
        emulator,
        "POST",
        "/workspaces",
        Some(json!({
            "accountAccessType": "CURRENT_ACCOUNT",
            "permissionType": "CUSTOMER_MANAGED",
            "authenticationProviders": ["AWS_SSO"],
        })),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "the workspace this case needs must be created, got {} with {:?}",
        created.status, created.body
    );
    let id = created.workspace()["id"]
        .as_str()
        .expect("CreateWorkspace answers an id")
        .to_string();
    await_status(emulator, &id, "ACTIVE").await;
    id
}

/// Put the licence `license_type` on the stored workspace `id`.
///
/// Written straight into the store because no request can do it yet: `AssociateLicense` is
/// still a scaffold stub (see the module docs).
fn hold_license(emulator: &Emulator, id: &str, license_type: &str) {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let mut store = state.lock();
    let workspace = store
        .workspaces
        .get_mut(id)
        .unwrap_or_else(|| panic!("the store holds the workspace {id} this case created"));
    workspace.license_type = Some(license_type.to_string());
}

/// The `licenseType` the store holds for the workspace `id`, as persisted.
fn stored_license_type(emulator: &Emulator, id: &str) -> Option<String> {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let store = state.lock();
    store
        .workspaces
        .get(id)
        .and_then(|workspace| workspace.license_type.clone())
}

async fn describe(emulator: &Emulator, id: &str) -> Answer {
    control(emulator, "GET", &format!("/workspaces/{id}"), None).await
}

/// `DisassociateLicense` on `id` for the licence `license_type`.
async fn disassociate(emulator: &Emulator, id: &str, license_type: &str) -> Answer {
    control(
        emulator,
        "DELETE",
        &format!("/workspaces/{id}/licenses/{license_type}"),
        None,
    )
    .await
}

/// Look again at the workspace `id` until it reports `status`, or the deadline passes.
async fn await_status(emulator: &Emulator, id: &str, status: &str) {
    let deadline = std::time::Instant::now() + CLOCK_DEADLINE;
    loop {
        let described = describe(emulator, id).await;
        if described.workspace_status() == status {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "workspace {id} never reached {status}, last read {} with {:?}",
            described.status,
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look again at the workspace `id` until it is gone, or the deadline passes.
async fn await_removed(emulator: &Emulator, id: &str) {
    let deadline = std::time::Instant::now() + CLOCK_DEADLINE;
    loop {
        let described = describe(emulator, id).await;
        if described.status == 404 {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "workspace {id} was never removed, last read {} with {:?}",
            described.status,
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The reported workspace with everything a licence removal is allowed to move taken out of
/// it, so what is left is what must be identical before and after the call.
fn apart_from_the_license(workspace: &Value) -> Value {
    let mut workspace = workspace.clone();
    if let Some(members) = workspace.as_object_mut() {
        for moved in ["licenseType", "freeTrialConsumed", "status", "modified"] {
            members.remove(moved);
        }
    }
    workspace
}

/// One row of the table: the licence the workspace holds, the licence the request names,
/// and what the workspace holds afterwards.
struct Row {
    case: &'static str,
    held: Option<&'static str>,
    requested: &'static str,
    license_after: Option<&'static str>,
    free_trial_consumed_after: bool,
}

/// Every pairing of a licence a workspace can hold with a licence a request can name.
///
/// The licence values are the model's `LicenseType` value set, so the rows cover removing
/// each of them from a workspace holding it, removing each of them from a workspace holding
/// the OTHER one, and removing each of them from a workspace holding none at all. The
/// coverage is asserted against the catalogue in
/// [`the_rows_cover_every_license_type_the_model_admits`].
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the enterprise licence the workspace holds",
            held: Some(ENTERPRISE),
            requested: ENTERPRISE,
            license_after: None,
            free_trial_consumed_after: false,
        },
        Row {
            case: "the free-trial licence the workspace holds",
            held: Some(ENTERPRISE_FREE_TRIAL),
            requested: ENTERPRISE_FREE_TRIAL,
            license_after: None,
            // A free trial that has been used up stays used up.
            free_trial_consumed_after: true,
        },
        Row {
            case: "a free-trial licence off a workspace holding an enterprise licence",
            held: Some(ENTERPRISE),
            requested: ENTERPRISE_FREE_TRIAL,
            license_after: Some(ENTERPRISE),
            free_trial_consumed_after: false,
        },
        Row {
            case: "an enterprise licence off a workspace holding a free trial",
            held: Some(ENTERPRISE_FREE_TRIAL),
            requested: ENTERPRISE,
            license_after: Some(ENTERPRISE_FREE_TRIAL),
            free_trial_consumed_after: true,
        },
        Row {
            case: "an enterprise licence off a workspace holding none",
            held: None,
            requested: ENTERPRISE,
            license_after: None,
            free_trial_consumed_after: false,
        },
        Row {
            case: "a free-trial licence off a workspace holding none",
            held: None,
            requested: ENTERPRISE_FREE_TRIAL,
            license_after: None,
            free_trial_consumed_after: false,
        },
    ]
}

/// The catalogue the rows are built from is the model's own, and every value in it is
/// exercised from both sides — as the licence held and as the licence named.
#[test]
fn the_rows_cover_every_license_type_the_model_admits() {
    for license_type in LICENSE_TYPE_VALUES {
        assert!(
            rows()
                .iter()
                .any(|row| row.held == Some(*license_type) && row.requested == *license_type),
            "case {license_type:?}: no row removes this licence from a workspace holding it"
        );
        assert!(
            rows().iter().any(|row| row.held.is_some()
                && row.held != Some(*license_type)
                && row.requested == *license_type),
            "case {license_type:?}: no row names this licence against a workspace holding \
             another one"
        );
        assert!(
            rows()
                .iter()
                .any(|row| row.held.is_none() && row.requested == *license_type),
            "case {license_type:?}: no row names this licence against a workspace holding none"
        );
    }
}

/// THE RULE: the licence the request names is taken off the workspace and off the stored
/// record; a workspace holding no licence of that type keeps everything it had.
#[tokio::test]
async fn a_removal_takes_exactly_the_license_the_request_names() {
    for row in rows() {
        // A fresh store per row: no row can pass on another's write.
        let emulator = emulator();
        let id = active_workspace(&emulator).await;
        if let Some(held) = row.held {
            hold_license(&emulator, &id, held);
        }
        let before = describe(&emulator, &id).await;
        assert_eq!(
            before.license_type().as_deref(),
            row.held,
            "case {:?}: the workspace must start out holding this licence, got {:?}",
            row.case,
            before.body
        );

        let removed = disassociate(&emulator, &id, row.requested).await;
        assert_eq!(
            removed.status, 202,
            "case {:?}: expected HTTP 202, got {} with {:?}",
            row.case, removed.status, removed.body
        );
        assert_eq!(
            removed.license_type().as_deref(),
            row.license_after,
            "case {:?}: expected the answer to report licenceType {:?}, got {:?}",
            row.case,
            row.license_after,
            removed.license_type()
        );
        assert_eq!(
            removed.free_trial_consumed(),
            Some(row.free_trial_consumed_after),
            "case {:?}: expected freeTrialConsumed {}, got {:?}",
            row.case,
            row.free_trial_consumed_after,
            removed.free_trial_consumed()
        );

        // The licence is gone from the STORE, so a later read reports the same workspace.
        assert_eq!(
            stored_license_type(&emulator, &id).as_deref(),
            row.license_after,
            "case {:?}: expected the store to hold licenceType {:?}",
            row.case,
            row.license_after
        );
        let after = describe(&emulator, &id).await;
        assert_eq!(
            (after.license_type().as_deref(), after.free_trial_consumed()),
            (row.license_after, Some(row.free_trial_consumed_after)),
            "case {:?}: expected DescribeWorkspace to report the licence removal, got {:?}",
            row.case,
            after.body
        );

        // Nothing but the licence moved.
        assert_eq!(
            apart_from_the_license(removed.workspace()),
            apart_from_the_license(before.workspace()),
            "case {:?}: a licence removal must leave every other member of the workspace \
             as it was",
            row.case
        );
        if row.held == Some(row.requested) {
            // The removal is accepted, not finished.
            assert_eq!(
                removed.workspace_status(),
                "UPDATING",
                "case {:?}: expected the accepted removal to leave the workspace UPDATING, \
                 got {:?}",
                row.case,
                removed.workspace()
            );
        } else {
            // There was no licence of that type to remove, so nothing was started and
            // nothing — `modified` included — was written.
            assert_eq!(
                removed.workspace(),
                before.workspace(),
                "case {:?}: a removal that finds no such licence must write nothing",
                row.case
            );
        }
    }
}

/// THE RULE from the clock's side: the workspace an accepted removal left `UPDATING`
/// settles back to `ACTIVE`, with the licence still gone, and a removal repeated after that
/// is accepted again and changes nothing further.
#[tokio::test]
async fn an_accepted_removal_settles_and_a_repeat_changes_nothing() {
    for license_type in LICENSE_TYPE_VALUES {
        let emulator = emulator();
        let id = active_workspace(&emulator).await;
        hold_license(&emulator, &id, license_type);

        let removed = disassociate(&emulator, &id, license_type).await;
        assert_eq!(
            (removed.status, removed.workspace_status()),
            (202, "UPDATING"),
            "case {license_type:?}: expected an accepted removal, got {} with {:?}",
            removed.status,
            removed.body
        );

        await_status(&emulator, &id, "ACTIVE").await;
        let settled = describe(&emulator, &id).await;
        assert_eq!(
            settled.license_type(),
            None,
            "case {license_type:?}: the settled workspace must still hold no licence, got {:?}",
            settled.body
        );

        let again = disassociate(&emulator, &id, license_type).await;
        assert_eq!(
            (again.status, again.license_type()),
            (202, None),
            "case {license_type:?}: a repeated removal must be accepted with no licence, \
             got {} with {:?}",
            again.status,
            again.body
        );
        assert_eq!(
            again.workspace(),
            settled.workspace(),
            "case {license_type:?}: a repeated removal has nothing left to remove, so it \
             must write nothing"
        );
    }
}

/// THE RULE where the removal meets a lifecycle already in flight: taking the licence off a
/// workspace whose deletion has been accepted removes the licence and leaves the deletion
/// exactly where it was — the workspace keeps reporting `DELETING` and is still removed
/// when the clock makes that removal due.
#[tokio::test]
async fn a_removal_does_not_displace_a_deletion_already_in_flight() {
    for license_type in LICENSE_TYPE_VALUES {
        let emulator = emulator();
        let id = active_workspace(&emulator).await;
        hold_license(&emulator, &id, license_type);

        let deleted = control(&emulator, "DELETE", &format!("/workspaces/{id}"), None).await;
        assert_eq!(
            (deleted.status, deleted.workspace_status()),
            (202, "DELETING"),
            "case {license_type:?}: the delete this case needs must be accepted, got {} \
             with {:?}",
            deleted.status,
            deleted.body
        );

        let removed = disassociate(&emulator, &id, license_type).await;
        assert_eq!(
            (
                removed.status,
                removed.license_type(),
                removed.workspace_status()
            ),
            (202, None, "DELETING"),
            "case {license_type:?}: expected the licence gone and the deletion untouched, \
             got {} with {:?}",
            removed.status,
            removed.body
        );

        await_removed(&emulator, &id).await;
    }
}

/// THE RULE for an id that names no workspace: nothing is removed and the call is refused
/// with the modelled 404 `ResourceNotFoundException`, naming the workspace it looked for.
#[tokio::test]
async fn a_workspace_id_naming_no_workspace_is_refused() {
    let account = ::engine::emulator_account_id();
    for license_type in LICENSE_TYPE_VALUES {
        let emulator = emulator();
        // (case, the id that names no workspace)
        let gone = active_workspace(&emulator).await;
        assert_eq!(
            control(&emulator, "DELETE", &format!("/workspaces/{gone}"), None)
                .await
                .status,
            202,
            "case {license_type:?}: the delete this case needs must be accepted"
        );
        await_removed(&emulator, &gone).await;
        let unknown: [(&str, &str); 2] = [
            ("an id no create ever minted", UNMINTED_WORKSPACE_ID),
            ("the id of a workspace already removed", gone.as_str()),
        ];

        for (case, id) in unknown {
            let refused = disassociate(&emulator, id, license_type).await;
            assert_eq!(
                (refused.status, refused.error_code()),
                (404, "ResourceNotFoundException"),
                "case {case:?} / {license_type:?}: expected 404 \
                 ResourceNotFoundException, got {} with {:?}",
                refused.status,
                refused.body
            );
            assert_eq!(
                refused.message(),
                format!("Workspace with id={id} of account={account} does not exist."),
                "case {case:?} / {license_type:?}: expected the refusal to name the \
                 workspace it looked for, got {:?}",
                refused.message()
            );
            assert_eq!(
                refused.body["resourceId"].as_str().unwrap_or_default(),
                id,
                "case {case:?} / {license_type:?}: the refusal must name the workspace, \
                 got {:?}",
                refused.body
            );
        }
    }
}
