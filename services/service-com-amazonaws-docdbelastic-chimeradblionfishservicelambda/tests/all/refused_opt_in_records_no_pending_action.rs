// SPDX-License-Identifier: CC0-1.0

//! Which refusal an opt-in naming a resource this service does not hold is answered, and what a
//! refused opt-in leaves behind.
//!
//! THE RULE: `ApplyPendingMaintenanceAction` is a request about the pending actions OF a resource,
//! so the resource is resolved against state BEFORE any member is judged against a value domain
//! only the documentation states: a `resourceArn` no cluster of this service is stored under is
//! answered the cluster class's not-found refusal — HTTP 404 `ResourceNotFoundException`, that
//! class's fixed sentence, with the ARN reported in `resourceId` and the class in `resourceType` —
//! whatever `applyAction`, `optInType` and `applyOn` the request carried. And an opt-in that is
//! refused, for the missing resource or for a member's domain, RECORDS NOTHING: no pending action
//! exists for the ARN it named afterwards, and the actions of the clusters this service does hold
//! are exactly the ones it published.
//!
//! The rows span what the rule generalises over: WHICH absent identifier the opt-in names (an id
//! nothing was created under, an id spelled as a name, the identifier of another resource class of
//! this service, an identifier in another region, and the ARN of a cluster that WAS created and
//! then deleted), WHICH action the request asks for (each action the documentation lists, and
//! spellings outside that list), and WHICH opt-in the request asks for (every `optInType` the
//! operation accepts, with the date member `APPLY_ON` requires named in the documented form,
//! named outside it, and omitted).
//!
//! Every assertion goes through the real request path, and the store is read back through the two
//! implemented readers, so what the suite pins is the emulator's HTTP behaviour rather than an
//! internal helper.

use serde_json::{json, Value};
use service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::ops::types::PendingMaintenanceActionDetails;
use service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::state;
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

// The `@httpLabel` percent-encoder already exists beside this suite, for the same ARNs: this
// suite addresses a resource through that one rather than a second copy of URI encoding.
use crate::error_type_header_form::label;

/// The region the suite signs with.
const REGION: &str = "eu-central-1";

/// The account id every emulated ARN carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The sentence a cluster lookup that finds nothing answers, spelled out here rather than read off
/// the crate so a change of wording fails this suite.
const CLUSTER_NOT_FOUND: &str = "Unable to find the cluster";

/// The AWS resource type name a cluster's refusals report in `resourceType`.
///
/// Source: `smithy_query(query="shape", shape="ResourceNotFoundException")` — "The type of the
/// resource that could not be found"; the elastic cluster resource is `Cluster`.
const CLUSTER_TYPE: &str = "Cluster";

/// The maintenance actions a caller may ask to have applied.
///
/// Source: `ApplyPendingMaintenanceActionInput$applyAction` doc — "Valid actions are:
/// ENGINE_UPDATE ENGINE_UPGRADE SECURITY_UPDATE OS_UPDATE MASTER_USER_PASSWORD_UPDATE".
const DOCUMENTED_ACTIONS: [&str; 5] = [
    "ENGINE_UPDATE",
    "ENGINE_UPGRADE",
    "SECURITY_UPDATE",
    "OS_UPDATE",
    "MASTER_USER_PASSWORD_UPDATE",
];

/// Spellings the documented list above does NOT carry, each well within the modelled
/// `InputString` length so the request itself is well formed.
const UNDOCUMENTED_ACTIONS: [&str; 3] = [
    // The spelling the Amazon RDS view of DocumentDB maintenance uses for the same surface.
    "system-update",
    // A documented action, lowercased.
    "os_update",
    // A documented action with trailing space.
    "ENGINE_UPDATE ",
];

/// A date in the documented `applyOn` form.
///
/// Source: `ApplyPendingMaintenanceActionInput$applyOn` doc — "Format: yyyy/MM/dd
/// HH:mm-yyyy/MM/dd HH:mm".
const APPLY_ON_WINDOW: &str = "2027/03/14 02:00-2027/03/14 03:00";

/// A SigV4 `Authorization` header for this service in [`REGION`].
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{REGION}/docdb-elastic/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=deadbeef"
    )
}

/// One emulator: the shared engine plus a router carrying only this service. The engine is handed
/// back as well, because nothing in this service SCHEDULES a maintenance action — the real service
/// does — so the suite writes the action it needs onto the cluster's own record in that same store.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (router, engine)
}

/// Send one request and return its status and parsed JSON body (`Value::Null` when the body is
/// empty).
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://docdb-elastic.{REGION}.amazonaws.com{path}"))
        .header("host", format!("docdb-elastic.{REGION}.amazonaws.com"))
        .header("authorization", authorization())
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The wire error code of an error response (`__type`, bare or namespaced).
fn error_code(body: &Value) -> String {
    let raw = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>");
    raw.rsplit('#').next().unwrap_or(raw).to_string()
}

