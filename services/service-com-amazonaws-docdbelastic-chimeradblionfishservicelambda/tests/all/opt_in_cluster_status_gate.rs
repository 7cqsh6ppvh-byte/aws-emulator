// SPDX-License-Identifier: CC0-1.0

//! Opting in to a pending maintenance action is gated on the cluster's stored status.
//!
//! The rule these suites assert: **a call that ACTS on a stored cluster first completes the
//! transition the clock already owes that cluster and then acts only from its settled
//! available status; a cluster in any other status is refused with the state refusal the
//! operation models and the refused call writes nothing.** `ApplyPendingMaintenanceAction`
//! records `optInStatus` and `currentApplyDate` on the addressed cluster's own record, so
//! it acts on the cluster, and it models `ConflictException` (HTTP 409,
//! `smithy_query(query="operation", operation="ApplyPendingMaintenanceAction")`): an opt-in
//! arriving at a cluster the service is still building or changing, or at one that is
//! stopping, stopped or restarting, is that access conflict — worded as the same fixed
//! in-use sentence every state-refused call on a cluster carries — and the action keeps the
//! opt-in status and effective date it already published.
//!
//! The tables differ along what the rule generalises over: the status the cluster is in
//! when the opt-in arrives (carrying a change, carrying a resize, being stopped, settled
//! stopped, being restarted), which maintenance action is pending, which of the four
//! `optInType` values is asked for, and how many times the refused call is retried.
//!
//! Nothing in this service SCHEDULES a maintenance action — the real service does that, and
//! a cluster it has just created has nothing pending — so each row writes the action it
//! needs straight onto the cluster's own record through the shared engine, exactly the store
//! the handlers read, and then drives the operations over HTTP.
//!
//! Each suite in this crate carries its own request harness (see `all/cluster_lifecycle.rs`):
//! the helpers below are the local copy rather than a second implementation of anything the
//! service itself owns.

use serde_json::{json, Value};
use service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::ops::types::PendingMaintenanceActionDetails;
use service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::state;
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;
use std::time::Duration;

/// The region these suites sign with.
const REGION: &str = "us-east-2";

/// The sentence this service answers when a cluster cannot take the operation asked of it
/// because it is not settled and available. Recorded behaviour: the whole message is fixed
/// text, with no part taken from the request or from the cluster's record.
const IN_USE_SENTENCE: &str = "Can't perform operation on cluster as it's in use";

/// The AWS resource type name the conflict body reports for a cluster.
///
/// Source: `smithy_query(query="shape", shape="ConflictException")` — `resourceType` is
/// "The type of the resource where there was an access conflict".
const CLUSTER_TYPE: &str = "Cluster";

/// The maintenance actions a caller may ask to have applied.
///
/// Source: `ApplyPendingMaintenanceActionInput$applyAction` doc — "Valid actions are:
/// ENGINE_UPDATE ENGINE_UPGRADE SECURITY_UPDATE OS_UPDATE MASTER_USER_PASSWORD_UPDATE".
const MAINTENANCE_ACTIONS: &[&str] = &[
    "ENGINE_UPDATE",
    "ENGINE_UPGRADE",
    "SECURITY_UPDATE",
    "OS_UPDATE",
    "MASTER_USER_PASSWORD_UPDATE",
];

/// The `optInType` values the operation accepts.
///
/// Source: `smithy_query(query="shape", shape="OptInType")` reports the wire values as
/// `IMMEDIATE` / `NEXT_MAINTENANCE` / `APPLY_ON` / `UNDO_OPT_IN`.
const OPT_IN_TYPES: &[&str] = &["IMMEDIATE", "NEXT_MAINTENANCE", "APPLY_ON", "UNDO_OPT_IN"];

