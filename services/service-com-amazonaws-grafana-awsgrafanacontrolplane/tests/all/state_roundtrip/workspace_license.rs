// SPDX-License-Identifier: CC0-1.0

//! `AssociateLicense` and `DisassociateLicense`, end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! THE REMOVAL RULE UNDER TEST: a removal takes the Grafana Enterprise licence the request
//! path NAMES off the workspace the request path names and reports that workspace, and a
//! workspace holding no licence of the named type keeps every member it had. What was
//! removed is removed from the stored record, so every later read of the workspace reports
//! it without the licence — and a free trial that has been used up stays used up, because
//! removing a licence does not hand the trial back. A workspace id naming no workspace
//! removes nothing and is refused with the modelled 404 `ResourceNotFoundException`.
//!
//! THE ASSOCIATION RULE UNDER TEST: an association writes the licence record the request
//! names onto the workspace it names — the `LicenseType` the path names, the Grafana Labs
//! token the `Grafana-Token` header carries and, for a free trial, the instant that trial
//! ends — replacing whatever licence the workspace held, reports that workspace, and leaves
//! it `UPGRADING` until the clock owes it `ACTIVE`; an association naming exactly what the
//! workspace already holds writes nothing.
//!
//! THE ONE-TRIAL RULE UNDER TEST: the instant a free trial ends belongs to the association
//! that STARTED that trial, so naming the trial the workspace is already in writes the
//! licence record again without moving that instant and without handing out a second span,
//! whatever the optional `Grafana-Token` header does between the calls — while a trial
//! something REPLACED or the clock ended is used up and is not handed back.
//!
//! The tables span what each rule generalises over: every value of the model's
//! `LicenseType` as the licence the workspace HOLDS (and holding none at all), crossed with
//! every value as the licence the request NAMES — so both the matching and the mismatching
//! pairings are rows — plus the Grafana Labs token at each published bound of its length,
//! the lifecycle an accepted call leaves behind and the ids that name no workspace.
//!
//! The licence a REMOVAL case starts from is written straight into the store, so each of
//! those cases starts from exactly one licence state and no association rule of its own
//! decides which states are reachable; every ASSOCIATION case goes through the operation.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::ops::types::LICENSE_TYPE_VALUES;
use service_com_amazonaws_grafana_awsgrafanacontrolplane::state::{
    service_state, FREE_TRIAL_PERIOD, LIFECYCLE_TRANSITION,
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

    /// That workspace's reported `grafanaToken`, or `None` when it reports none.
    fn grafana_token(&self) -> Option<String> {
        self.workspace()["grafanaToken"].as_str().map(str::to_string)
    }

    /// That workspace's reported `freeTrialExpiration`, in epoch seconds.
    fn free_trial_expiration(&self) -> Option<f64> {
        self.workspace()["freeTrialExpiration"].as_f64()
    }

    /// That workspace's reported `modified`, in epoch seconds.
    fn modified(&self) -> Option<f64> {
        self.workspace()["modified"].as_f64()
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
/// Written straight into the store, not through `AssociateLicense`, so a removal case
/// starts from exactly the licence state it names (see the module docs).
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
        for moved in [
            "licenseType",
            "freeTrialConsumed",
            "grafanaToken",
            "freeTrialExpiration",
            "status",
            "modified",
        ] {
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
            // The trial the workspace was in is given up here, and a trial given up
            // is not handed back.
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
            // Nothing was removed, so the workspace is still IN its trial: a trial
            // being used is not a trial used up.
            free_trial_consumed_after: false,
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

// ---------------------------------------------------------------------------
// `AssociateLicense`: the operation that WRITES the licence record read above.
// ---------------------------------------------------------------------------

/// Two Grafana Labs tokens, well within `GrafanaToken`'s published length bounds
/// (`@length(min: 1, max: 36)`), so a case can tell the token it associated from another.
/// Source: `smithy_query(query="operation",operation="AssociateLicense")`.
const FIRST_GRAFANA_TOKEN: &str = "glc-workspace-token-0001";
const SECOND_GRAFANA_TOKEN: &str = "glc-workspace-token-0002";

/// A Grafana Labs token of exactly `GrafanaToken`'s published length MINIMUM, 1 character.
const SHORTEST_GRAFANA_TOKEN: &str = "g";

/// A Grafana Labs token of exactly `GrafanaToken`'s published length MAXIMUM, 36
/// characters: 4 + 32.
const LONGEST_GRAFANA_TOKEN: &str = "glc-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// A Grafana Labs token one character PAST that maximum, 37 characters.
const OVERLONG_GRAFANA_TOKEN: &str = "glc-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// `AssociateLicense` on `id` for the licence `license_type`, carrying `grafana_token` in
/// the modelled `Grafana-Token` header when the case names one.
async fn associate(
    emulator: &Emulator,
    id: &str,
    license_type: &str,
    grafana_token: Option<&str>,
) -> Answer {
    let headers: Vec<(&str, &str)> = grafana_token
        .map(|token| vec![("grafana-token", token)])
        .unwrap_or_default();
    control_with_headers(
        emulator,
        "POST",
        &format!("/workspaces/{id}/licenses/{license_type}"),
        None,
        &headers,
    )
    .await
}

/// The `grafanaToken` the store holds for the workspace `id`, as persisted.
fn stored_grafana_token(emulator: &Emulator, id: &str) -> Option<String> {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let store = state.lock();
    store
        .workspaces
        .get(id)
        .and_then(|workspace| workspace.grafana_token.clone())
}

/// Move the end of the free trial the stored workspace `id` is in to an instant already
/// past, so the next read of the workspace materialises a trial the clock has ended.
///
/// Written straight into the store because the trial's own span is far longer than any
/// test: what is under test is that the record's end instant is what decides, not that a
/// case can wait for it.
fn end_free_trial_of(emulator: &Emulator, id: &str) {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let mut store = state.lock();
    let workspace = store
        .workspaces
        .get_mut(id)
        .unwrap_or_else(|| panic!("the store holds the workspace {id} this case created"));
    assert!(
        workspace.free_trial_expiration.is_some(),
        "the workspace {id} this case associated a free trial with must carry its end"
    );
    workspace.free_trial_expiration = Some(SystemTime::now() - Duration::from_secs(1));
}

/// The instant the store holds as the end of the free trial the workspace `id` is in, as
/// persisted.
fn stored_free_trial_end(emulator: &Emulator, id: &str) -> Option<SystemTime> {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let store = state.lock();
    store
        .workspaces
        .get(id)
        .and_then(|workspace| workspace.free_trial_expiration)
}

/// Move the end of the free trial the stored workspace `id` is in to a MARKER instant part
/// way through the trial, and answer that instant.
///
/// Written straight into the store, like [`end_free_trial_of`], because the trial's own
/// span is far longer than any test: an instant no association ever computes is what makes
/// a span the service restarted unmistakable, with no case waiting on a clock. The marker
/// is still in the future, so the trial is running when the case names it again.
fn mark_free_trial_end_of(emulator: &Emulator, id: &str) -> SystemTime {
    let marker = SystemTime::now() + FREE_TRIAL_PERIOD / 2;
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let mut store = state.lock();
    let workspace = store
        .workspaces
        .get_mut(id)
        .unwrap_or_else(|| panic!("the store holds the workspace {id} this case created"));
    assert!(
        workspace.free_trial_expiration.is_some(),
        "the workspace {id} this case associated a free trial with must carry its end"
    );
    workspace.free_trial_expiration = Some(marker);
    marker
}

/// One row of the association table: the association the case makes FIRST (if any), the
/// licence and token the request under test names, and the licence record the workspace
/// holds afterwards.
struct AssociationRow {
    case: &'static str,
    /// The licence and Grafana Labs token the case associates before the one under test.
    prior: Option<(&'static str, Option<&'static str>)>,
    requested: &'static str,
    token: Option<&'static str>,
    license_after: &'static str,
    token_after: Option<&'static str>,
    /// Whether the workspace is in a free trial afterwards, which is what makes
    /// `freeTrialExpiration` an instant the read reports.
    in_free_trial_after: bool,
    free_trial_consumed_after: bool,
    /// Whether this association changes the stored record at all.
    writes: bool,
}

/// Every pairing of a licence a workspace can already hold with a licence a request can
/// associate.
///
/// The licence values are the model's `LicenseType` value set, so the rows cover
/// associating each of them with a workspace holding none, with a workspace holding the
/// OTHER one, and with a workspace already holding it — the last of which is the pairing
/// that must write nothing. The coverage is asserted against the catalogue in
/// [`the_association_rows_cover_every_license_type_the_model_admits`].
fn association_rows() -> Vec<AssociationRow> {
    vec![
        AssociationRow {
            case: "a full enterprise licence onto a workspace holding none",
            prior: None,
            requested: ENTERPRISE,
            token: Some(FIRST_GRAFANA_TOKEN),
            license_after: ENTERPRISE,
            token_after: Some(FIRST_GRAFANA_TOKEN),
            in_free_trial_after: false,
            free_trial_consumed_after: false,
            writes: true,
        },
        AssociationRow {
            case: "a free trial onto a workspace holding none, naming no token",
            prior: None,
            requested: ENTERPRISE_FREE_TRIAL,
            token: None,
            license_after: ENTERPRISE_FREE_TRIAL,
            token_after: None,
            in_free_trial_after: true,
            // The trial has just STARTED: it is running, not fully used.
            free_trial_consumed_after: false,
            writes: true,
        },
        AssociationRow {
            case: "a free trial carrying a Grafana Labs token",
            prior: None,
            requested: ENTERPRISE_FREE_TRIAL,
            token: Some(FIRST_GRAFANA_TOKEN),
            license_after: ENTERPRISE_FREE_TRIAL,
            token_after: Some(FIRST_GRAFANA_TOKEN),
            in_free_trial_after: true,
            free_trial_consumed_after: false,
            writes: true,
        },
        AssociationRow {
            case: "a full licence replacing the free trial the workspace holds",
            prior: Some((ENTERPRISE_FREE_TRIAL, None)),
            requested: ENTERPRISE,
            token: Some(FIRST_GRAFANA_TOKEN),
            license_after: ENTERPRISE,
            token_after: Some(FIRST_GRAFANA_TOKEN),
            // The trial is over once the licence that was the trial is replaced, and the
            // trial it gave up stays given up.
            in_free_trial_after: false,
            free_trial_consumed_after: true,
            writes: true,
        },
        AssociationRow {
            case: "a free trial onto a workspace holding a full licence",
            prior: Some((ENTERPRISE, Some(FIRST_GRAFANA_TOKEN))),
            requested: ENTERPRISE_FREE_TRIAL,
            token: None,
            license_after: ENTERPRISE_FREE_TRIAL,
            token_after: None,
            in_free_trial_after: true,
            // The trial this association starts is running, not fully used.
            free_trial_consumed_after: false,
            writes: true,
        },
        AssociationRow {
            case: "a different Grafana Labs token for the licence the workspace holds",
            prior: Some((ENTERPRISE, Some(FIRST_GRAFANA_TOKEN))),
            requested: ENTERPRISE,
            token: Some(SECOND_GRAFANA_TOKEN),
            license_after: ENTERPRISE,
            token_after: Some(SECOND_GRAFANA_TOKEN),
            in_free_trial_after: false,
            free_trial_consumed_after: false,
            writes: true,
        },
        AssociationRow {
            case: "the enterprise licence and token the workspace already holds",
            prior: Some((ENTERPRISE, Some(FIRST_GRAFANA_TOKEN))),
            requested: ENTERPRISE,
            token: Some(FIRST_GRAFANA_TOKEN),
            license_after: ENTERPRISE,
            token_after: Some(FIRST_GRAFANA_TOKEN),
            in_free_trial_after: false,
            free_trial_consumed_after: false,
            writes: false,
        },
        AssociationRow {
            case: "the free trial the workspace is already in, named again",
            prior: Some((ENTERPRISE_FREE_TRIAL, None)),
            requested: ENTERPRISE_FREE_TRIAL,
            token: None,
            license_after: ENTERPRISE_FREE_TRIAL,
            token_after: None,
            in_free_trial_after: true,
            // The trial the first association started is still running.
            free_trial_consumed_after: false,
            writes: false,
        },
    ]
}

/// The catalogue the association rows are built from is the model's own, and every value in
/// it is exercised from each side — onto a workspace holding nothing, onto one holding
/// another licence, and onto one already holding it.
#[test]
fn the_association_rows_cover_every_license_type_the_model_admits() {
    for license_type in LICENSE_TYPE_VALUES {
        assert!(
            association_rows()
                .iter()
                .any(|row| row.prior.is_none() && row.requested == *license_type),
            "case {license_type:?}: no row associates this licence with a workspace \
             holding none"
        );
        assert!(
            association_rows().iter().any(|row| row
                .prior
                .is_some_and(|(held, _)| held != *license_type)
                && row.requested == *license_type),
            "case {license_type:?}: no row associates this licence with a workspace \
             holding another one"
        );
        assert!(
            association_rows().iter().any(|row| row
                .prior
                .is_some_and(|(held, _)| held == *license_type)
                && row.requested == *license_type),
            "case {license_type:?}: no row associates this licence with a workspace \
             already holding it"
        );
    }
}

/// THE RULE: an association writes the licence the request names, the Grafana Labs token it
/// carries and — for a free trial — the instant that trial ends onto the workspace, and
/// reports it; an association naming exactly what the workspace already holds writes
/// nothing.
#[tokio::test]
async fn an_association_writes_the_license_record_the_request_names() {
    for row in association_rows() {
        // A fresh store per row: no row can pass on another's write.
        let emulator = emulator();
        let id = active_workspace(&emulator).await;
        if let Some((license_type, token)) = row.prior {
            let first = associate(&emulator, &id, license_type, token).await;
            assert_eq!(
                first.status, 202,
                "case {:?}: the licence this case starts from must be associated, got {} \
                 with {:?}",
                row.case, first.status, first.body
            );
            await_status(&emulator, &id, "ACTIVE").await;
        }
        let before = describe(&emulator, &id).await;

        let associated = associate(&emulator, &id, row.requested, row.token).await;
        assert_eq!(
            associated.status, 202,
            "case {:?}: expected HTTP 202, got {} with {:?}",
            row.case, associated.status, associated.body
        );
        assert_eq!(
            associated.license_type().as_deref(),
            Some(row.license_after),
            "case {:?}: expected the answer to report licenseType {:?}, got {:?}",
            row.case,
            row.license_after,
            associated.license_type()
        );
        assert_eq!(
            associated.grafana_token().as_deref(),
            row.token_after,
            "case {:?}: expected the answer to report grafanaToken {:?}, got {:?}",
            row.case,
            row.token_after,
            associated.grafana_token()
        );
        assert_eq!(
            associated.free_trial_consumed(),
            Some(row.free_trial_consumed_after),
            "case {:?}: expected freeTrialConsumed {}, got {:?}",
            row.case,
            row.free_trial_consumed_after,
            associated.free_trial_consumed()
        );
        assert_eq!(
            associated.free_trial_expiration().is_some(),
            row.in_free_trial_after,
            "case {:?}: expected a reported freeTrialExpiration: {}, got {:?}",
            row.case,
            row.in_free_trial_after,
            associated.workspace()
        );
        // A licence associated through this operation ties the workspace to a Grafana Labs
        // account, which has no end: only a free trial reports one.
        assert_eq!(
            associated.workspace()["licenseExpiration"],
            Value::Null,
            "case {:?}: a licence associated here must report no licenseExpiration, \
             got {:?}",
            row.case,
            associated.workspace()
        );

        // The licence record is in the STORE, so every later read reports it.
        assert_eq!(
            stored_license_type(&emulator, &id).as_deref(),
            Some(row.license_after),
            "case {:?}: expected the store to hold licenseType {:?}",
            row.case,
            row.license_after
        );
        assert_eq!(
            stored_grafana_token(&emulator, &id).as_deref(),
            row.token_after,
            "case {:?}: expected the store to hold grafanaToken {:?}",
            row.case,
            row.token_after
        );
        let after = describe(&emulator, &id).await;
        assert_eq!(
            (
                after.license_type().as_deref(),
                after.grafana_token().as_deref(),
                after.free_trial_consumed(),
                after.free_trial_expiration().is_some(),
            ),
            (
                Some(row.license_after),
                row.token_after,
                Some(row.free_trial_consumed_after),
                row.in_free_trial_after,
            ),
            "case {:?}: expected DescribeWorkspace to report the licence record the \
             association stored, got {:?}",
            row.case,
            after.body
        );

        if row.writes {
            // The upgrade is accepted, not finished.
            assert_eq!(
                associated.workspace_status(),
                "UPGRADING",
                "case {:?}: expected the accepted association to leave the workspace \
                 UPGRADING, got {:?}",
                row.case,
                associated.workspace()
            );
            // Nothing but the licence record moved.
            assert_eq!(
                apart_from_the_license(associated.workspace()),
                apart_from_the_license(before.workspace()),
                "case {:?}: an association must leave every other member of the \
                 workspace as it was",
                row.case
            );
            if row.in_free_trial_after {
                // The trial ends one trial span after the call that started it, read off
                // the answer itself rather than off any clock this case can see.
                let expiration = associated
                    .free_trial_expiration()
                    .expect("a workspace in a free trial reports when it ends");
                let modified = associated
                    .modified()
                    .expect("every workspace reports when it was last modified");
                let span = expiration - modified;
                assert!(
                    (span - FREE_TRIAL_PERIOD.as_secs_f64()).abs() < 1.0,
                    "case {:?}: expected the free trial to end {} seconds after the \
                     association, got {span}",
                    row.case,
                    FREE_TRIAL_PERIOD.as_secs()
                );
            }
        } else {
            // There was nothing to associate that the workspace did not already hold, so
            // nothing — `modified` and `status` included — was written.
            assert_eq!(
                associated.workspace(),
                before.workspace(),
                "case {:?}: an association that changes no licence record must write \
                 nothing",
                row.case
            );
        }
    }
}

/// THE RULE from the clock's side: the workspace an accepted association left `UPGRADING`
/// settles back to `ACTIVE` still holding the licence, and every read of the workspace —
/// the description and the summary `ListWorkspaces` pages — reports that licence record.
#[tokio::test]
async fn an_accepted_association_settles_and_every_read_reports_it() {
    for license_type in LICENSE_TYPE_VALUES {
        let emulator = emulator();
        let id = active_workspace(&emulator).await;

        let associated = associate(&emulator, &id, license_type, Some(FIRST_GRAFANA_TOKEN)).await;
        assert_eq!(
            (associated.status, associated.workspace_status()),
            (202, "UPGRADING"),
            "case {license_type:?}: expected an accepted association, got {} with {:?}",
            associated.status,
            associated.body
        );

        await_status(&emulator, &id, "ACTIVE").await;
        let settled = describe(&emulator, &id).await;
        assert_eq!(
            (
                settled.license_type().as_deref(),
                settled.grafana_token().as_deref()
            ),
            (Some(*license_type), Some(FIRST_GRAFANA_TOKEN)),
            "case {license_type:?}: the settled workspace must still hold the licence, \
             got {:?}",
            settled.body
        );

        let listed = control(&emulator, "GET", "/workspaces", None).await;
        let summary = listed.body["workspaces"]
            .as_array()
            .unwrap_or_else(|| panic!("case {license_type:?}: ListWorkspaces answers a list"))
            .iter()
            .find(|summary| summary["id"].as_str() == Some(id.as_str()))
            .unwrap_or_else(|| {
                panic!("case {license_type:?}: ListWorkspaces must report the workspace {id}")
            })
            .clone();
        assert_eq!(
            (
                summary["licenseType"].as_str(),
                summary["grafanaToken"].as_str()
            ),
            (Some(*license_type), Some(FIRST_GRAFANA_TOKEN)),
            "case {license_type:?}: the summary must report the licence record too, \
             got {summary:?}"
        );
    }
}

/// THE RULE for the token the upgrade needs: the full Grafana Enterprise licence ties the
/// workspace to a Grafana Labs account, so a request naming it and carrying no token is
/// refused with the modelled 400 `ValidationException` and nothing is written.
#[tokio::test]
async fn a_full_license_without_a_grafana_labs_token_is_refused() {
    let emulator = emulator();
    let id = active_workspace(&emulator).await;

    let refused = associate(&emulator, &id, ENTERPRISE, None).await;
    assert_eq!(
        (refused.status, refused.error_code()),
        (400, "ValidationException"),
        "expected 400 ValidationException, got {} with {:?}",
        refused.status,
        refused.body
    );
    assert_eq!(
        refused.message(),
        format!("grafanaToken is required when licenseType is {ENTERPRISE}"),
        "expected the refusal to name the member it needed, got {:?}",
        refused.message()
    );
    assert_eq!(
        refused.body["fieldList"][0]["name"].as_str(),
        Some("grafanaToken"),
        "expected the refusal to list the member at fault, got {:?}",
        refused.body
    );

    let described = describe(&emulator, &id).await;
    assert_eq!(
        (
            described.license_type(),
            described.workspace_status(),
            stored_license_type(&emulator, &id)
        ),
        (None, "ACTIVE", None),
        "a refused association must write nothing, got {:?}",
        described.body
    );
}

/// THE RULE for the token's own bounds: a token at either published bound of
/// `GrafanaToken`'s `@length(min: 1, max: 36)` is associated and reported, and one past
/// that maximum is refused with HTTP 400.
#[tokio::test]
async fn a_grafana_labs_token_is_accepted_at_each_published_bound() {
    // (case, the token, whether the association is accepted)
    let rows: [(&str, &str, bool); 3] = [
        ("a token at the length minimum", SHORTEST_GRAFANA_TOKEN, true),
        ("a token at the length maximum", LONGEST_GRAFANA_TOKEN, true),
        (
            "a token one character past the maximum",
            OVERLONG_GRAFANA_TOKEN,
            false,
        ),
    ];
    for (case, token, accepted) in rows {
        let emulator = emulator();
        let id = active_workspace(&emulator).await;
        let answered = associate(&emulator, &id, ENTERPRISE, Some(token)).await;
        if accepted {
            assert_eq!(
                (answered.status, answered.grafana_token().as_deref()),
                (202, Some(token)),
                "case {case:?}: expected the token to be associated, got {} with {:?}",
                answered.status,
                answered.body
            );
        } else {
            assert_eq!(
                answered.status, 400,
                "case {case:?}: expected HTTP 400, got {} with {:?}",
                answered.status, answered.body
            );
            assert_eq!(
                stored_grafana_token(&emulator, &id),
                None,
                "case {case:?}: a refused association must write no token"
            );
        }
    }
}

/// THE RULE for the one free trial a workspace gets: a trial that has been fully used is
/// not handed back, so associating one with a workspace whose trial is already used up is
/// refused with the modelled 400 `ValidationException` and nothing is written.
///
/// Both ways a trial is used up are rows: the removal that takes it off the workspace, and
/// the full licence that replaces it.
#[tokio::test]
async fn a_free_trial_already_used_up_is_not_handed_back() {
    // (case, how the trial the workspace started in is used up)
    let rows: [(&str, bool); 2] = [
        ("the trial was removed", true),
        ("the trial was replaced by a full licence", false),
    ];
    for (case, removed) in rows {
        let emulator = emulator();
        let id = active_workspace(&emulator).await;
        assert_eq!(
            associate(&emulator, &id, ENTERPRISE_FREE_TRIAL, None)
                .await
                .status,
            202,
            "case {case:?}: the free trial this case starts in must be associated"
        );
        await_status(&emulator, &id, "ACTIVE").await;
        if removed {
            assert_eq!(
                disassociate(&emulator, &id, ENTERPRISE_FREE_TRIAL).await.status,
                202,
                "case {case:?}: the removal this case needs must be accepted"
            );
        } else {
            assert_eq!(
                associate(&emulator, &id, ENTERPRISE, Some(FIRST_GRAFANA_TOKEN))
                    .await
                    .status,
                202,
                "case {case:?}: the full licence this case needs must be associated"
            );
        }
        await_status(&emulator, &id, "ACTIVE").await;
        let held_before = describe(&emulator, &id).await;

        let refused = associate(&emulator, &id, ENTERPRISE_FREE_TRIAL, None).await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {} with {:?}",
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.message(),
            format!(
                "workspace {id} has already fully used its Grafana Enterprise free trial"
            ),
            "case {case:?}: expected the refusal to name the workspace and the trial, \
             got {:?}",
            refused.message()
        );
        assert_eq!(
            refused.body["fieldList"][0]["name"].as_str(),
            Some("licenseType"),
            "case {case:?}: the refusal must list the member at fault, got {:?}",
            refused.body
        );
        let after = describe(&emulator, &id).await;
        assert_eq!(
            after.workspace(),
            held_before.workspace(),
            "case {case:?}: a refused association must write nothing"
        );
    }
}

/// THE RULE the clock owes a free trial: the trial is over at the instant the record says
/// it ends, whether or not anybody called — from then on the workspace holds no licence,
/// the trial stays consumed, and no further trial can be associated with it.
#[tokio::test]
async fn a_free_trial_is_over_at_the_instant_the_record_carries() {
    let emulator = emulator();
    let id = active_workspace(&emulator).await;
    assert_eq!(
        associate(&emulator, &id, ENTERPRISE_FREE_TRIAL, Some(FIRST_GRAFANA_TOKEN))
            .await
            .status,
        202,
        "the free trial this case runs out must be associated"
    );
    await_status(&emulator, &id, "ACTIVE").await;
    end_free_trial_of(&emulator, &id);

    let described = describe(&emulator, &id).await;
    assert_eq!(
        (
            described.license_type(),
            described.grafana_token(),
            described.free_trial_expiration(),
            described.free_trial_consumed(),
        ),
        (None, None, None, Some(true)),
        "a workspace whose free trial has ended must hold no licence and keep the trial \
         consumed, got {:?}",
        described.body
    );
    assert_eq!(
        (
            stored_license_type(&emulator, &id),
            stored_grafana_token(&emulator, &id)
        ),
        (None, None),
        "the ended trial must be gone from the stored record too"
    );

    let refused = associate(&emulator, &id, ENTERPRISE_FREE_TRIAL, None).await;
    assert_eq!(
        (refused.status, refused.error_code()),
        (400, "ValidationException"),
        "a trial that has run out must not be handed back, got {} with {:?}",
        refused.status,
        refused.body
    );
}

/// One row of the repeated-free-trial table: the Grafana Labs token the association that
/// STARTS the trial carries, and the one the association naming that same trial again
/// carries.
///
/// `GrafanaToken` is OPTIONAL for a free trial — only the full enterprise licence
/// documents a token as required — so the rows differ along what that header does between
/// the two calls: absent then present, present then another value, present then absent,
/// unchanged, and at each published bound of `GrafanaToken`'s `@length(min: 1, max: 36)`.
/// Source: `smithy_query(query="operation",operation="AssociateLicense")`.
struct TrialRepeatRow {
    case: &'static str,
    first_token: Option<&'static str>,
    repeat_token: Option<&'static str>,
}

fn trial_repeat_rows() -> Vec<TrialRepeatRow> {
    vec![
        TrialRepeatRow {
            case: "no token, then a token",
            first_token: None,
            repeat_token: Some(FIRST_GRAFANA_TOKEN),
        },
        TrialRepeatRow {
            case: "a token, then another one",
            first_token: Some(FIRST_GRAFANA_TOKEN),
            repeat_token: Some(SECOND_GRAFANA_TOKEN),
        },
        TrialRepeatRow {
            case: "a token, then none",
            first_token: Some(FIRST_GRAFANA_TOKEN),
            repeat_token: None,
        },
        TrialRepeatRow {
            case: "the same token twice",
            first_token: Some(FIRST_GRAFANA_TOKEN),
            repeat_token: Some(FIRST_GRAFANA_TOKEN),
        },
        TrialRepeatRow {
            case: "no token either time",
            first_token: None,
            repeat_token: None,
        },
        TrialRepeatRow {
            case: "then a token of the shortest published length",
            first_token: Some(FIRST_GRAFANA_TOKEN),
            repeat_token: Some(SHORTEST_GRAFANA_TOKEN),
        },
        TrialRepeatRow {
            case: "then a token of the longest published length",
            first_token: Some(FIRST_GRAFANA_TOKEN),
            repeat_token: Some(LONGEST_GRAFANA_TOKEN),
        },
    ]
}

/// THE RULE for a trial already running: a workspace gets ONE free trial, so the instant
/// that trial ends belongs to the association that STARTED it — naming the free trial the
/// workspace is already in writes the licence record again but never moves that instant and
/// never hands out a second span, whatever the `Grafana-Token` header does between the
/// calls, and the trial still running is not yet a trial the workspace has fully used, so a
/// further association of it is accepted rather than refused.
#[tokio::test]
async fn naming_the_free_trial_a_workspace_is_in_never_restarts_its_span() {
    for row in trial_repeat_rows() {
        // A fresh store per row: no row can pass on another's write.
        let emulator = emulator();
        let id = active_workspace(&emulator).await;
        let started = associate(&emulator, &id, ENTERPRISE_FREE_TRIAL, row.first_token).await;
        assert_eq!(
            started.status, 202,
            "case {:?}: the free trial this case starts must be associated, got {} with {:?}",
            row.case, started.status, started.body
        );
        await_status(&emulator, &id, "ACTIVE").await;
        // The instant this trial is due to end, part way through the trial, so a span the
        // service restarted could not be mistaken for it.
        let trial_end = mark_free_trial_end_of(&emulator, &id);
        let before = describe(&emulator, &id).await;

        let repeated = associate(&emulator, &id, ENTERPRISE_FREE_TRIAL, row.repeat_token).await;
        assert_eq!(
            repeated.status, 202,
            "case {:?}: expected HTTP 202, got {} with {:?}",
            row.case, repeated.status, repeated.body
        );
        assert_eq!(
            (
                repeated.license_type().as_deref(),
                repeated.grafana_token().as_deref(),
                repeated.free_trial_consumed(),
            ),
            (
                Some(ENTERPRISE_FREE_TRIAL),
                row.repeat_token,
                Some(false)
            ),
            "case {:?}: expected the workspace to hold the free trial tied to the token \
             the repeat names, got {:?}",
            row.case,
            repeated.workspace()
        );
        // THE SPAN: the trial still ends at the instant it was already due to end.
        assert_eq!(
            stored_free_trial_end(&emulator, &id),
            Some(trial_end),
            "case {:?}: expected the stored trial to keep ending at the instant the \
             association that started it set, got {:?}",
            row.case,
            stored_free_trial_end(&emulator, &id)
        );
        assert_eq!(
            repeated.free_trial_expiration(),
            before.free_trial_expiration(),
            "case {:?}: expected the reported freeTrialExpiration to be unmoved ({:?}), \
             got {:?}",
            row.case,
            before.free_trial_expiration(),
            repeated.free_trial_expiration()
        );

        // Every later read reports the same trial end.
        await_status(&emulator, &id, "ACTIVE").await;
        let after = describe(&emulator, &id).await;
        assert_eq!(
            (
                after.license_type().as_deref(),
                after.grafana_token().as_deref(),
                after.free_trial_consumed(),
                after.free_trial_expiration(),
            ),
            (
                Some(ENTERPRISE_FREE_TRIAL),
                row.repeat_token,
                Some(false),
                before.free_trial_expiration(),
            ),
            "case {:?}: expected DescribeWorkspace to report the trial the first \
             association started, got {:?}",
            row.case,
            after.body
        );

        // The trial is being used, not used UP: the workspace is not recorded as having
        // fully used a trial it is still in, so naming it again is accepted — and keeps
        // the same end instant — rather than refused.
        let again = associate(
            &emulator,
            &id,
            ENTERPRISE_FREE_TRIAL,
            Some(SECOND_GRAFANA_TOKEN),
        )
        .await;
        assert_eq!(
            (again.status, again.error_code()),
            (202, ""),
            "case {:?}: expected a further association of the running trial to be \
             accepted, got {} with {:?}",
            row.case,
            again.status,
            again.body
        );
        assert_eq!(
            stored_free_trial_end(&emulator, &id),
            Some(trial_end),
            "case {:?}: expected the trial end to stay where the first association put \
             it, got {:?}",
            row.case,
            stored_free_trial_end(&emulator, &id)
        );
    }
}

/// THE RULE where the trial DOES end: a free trial that something replaced is used up, so
/// the workspace keeps the consumption and no further trial can be associated with it —
/// which is what tells a trial carried on from a trial replaced.
#[tokio::test]
async fn a_free_trial_replaced_by_the_full_license_is_used_up() {
    let emulator = emulator();
    let id = active_workspace(&emulator).await;
    assert_eq!(
        associate(&emulator, &id, ENTERPRISE_FREE_TRIAL, None)
            .await
            .status,
        202,
        "the free trial this case replaces must be associated"
    );
    await_status(&emulator, &id, "ACTIVE").await;
    mark_free_trial_end_of(&emulator, &id);

    let upgraded = associate(&emulator, &id, ENTERPRISE, Some(FIRST_GRAFANA_TOKEN)).await;
    assert_eq!(
        (
            upgraded.status,
            upgraded.license_type().as_deref(),
            upgraded.free_trial_expiration(),
            upgraded.free_trial_consumed(),
        ),
        (202, Some(ENTERPRISE), None, Some(true)),
        "a full licence replacing a running trial must end that trial and keep it \
         consumed, got {} with {:?}",
        upgraded.status,
        upgraded.body
    );
    assert_eq!(
        stored_free_trial_end(&emulator, &id),
        None,
        "the replaced trial must carry no end instant any more, got {:?}",
        stored_free_trial_end(&emulator, &id)
    );

    await_status(&emulator, &id, "ACTIVE").await;
    let refused = associate(&emulator, &id, ENTERPRISE_FREE_TRIAL, None).await;
    assert_eq!(
        (refused.status, refused.error_code()),
        (400, "ValidationException"),
        "a trial the full licence replaced must not be handed back, got {} with {:?}",
        refused.status,
        refused.body
    );
}

/// THE RULE for an id that names no workspace: nothing is associated and the call is
/// refused with the modelled 404 `ResourceNotFoundException`, naming the workspace it
/// looked for.
#[tokio::test]
async fn an_association_with_a_workspace_id_naming_no_workspace_is_refused() {
    let account = ::engine::emulator_account_id();
    for license_type in LICENSE_TYPE_VALUES {
        let emulator = emulator();
        let gone = active_workspace(&emulator).await;
        assert_eq!(
            control(&emulator, "DELETE", &format!("/workspaces/{gone}"), None)
                .await
                .status,
            202,
            "case {license_type:?}: the delete this case needs must be accepted"
        );
        await_removed(&emulator, &gone).await;
        // (case, the id that names no workspace)
        let unknown: [(&str, &str); 2] = [
            ("an id no create ever minted", UNMINTED_WORKSPACE_ID),
            ("the id of a workspace already removed", gone.as_str()),
        ];

        for (case, id) in unknown {
            let refused = associate(&emulator, id, license_type, Some(FIRST_GRAFANA_TOKEN)).await;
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
        }
    }
}