/// The `message` member of an error response.
fn message_of(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// An ARN of `segment` kind in `region`: well formed, so a refusal of it can only be about the
/// resource it names.
fn arn_of(region: &str, segment: &str, id: &str) -> String {
    format!("arn:aws:docdb-elastic:{region}:{ACCOUNT}:{segment}/{id}")
}

/// Create one cluster and return its `clusterArn`.
async fn create_cluster(router: &MultiServiceRouter, name: &str) -> String {
    let (status, response) = call(
        router,
        "POST",
        "/cluster",
        Some(json!({
            "clusterName": name,
            "authType": "PLAIN_TEXT",
            "adminUserName": "admin",
            "adminUserPassword": "Secret123!",
            "shardCapacity": 2,
            "shardCount": 1,
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {name:?}: CreateCluster must answer 200, got {status} with {response}"
    );
    response["cluster"]["clusterArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: the created cluster must carry its ARN"))
        .to_string()
}

/// Write the maintenance actions the suite needs onto a cluster's own record, the way the real
/// service schedules one: a cluster this emulator has just created has nothing pending.
fn schedule(
    engine: &engine::InMemoryEngine,
    cluster_arn: &str,
    actions: Vec<PendingMaintenanceActionDetails>,
) {
    let store = state::service_state(engine).expect("this service's store in the shared engine");
    let mut guard = store.lock();
    let record = guard
        .clusters
        .get_mut(cluster_arn)
        .unwrap_or_else(|| panic!("the cluster {cluster_arn} must be in the store"));
    record.pending_maintenance_actions = actions;
}

/// One action as the service publishes it, with no date of its own and no opt-in recorded.
fn scheduled(action: &str) -> PendingMaintenanceActionDetails {
    PendingMaintenanceActionDetails {
        action: action.to_string(),
        auto_applied_after_date: None,
        forced_apply_date: None,
        opt_in_status: None,
        current_apply_date: None,
        description: Some(format!("{action} is pending for this cluster")),
    }
}

/// An `ApplyPendingMaintenanceAction` request body.
fn apply_body(resource_arn: &str, action: &str, opt_in_type: &str, apply_on: Option<&str>) -> Value {
    let mut body = json!({
        "resourceArn": resource_arn,
        "applyAction": action,
        "optInType": opt_in_type,
    });
    if let Some(date) = apply_on {
        body["applyOn"] = json!(date);
    }
    body
}

/// Every opt-in the operation accepts, and — for the one that requires a date of its own — the
/// date named in the documented form, named outside it, and omitted.
///
/// Source: `smithy_query(query="shape", shape="OptInType")` reports the wire values as
/// `IMMEDIATE` / `NEXT_MAINTENANCE` / `APPLY_ON` / `UNDO_OPT_IN`.
fn opt_in_variants() -> Vec<(&'static str, Option<&'static str>)> {
    vec![
        ("IMMEDIATE", None),
        ("NEXT_MAINTENANCE", None),
        ("UNDO_OPT_IN", None),
        ("APPLY_ON", Some(APPLY_ON_WINDOW)),
        ("APPLY_ON", Some("nightly")),
        ("APPLY_ON", None),
    ]
}

/// Assert `response` is the cluster class's not-found refusal for `resource_arn`.
fn assert_cluster_not_found(case: &str, resource_arn: &str, status: u16, response: &Value) {
    assert_eq!(
        (
            status,
            error_code(response).as_str(),
            message_of(response).as_str()
        ),
        (404, "ResourceNotFoundException", CLUSTER_NOT_FOUND),
        "case {case:?}: expected the cluster not-found refusal, got {status} with {response}"
    );
    assert_eq!(
        response.get("resourceId").and_then(Value::as_str),
        Some(resource_arn),
        "case {case:?}: the refusal must report the identifier it was handed, got {response}"
    );
    assert_eq!(
        response.get("resourceType").and_then(Value::as_str),
        Some(CLUSTER_TYPE),
        "case {case:?}: the refusal must report the resource class it looked up, got {response}"
    );
}

/// The whole `ListPendingMaintenanceActions` page, asserting the read succeeded.
async fn listing(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let (status, response) = call(router, "GET", "/pending-actions?maxResults=100", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListPendingMaintenanceActions must answer 200, got {status} with \
         {response}"
    );
    response["resourcePendingMaintenanceActions"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the required list member is missing: {response}"))
        .clone()
}

/// The `resourcePendingMaintenanceAction` view `GetPendingMaintenanceAction` reports for one
/// cluster, asserting the read succeeded.
async fn pending_view(router: &MultiServiceRouter, case: &str, cluster_arn: &str) -> Value {
    let path = format!("/pending-action/{}", label(cluster_arn));
    let (status, response) = call(router, "GET", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetPendingMaintenanceAction must answer 200, got {status} with {response}"
    );
    response["resourcePendingMaintenanceAction"].clone()
}

/// Assert nothing in this service's store holds a pending action for `absent`: the typed reader
/// still answers that cluster's not-found refusal, and the listing carries no entry for it.
async fn assert_no_pending_action_for(router: &MultiServiceRouter, case: &str, absent: &str) {
    let path = format!("/pending-action/{}", label(absent));
    let (status, response) = call(router, "GET", &path, None).await;
    assert_cluster_not_found(
        &format!("{case} / read back through GetPendingMaintenanceAction"),
        absent,
        status,
        &response,
    );
    let listed = listing(router, case).await;
    assert!(
        listed
            .iter()
            .all(|view| view["resourceArn"].as_str() != Some(absent)),
        "case {case:?}: a refused opt-in must create no pending-action record for the ARN it \
         named, got {listed:?}"
    );
}

#[tokio::test]
async fn an_opt_in_naming_no_cluster_is_the_not_found_of_that_class_and_records_nothing() {
    let (router, engine) = emulator();

    // A cluster WITH an action pending exists throughout, so every row below names a resource
    // genuinely absent from a store that is not empty — and so the suite can show the refused
    // calls left the actions this service does hold untouched.
    let present = create_cluster(&router, "resolvedbeforemembers").await;
    schedule(&engine, &present, vec![scheduled(DOCUMENTED_ACTIONS[3])]);
    let baseline = pending_view(&router, "the cluster that is there", &present).await;

    // A cluster that was created and then deleted: its ARN is as well formed as an ARN gets, and
    // the record is gone rather than flagged, so the opt-in must answer for a resource that is
    // not there rather than for the action it asked for.
    let deleted = create_cluster(&router, "deletedbeforeoptin").await;
    let (status, response) = call(
        &router,
        "DELETE",
        &format!("/cluster/{}", label(&deleted)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "DeleteCluster must answer 200, got {status} with {response}"
    );

    let identifiers: Vec<(&str, String)> = vec![
        (
            "a cluster id nothing was created under",
            arn_of(REGION, "cluster", "00000000-0000-0000-0000-000000000000"),
        ),
        (
            "a cluster id spelled as a name",
            arn_of(REGION, "cluster", "never-created"),
        ),
        (
            "the identifier of another resource class of this service",
            arn_of(
                REGION,
                "cluster-snapshot",
                "11111111-1111-1111-1111-111111111111",
            ),
        ),
        (
            "a cluster id in another region",
            arn_of(
                "us-east-2",
                "cluster",
                "22222222-2222-2222-2222-222222222222",
            ),
        ),
        ("the ARN of a cluster that was deleted", deleted.clone()),
    ];

    for (which, absent) in &identifiers {
        for action in DOCUMENTED_ACTIONS.iter().chain(UNDOCUMENTED_ACTIONS.iter()) {
            for (opt_in_type, apply_on) in opt_in_variants() {
                let case =
                    format!("{which} / applyAction {action:?} / optInType {opt_in_type} / applyOn {apply_on:?}");
                let (status, response) = call(
                    &router,
                    "POST",
                    "/pending-action",
                    Some(apply_body(absent, action, opt_in_type, apply_on)),
                )
                .await;
                assert_cluster_not_found(&case, absent, status, &response);
            }
        }
        // Nothing the refused calls carried was recorded for the ARN they named.
        assert_no_pending_action_for(&router, which, absent).await;
    }

    // And the cluster this service does hold still publishes exactly the action it was scheduled
    // with: a refusal about one resource writes nothing on another.
    let after = pending_view(&router, "the cluster that is there", &present).await;
    assert_eq!(
        after, baseline,
        "the actions of an existing cluster must survive every refused opt-in: expected \
         {baseline}, got {after}"
    );
    let listed = listing(&router, "the cluster that is there").await;
    assert_eq!(
        listed.len(),
        1,
        "only the one cluster with an action pending may be listed, got {listed:?}"
    );
}

#[tokio::test]
async fn a_member_refused_once_the_cluster_is_there_records_nothing_either() {
    // The other side of the rule: the member's documented domain is reached as soon as the
    // resource resolves — which is what makes the 404s above an answer about the resource, not a
    // value this service stopped judging — and such a refusal records nothing either.
    let (router, engine) = emulator();
    let cluster_arn = create_cluster(&router, "memberdomainholds").await;
    schedule(&engine, &cluster_arn, vec![scheduled("OS_UPDATE")]);
    let baseline = pending_view(&router, "the scheduled action", &cluster_arn).await;

    let cases: Vec<(&str, Value)> = vec![
        (
            "an action the documented list does not carry",
            apply_body(&cluster_arn, "system-update", "IMMEDIATE", None),
        ),
        (
            "a date outside the documented format",
            apply_body(&cluster_arn, "OS_UPDATE", "APPLY_ON", Some("nightly")),
        ),
        (
            "the date the opt-in type requires, omitted",
            apply_body(&cluster_arn, "OS_UPDATE", "APPLY_ON", None),
        ),
    ];

    for (case, body) in cases {
        let (status, response) = call(&router, "POST", "/pending-action", Some(body)).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: a member outside its documented domain is refused once the cluster \
             resolves, got {status} with {response}"
        );
        let after = pending_view(&router, case, &cluster_arn).await;
        assert_eq!(
            after, baseline,
            "case {case:?}: a refused opt-in must record nothing: expected {baseline}, got \
             {after}"
        );
    }
}