/// A date in the documented `applyOn` form, the one a refused request asks for.
///
/// Source: `ApplyPendingMaintenanceActionInput$applyOn` doc — "Format: yyyy/MM/dd
/// HH:mm-yyyy/MM/dd HH:mm".
const APPLY_ON_WINDOW: &str = "2027/03/14 02:00-2027/03/14 03:00";

/// The opt-in the scheduled action already carries when a row's call arrives, and the
/// effective date that opt-in fixed.
///
/// `APPLY_ON` on purpose: it is an opt-in the service can take back, so every one of the
/// four `optInType` values would change something visible if the call were accepted — which
/// is what makes "the refused call wrote nothing" an assertion with teeth. The date differs
/// from [`APPLY_ON_WINDOW`] for the same reason.
const SCHEDULED_OPT_IN: &str = "APPLY_ON";
const SCHEDULED_APPLY_DATE: &str = "2027/05/03 01:00-2027/05/03 02:00";

/// How long a poll loop waits for a transition the clock owes before giving up. Generous on
/// purpose: the suites wait for the CONDITION, never for a fixed time, so a loaded host
/// cannot exhaust it.
const POLL_ATTEMPTS: usize = 1200;
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// A SigV4 `Authorization` header for this service in [`REGION`].
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{REGION}/docdb-elastic/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=deadbeef"
    )
}

/// One emulator: the shared engine plus a router carrying only this service. The engine is
/// handed back as well, because these suites write the scheduled action onto the cluster's
/// record in that same store before driving the operations.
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

/// Percent-encode one `@httpLabel` value, the way an AWS SDK does: a label is a single path
/// segment and an ARN carries both `:` and `/`, so neither may survive raw.
fn label(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// Send one request and return its status and parsed JSON body (`Value::Null` when the body
/// is empty).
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
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            panic!(
                "{method} {path}: body is not JSON ({e}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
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

/// A `CreateCluster` body with every required member, plus whatever `extra` carries.
fn create_body(name: &str, extra: &Value) -> Value {
    let mut body = json!({
        "clusterName": name,
        "authType": "PLAIN_TEXT",
        "adminUserName": "admin",
        "adminUserPassword": "Secret123!",
        "shardCapacity": 2,
        "shardCount": 1,
    });
    for (member, value) in extra.as_object().cloned().unwrap_or_default() {
        body[member] = value;
    }
    body
}

/// `GET /cluster/{clusterArn}` — the stored cluster, asserted readable.
async fn get_cluster(router: &MultiServiceRouter, case: &str, cluster_arn: &str) -> Value {
    let path = format!("/cluster/{}", label(cluster_arn));
    let (status, response) = call(router, "GET", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetCluster must answer 200, got {status} with {response}"
    );
    response["cluster"].clone()
}

/// Poll `GetCluster` until the cluster reports `wanted` — the status the clock owes it a
/// short span after the call that started its current transition — and return it.
async fn wait_for_status(
    router: &MultiServiceRouter,
    case: &str,
    cluster_arn: &str,
    wanted: &str,
) -> Value {
    for _ in 0..POLL_ATTEMPTS {
        let cluster = get_cluster(router, case, cluster_arn).await;
        if cluster["status"].as_str() == Some(wanted) {
            return cluster;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the cluster never reported {wanted}");
}

/// Create one cluster of shape `extra` and return its `clusterArn` once it has settled to
/// the available status.
async fn create_active_cluster(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    extra: &Value,
) -> String {
    let (status, response) = call(router, "POST", "/cluster", Some(create_body(name, extra))).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateCluster must answer 200, got {status} with {response}"
    );
    let cluster_arn = response["cluster"]["clusterArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no clusterArn in {response}"))
        .to_string();
    wait_for_status(router, case, &cluster_arn, "ACTIVE").await;
    cluster_arn
}

/// The `cluster.status` an accepted call reported for the cluster it acted on.
fn reported_status(case: &str, response: &Value) -> String {
    response["cluster"]["status"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no cluster.status in {response}"))
        .to_string()
}

/// `PUT /cluster/{clusterArn}` — one `UpdateCluster` call, asserted accepted, and the status
/// its own response reported.
async fn update(
    router: &MultiServiceRouter,
    case: &str,
    cluster_arn: &str,
    patch: Value,
) -> String {
    let path = format!("/cluster/{}", label(cluster_arn));
    let (status, response) = call(router, "PUT", &path, Some(patch)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the setup modification must be accepted, got {status} with {response}"
    );
    reported_status(case, &response)
}

/// `POST /cluster/{clusterArn}/stop`, asserted accepted, and the status it reported.
async fn stop(router: &MultiServiceRouter, case: &str, cluster_arn: &str) -> String {
    let path = format!("/cluster/{}/stop", label(cluster_arn));
    let (status, response) = call(router, "POST", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: StopCluster must answer 200, got {status} with {response}"
    );
    reported_status(case, &response)
}

/// `POST /cluster/{clusterArn}/start`, asserted accepted, and the status it reported.
async fn start(router: &MultiServiceRouter, case: &str, cluster_arn: &str) -> String {
    let path = format!("/cluster/{}/start", label(cluster_arn));
    let (status, response) = call(router, "POST", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: StartCluster must answer 200, got {status} with {response}"
    );
    reported_status(case, &response)
}

/// The action as the service published it: no date of its own, and an opt-in already
/// recorded that the service can take back.
fn scheduled(action: &str) -> PendingMaintenanceActionDetails {
    PendingMaintenanceActionDetails {
        action: action.to_string(),
        auto_applied_after_date: None,
        forced_apply_date: None,
        opt_in_status: Some(SCHEDULED_OPT_IN.to_string()),
        current_apply_date: Some(SCHEDULED_APPLY_DATE.to_string()),
        description: Some(format!("{action} is pending for this cluster")),
    }
}

/// Write the maintenance action a row needs onto the cluster's own record, replacing
/// whatever it held: the real service is what schedules one, so the store is where a pending
/// action comes from.
fn schedule(engine: &engine::InMemoryEngine, cluster_arn: &str, action: &str) {
    let store = state::service_state(engine).expect("this service's store in the shared engine");
    let mut guard = store.lock();
    let record = guard
        .clusters
        .get_mut(cluster_arn)
        .unwrap_or_else(|| panic!("the cluster {cluster_arn} must be in the store"));
    record.pending_maintenance_actions = vec![scheduled(action)];
}

/// An `ApplyPendingMaintenanceAction` request body.
fn apply_body(resource_arn: &str, action: &str, opt_in_type: &str) -> Value {
    let mut body = json!({
        "resourceArn": resource_arn,
        "applyAction": action,
        "optInType": opt_in_type,
    });
    // `applyOn` is documented "Required if opt-in-type is APPLY_ON", and carries no meaning
    // for the other three.
    if opt_in_type == "APPLY_ON" {
        body["applyOn"] = json!(APPLY_ON_WINDOW);
    }
    body
}

/// `POST /pending-action` — one `ApplyPendingMaintenanceAction` call, whatever it answers.
async fn apply(
    router: &MultiServiceRouter,
    cluster_arn: &str,
    action: &str,
    opt_in_type: &str,
) -> (u16, Value) {
    let body = apply_body(cluster_arn, action, opt_in_type);
    call(router, "POST", "/pending-action", Some(body)).await
}

/// The `pendingMaintenanceActionDetails` entry for `action` in one
/// `resourcePendingMaintenanceAction` view.
fn detail_of(case: &str, view: &Value, action: &str) -> Value {
    view["pendingMaintenanceActionDetails"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the action list member must be present: {view}"))
        .iter()
        .find(|detail| detail["action"].as_str() == Some(action))
        .unwrap_or_else(|| panic!("case {case:?}: the view must carry the action {action}: {view}"))
        .clone()
}

/// `GET /pending-action/{resourceArn}` — the stored action, as the reader reports it.
async fn stored_detail(
    router: &MultiServiceRouter,
    case: &str,
    cluster_arn: &str,
    action: &str,
) -> Value {
    let path = format!("/pending-action/{}", label(cluster_arn));
    let (status, response) = call(router, "GET", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetPendingMaintenanceAction must answer 200, got {status} with {response}"
    );
    detail_of(
        case,
        &response["resourcePendingMaintenanceAction"],
        action,
    )
}

/// Check one refused opt-in against the rule, returning the `message` it carried.
fn assert_in_use(case: &str, status: u16, body: &Value, cluster_arn: &str) -> String {
    assert_eq!(
        status, 409,
        "case {case:?}: an opt-in on a cluster that is not available must answer HTTP 409, got \
         {status} with {body}"
    );
    assert_eq!(
        error_code(body),
        "ConflictException",
        "case {case:?}: expected a ConflictException, got {body}"
    );
    let message = body["message"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the refusal must carry `message`, got {body}"))
        .to_string();
    assert_eq!(
        message, IN_USE_SENTENCE,
        "case {case:?}: the refusal must be the fixed sentence {IN_USE_SENTENCE:?}, got {message:?}"
    );
    assert_eq!(
        body["resourceId"].as_str(),
        Some(cluster_arn),
        "case {case:?}: resourceId must name the cluster the conflict is about, got {body}"
    );
    assert_eq!(
        body["resourceType"].as_str(),
        Some(CLUSTER_TYPE),
        "case {case:?}: resourceType must be {CLUSTER_TYPE:?}, got {body}"
    );
    message
}

/// Assert the action is reported exactly as the service scheduled it: a refused opt-in
/// records nothing at all.
fn assert_unchanged(case: &str, detail: &Value) {
    assert_eq!(
        detail["optInStatus"].as_str(),
        Some(SCHEDULED_OPT_IN),
        "case {case:?}: a refused opt-in must leave optInStatus as the action carried it, got \
         {detail}"
    );
    assert_eq!(
        detail["currentApplyDate"].as_str(),
        Some(SCHEDULED_APPLY_DATE),
        "case {case:?}: a refused opt-in must leave currentApplyDate as the action carried it, \
         got {detail}"
    );
}

/// How a row gets its cluster out of the settled available status.
///
/// A cluster still being BUILT is not one of these: a mint reports its transient status in
/// its own response and the next caller to look — reader or writer — is answered the settled
/// cluster, so an opt-in arriving after a create reaches an available cluster. What is left
/// is every status a change to an EXISTING cluster leaves it in, plus the settled status
/// that is not the available one.
#[derive(Debug, Clone, Copy)]
enum Setup {
    /// A cluster carrying a modification that is still in flight.
    WhileUpdating,
    /// A cluster carrying a resize of its shard count that is still in flight.
    WhileResizing,
    /// A cluster whose stop is still in flight.
    WhileStopping,
    /// A cluster whose stop has settled: not transient, but not available either.
    WhenStopped,
    /// A cluster whose restart is still in flight.
    WhileStarting,
}

/// One row: the cluster to build and its shape, the status it must report when the opt-in
/// arrives, which action is pending on it, and which opt-in the refused call asks for.
struct Row {
    case: &'static str,
    name: &'static str,
    extra: Value,
    setup: Setup,
    status: &'static str,
    action: &'static str,
    opt_in_type: &'static str,
}

/// The rows: every way a cluster can be unavailable for an opt-in, each on a differently
/// shaped cluster, a different pending action and a different `optInType`.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a cluster carrying a modification still in flight",
            name: "optingatealpha",
            extra: json!({}),
            setup: Setup::WhileUpdating,
            status: "UPDATING",
            action: MAINTENANCE_ACTIONS[0],
            opt_in_type: "IMMEDIATE",
        },
        Row {
            case: "a cluster carrying a shard-count resize still in flight",
            name: "optingatebravo",
            extra: json!({"shardCount": 3, "shardCapacity": 8}),
            setup: Setup::WhileResizing,
            status: "UPDATING",
            action: MAINTENANCE_ACTIONS[1],
            opt_in_type: "NEXT_MAINTENANCE",
        },
        Row {
            case: "a cluster being stopped",
            name: "optingatecharlie",
            extra: json!({"shardInstanceCount": 2, "shardCount": 2}),
            setup: Setup::WhileStopping,
            status: "STOPPING",
            action: MAINTENANCE_ACTIONS[2],
            opt_in_type: "APPLY_ON",
        },
        Row {
            case: "a cluster settled stopped",
            name: "optingatedelta",
            extra: json!({"authType": "SECRET_ARN", "tags": {"tier": "gold"}}),
            setup: Setup::WhenStopped,
            status: "STOPPED",
            action: MAINTENANCE_ACTIONS[3],
            opt_in_type: "UNDO_OPT_IN",
        },
        Row {
            case: "a cluster being restarted",
            name: "optingateecho",
            extra: json!({"shardCapacity": 64, "shardCount": 1}),
            setup: Setup::WhileStarting,
            status: "STARTING",
            action: MAINTENANCE_ACTIONS[4],
            opt_in_type: "IMMEDIATE",
        },
    ]
}

/// Build the row's cluster, schedule its pending action, and leave it in the status the row
/// names — returning its ARN and the status the service last REPORTED for it.
///
/// A change to a cluster is in flight when the call that started it answers, so that answer
/// is where its transient status lives; the settled status it leads to is owed from the same
/// instant, so a call that only REPORTS the cluster afterwards is answered the settled one.
/// The row's status is therefore taken from the setup's own last answer rather than from a
/// `GetCluster` squeezed in before the opt-in, and the action is scheduled BEFORE the
/// transition is started so nothing stands between that answer and the opt-in.
async fn arrange(
    router: &MultiServiceRouter,
    engine: &engine::InMemoryEngine,
    row: &Row,
) -> (String, String) {
    let case = row.case;
    let cluster_arn = create_active_cluster(router, case, row.name, &row.extra).await;
    schedule(engine, &cluster_arn, row.action);
    let reported = match row.setup {
        Setup::WhileUpdating => {
            update(router, case, &cluster_arn, json!({"shardCapacity": 4})).await
        }
        Setup::WhileResizing => update(router, case, &cluster_arn, json!({"shardCount": 5})).await,
        Setup::WhileStopping => stop(router, case, &cluster_arn).await,
        Setup::WhenStopped => {
            stop(router, case, &cluster_arn).await;
            let stopped = wait_for_status(router, case, &cluster_arn, "STOPPED").await;
            stopped["status"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no status in {stopped}"))
                .to_string()
        }
        Setup::WhileStarting => {
            stop(router, case, &cluster_arn).await;
            wait_for_status(router, case, &cluster_arn, "STOPPED").await;
            start(router, case, &cluster_arn).await
        }
    };
    (cluster_arn, reported)
}

#[tokio::test]
async fn an_opt_in_on_a_cluster_that_is_not_available_is_refused_and_records_nothing() {
    let (router, engine) = emulator();
    for row in rows() {
        let case = row.case;
        let (cluster_arn, reported) = arrange(&router, &engine, &row).await;
        assert_eq!(
            reported, row.status,
            "case {case:?}: the row's cluster must be reported {:?} when the opt-in arrives, got \
             {reported:?}",
            row.status
        );

        let (status, refused) = apply(&router, &cluster_arn, row.action, row.opt_in_type).await;
        let message = assert_in_use(case, status, &refused, &cluster_arn);
        // The sentence is fixed text: it names neither the cluster, nor its ARN, nor the
        // status it is in, nor the action or opt-in that was asked for.
        for part in [
            row.name,
            cluster_arn.as_str(),
            row.status,
            row.action,
            row.opt_in_type,
        ] {
            assert!(
                !message.contains(part),
                "case {case:?}: the refusal interpolates nothing, but {message:?} carries {part:?}"
            );
        }

        // Nothing was recorded: the action still carries the opt-in and the effective date
        // the service published on it.
        let stored = stored_detail(&router, case, &cluster_arn, row.action).await;
        assert_unchanged(case, &stored);
    }
}

#[tokio::test]
async fn every_opt_in_type_is_refused_on_a_stopped_cluster_and_accepted_once_it_restarts() {
    // The gate both ways round on ONE cluster, over all four opt-in types: refused while the
    // cluster is stopped — retried, so neither the answer nor the store is a function of how
    // many times the call arrives — and accepted again once the restart has settled, which is
    // what shows the refusal was about the cluster's status and not about the request.
    let (router, engine) = emulator();
    let case = "a stopped cluster / every optInType";
    let cluster_arn = create_active_cluster(&router, case, "optingatefoxtrot", &json!({})).await;
    stop(&router, case, &cluster_arn).await;
    let stopped = wait_for_status(&router, case, &cluster_arn, "STOPPED").await;

    for opt_in_type in OPT_IN_TYPES {
        let case = format!("a stopped cluster / optInType {opt_in_type}");
        let action = MAINTENANCE_ACTIONS[0];
        schedule(&engine, &cluster_arn, action);
        for attempt in 1..=3 {
            let (status, refused) = apply(&router, &cluster_arn, action, opt_in_type).await;
            assert_in_use(&format!("{case} / attempt {attempt}"), status, &refused, &cluster_arn);
        }
        // The refused calls wrote nothing — not to the action, and not to the cluster.
        let stored = stored_detail(&router, &case, &cluster_arn, action).await;
        assert_unchanged(&case, &stored);
        let after = get_cluster(&router, &case, &cluster_arn).await;
        assert_eq!(
            after, stopped,
            "case {case:?}: a refused opt-in must leave the stored cluster untouched, got {after} \
             where it was {stopped}"
        );
    }

    // Restarting the cluster opens the gate again: the very same request is now accepted and
    // the opt-in it asks for is recorded on the action.
    start(&router, case, &cluster_arn).await;
    wait_for_status(&router, case, &cluster_arn, "ACTIVE").await;
    for opt_in_type in OPT_IN_TYPES {
        let case = format!("a restarted cluster / optInType {opt_in_type}");
        let action = MAINTENANCE_ACTIONS[0];
        schedule(&engine, &cluster_arn, action);
        let (status, accepted) = apply(&router, &cluster_arn, action, opt_in_type).await;
        assert_eq!(
            status, 200,
            "case {case:?}: an opt-in on an available cluster must be accepted, got {status} with \
             {accepted}"
        );
        let detail = detail_of(
            &case,
            &accepted["resourcePendingMaintenanceAction"],
            action,
        );
        // Each opt-in type records something the scheduled action did not carry, so the
        // accepted call is visibly a write where the refused one was not.
        let expected_status = (*opt_in_type != "UNDO_OPT_IN").then_some(*opt_in_type);
        assert_eq!(
            detail["optInStatus"].as_str(),
            expected_status,
            "case {case:?}: expected optInStatus {expected_status:?}, got {detail}"
        );
        assert_ne!(
            detail["currentApplyDate"].as_str(),
            Some(SCHEDULED_APPLY_DATE),
            "case {case:?}: the accepted opt-in must fix its own effective date, got {detail}"
        );
        // The reader reports what the accepted call reported: the write reached the store.
        let stored = stored_detail(&router, &case, &cluster_arn, action).await;
        assert_eq!(
            stored, detail,
            "case {case:?}: GetPendingMaintenanceAction must report what the opt-in reported \
             ({detail}), got {stored}"
        );
    }
}
