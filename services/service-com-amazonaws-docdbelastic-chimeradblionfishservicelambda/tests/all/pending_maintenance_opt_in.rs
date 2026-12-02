// SPDX-License-Identifier: CC0-1.0

//! Opting in to a maintenance action the service has already scheduled a date for.
//!
//! The rule these suites assert: a pending action publishes the dates on which the
//! service applies it by itself, and a date it publishes overrides exactly the opt-in
//! type that asks for the same schedule — `autoAppliedAfterDate` (the maintenance window
//! the action is applied in) overrides `NEXT_MAINTENANCE`, `forcedApplyDate` (the date it
//! is applied on regardless of the window) overrides `IMMEDIATE` — so such a request is
//! IGNORED: nothing is recorded on the action, and the call reports it with the opt-in
//! status and effective date it already carried. An opt-in type neither date overrides
//! (`APPLY_ON`, which carries its own date, and `UNDO_OPT_IN`, which withdraws an opt-in
//! already recorded) is recorded whatever the action publishes.
//!
//! The rows span what the rule generalises over: which of the two dates the action
//! publishes (neither, each, both, and a date member present but stating no date), which
//! maintenance action is pending, whether an opt-in was already recorded on it, and which
//! of the four opt-in types is asked for.
//!
//! Nothing in this service SCHEDULES a maintenance action — the real service does that,
//! and a cluster it has just created has nothing pending — so each row writes the action
//! it needs straight onto the cluster's own record through the shared engine, exactly the
//! store the handlers read, and then drives the operations over HTTP.

use serde_json::{json, Value};
use service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::ops::types::PendingMaintenanceActionDetails;
use service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::state;
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

/// The region the suites sign with.
const REGION: &str = "eu-central-1";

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

/// One emulator: the shared engine plus a router carrying only this service. The engine
/// is handed back as well, because these suites write the scheduled action onto the
/// cluster's record in that same store before driving the operations.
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

/// Percent-encode one `@httpLabel` value, the way an AWS SDK does: a label is a single
/// path segment and an ARN carries both `:` and `/`, so neither may survive raw.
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

/// Send one request and return its status and parsed JSON body (`Value::Null` when the
/// body is empty).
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

/// Create one cluster, asserting it succeeded, and return its `clusterArn`.
async fn create_cluster(router: &MultiServiceRouter, name: &str) -> String {
    let body = json!({
        "clusterName": name,
        "authType": "PLAIN_TEXT",
        "adminUserName": "admin",
        "adminUserPassword": "Secret123!",
        "shardCapacity": 2,
        "shardCount": 1,
    });
    let (status, response) = call(router, "POST", "/cluster", Some(body)).await;
    assert_eq!(
        status, 200,
        "case {name:?}: CreateCluster must answer 200, got {status} with {response}"
    );
    response["cluster"]["clusterArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: the created cluster must carry its ARN: {response}"))
        .to_string()
}

/// Write the maintenance actions a row needs onto the cluster's own record, replacing
/// whatever it held: the real service is what schedules one, so the store is where a
/// pending action comes from.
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

/// An `ApplyPendingMaintenanceAction` request body.
fn apply_body(resource_arn: &str, action: &str, opt_in_type: &str) -> Value {
    let mut body = json!({
        "resourceArn": resource_arn,
        "applyAction": action,
        "optInType": opt_in_type,
    });
    // `applyOn` is documented "Required if opt-in-type is APPLY_ON", and carries no
    // meaning for the other three.
    if opt_in_type == "APPLY_ON" {
        body["applyOn"] = json!(APPLY_ON_WINDOW);
    }
    body
}

/// The `pendingMaintenanceActionDetails` entry for `action` in one
/// `resourcePendingMaintenanceAction` view.
fn detail_of(view: &Value, action: &str) -> Value {
    view["pendingMaintenanceActionDetails"]
        .as_array()
        .unwrap_or_else(|| panic!("the action list member must be present, got {view}"))
        .iter()
        .find(|detail| detail["action"].as_str() == Some(action))
        .unwrap_or_else(|| panic!("the view must still carry the action {action}, got {view}"))
        .clone()
}

/// Apply one opt-in, asserting it answered 200, and return the detail the response
/// reports for the action it named.
async fn apply(router: &MultiServiceRouter, case: &str, body: Value, action: &str) -> Value {
    let (status, response) = call(router, "POST", "/pending-action", Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: an opt-in for an action that IS pending must answer 200, got \
         {status} with {response}"
    );
    detail_of(&response["resourcePendingMaintenanceAction"], action)
}

/// Read the pending-maintenance view of one cluster back, asserting it succeeded.
async fn pending_view(router: &MultiServiceRouter, case: &str, cluster_arn: &str) -> Value {
    let path = format!("/pending-action/{}", label(cluster_arn));
    let (status, response) = call(router, "GET", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetPendingMaintenanceAction must answer 200, got {status} with \
         {response}"
    );
    response["resourcePendingMaintenanceAction"].clone()
}

/// The view `ListPendingMaintenanceActions` reports for one cluster.
async fn listed_view(router: &MultiServiceRouter, case: &str, cluster_arn: &str) -> Value {
    let (status, response) = call(router, "GET", "/pending-actions", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListPendingMaintenanceActions must answer 200, got {status} with \
         {response}"
    );
    response["resourcePendingMaintenanceActions"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the required list member is missing: {response}"))
        .iter()
        .find(|view| view["resourceArn"].as_str() == Some(cluster_arn))
        .unwrap_or_else(|| {
            panic!("case {case:?}: the listing must carry the cluster's view: {response}")
        })
        .clone()
}

/// One scheduled action a row opts in to: what the service published on it, and the
/// opt-in it already carried when the call arrives.
struct Row {
    case: &'static str,
    action: &'static str,
    auto_applied_after_date: Option<&'static str>,
    forced_apply_date: Option<&'static str>,
    opt_in_status: Option<&'static str>,
    current_apply_date: Option<&'static str>,
}

impl Row {
    /// The action as the service published it, which is what the store holds before the
    /// row's opt-in call.
    fn scheduled(&self) -> PendingMaintenanceActionDetails {
        PendingMaintenanceActionDetails {
            action: self.action.to_string(),
            auto_applied_after_date: self.auto_applied_after_date.map(str::to_string),
            forced_apply_date: self.forced_apply_date.map(str::to_string),
            opt_in_status: self.opt_in_status.map(str::to_string),
            current_apply_date: self.current_apply_date.map(str::to_string),
            description: Some(format!("{} is pending for this cluster", self.action)),
        }
    }

    /// Whether this action publishes a date for the schedule `opt_in_type` asks for, so
    /// the request is one the service ignores. A member present but stating no date
    /// publishes nothing.
    fn overrides(&self, opt_in_type: &str) -> bool {
        let stated = |date: Option<&str>| date.is_some_and(|date| !date.trim().is_empty());
        match opt_in_type {
            "IMMEDIATE" => stated(self.forced_apply_date),
            "NEXT_MAINTENANCE" => stated(self.auto_applied_after_date),
            _ => false,
        }
    }
}

/// The table: which dates the action publishes x which action is pending x whether an
/// opt-in was already recorded on it.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an action whose maintenance-window date is published",
            action: MAINTENANCE_ACTIONS[0],
            auto_applied_after_date: Some("2027-03-14T02:00:00Z"),
            forced_apply_date: None,
            opt_in_status: None,
            current_apply_date: None,
        },
        Row {
            case: "an action whose forced date is published",
            action: MAINTENANCE_ACTIONS[1],
            auto_applied_after_date: None,
            forced_apply_date: Some("2027-04-01T06:30:00Z"),
            opt_in_status: None,
            current_apply_date: None,
        },
        Row {
            case: "an action publishing both dates, already opted in to on a named date",
            action: MAINTENANCE_ACTIONS[2],
            auto_applied_after_date: Some("2027-05-02T01:00:00Z"),
            forced_apply_date: Some("2027-05-09T01:00:00Z"),
            opt_in_status: Some("APPLY_ON"),
            current_apply_date: Some("2027/05/03 01:00-2027/05/03 02:00"),
        },
        Row {
            case: "an action publishing neither date",
            action: MAINTENANCE_ACTIONS[3],
            auto_applied_after_date: None,
            forced_apply_date: None,
            opt_in_status: None,
            current_apply_date: None,
        },
        Row {
            case: "an action whose date members are present but state no date",
            action: MAINTENANCE_ACTIONS[4],
            auto_applied_after_date: Some(""),
            forced_apply_date: Some("   "),
            opt_in_status: Some("NEXT_MAINTENANCE"),
            current_apply_date: None,
        },
    ]
}

/// Assert the detail reports the action exactly as it was scheduled: an opt-in the
/// service ignores records nothing at all.
fn assert_unchanged(case: &str, row: &Row, detail: &Value) {
    let scheduled = row.scheduled();
    assert_eq!(
        detail["optInStatus"].as_str(),
        scheduled.opt_in_status.as_deref(),
        "case {case:?}: an ignored opt-in must leave optInStatus as the action carried \
         it ({:?}), got {detail}",
        scheduled.opt_in_status
    );
    assert_eq!(
        detail["currentApplyDate"].as_str(),
        scheduled.current_apply_date.as_deref(),
        "case {case:?}: an ignored opt-in must leave currentApplyDate as the action \
         carried it ({:?}), got {detail}",
        scheduled.current_apply_date
    );
    assert_eq!(
        detail["autoAppliedAfterDate"].as_str(),
        scheduled.auto_applied_after_date.as_deref(),
        "case {case:?}: the published autoAppliedAfterDate must survive, got {detail}"
    );
    assert_eq!(
        detail["forcedApplyDate"].as_str(),
        scheduled.forced_apply_date.as_deref(),
        "case {case:?}: the published forcedApplyDate must survive, got {detail}"
    );
}

/// Assert the detail reports the opt-in `opt_in_type` asks for, with the effective date
/// that opt-in fixes: the date the request named for `APPLY_ON`, an instant of its own
/// for `IMMEDIATE`, and none for the two that fix no date.
fn assert_recorded(case: &str, row: &Row, opt_in_type: &str, detail: &Value) {
    let expected_status = (opt_in_type != "UNDO_OPT_IN").then_some(opt_in_type);
    assert_eq!(
        detail["optInStatus"].as_str(),
        expected_status,
        "case {case:?}: expected optInStatus {expected_status:?}, got {detail}"
    );
    match opt_in_type {
        "APPLY_ON" => assert_eq!(
            detail["currentApplyDate"].as_str(),
            Some(APPLY_ON_WINDOW),
            "case {case:?}: an APPLY_ON opt-in is effective on the date the request \
             named, got {detail}"
        ),
        "IMMEDIATE" => {
            let recorded = detail["currentApplyDate"].as_str();
            assert!(
                recorded.is_some_and(|date| date.trim_end().ends_with('Z')),
                "case {case:?}: an IMMEDIATE opt-in is effective on a UTC instant of its \
                 own, got {detail}"
            );
            assert_ne!(
                recorded,
                row.current_apply_date,
                "case {case:?}: the instant must be this opt-in's own, not the date the \
                 action already carried, got {detail}"
            );
        }
        _ => assert!(
            detail["currentApplyDate"].is_null(),
            "case {case:?}: an opt-in that fixes no date reports no currentApplyDate, \
             got {detail}"
        ),
    }
}

#[tokio::test]
async fn an_opt_in_the_actions_published_dates_override_is_ignored() {
    let (router, engine) = emulator();
    let cluster_arn = create_cluster(&router, "optincluster").await;

    for row in rows() {
        for opt_in_type in OPT_IN_TYPES {
            let case = format!("{} / optInType {opt_in_type}", row.case);
            // Every row starts from the action as the service scheduled it, so each
            // opt-in is judged against the same published state.
            schedule(&engine, &cluster_arn, vec![row.scheduled()]);

            let body = apply_body(&cluster_arn, row.action, opt_in_type);
            let detail = apply(&router, &case, body, row.action).await;
            if row.overrides(opt_in_type) {
                assert_unchanged(&case, &row, &detail);
            } else {
                assert_recorded(&case, &row, opt_in_type, &detail);
            }

            // Both readers report what the opt-in call reported: the answer came from
            // the record, so an ignored request left nothing behind for them either.
            let read_back = detail_of(&pending_view(&router, &case, &cluster_arn).await, row.action);
            assert_eq!(
                read_back, detail,
                "case {case:?}: GetPendingMaintenanceAction must report what the opt-in \
                 reported ({detail}), got {read_back}"
            );
            let listed = detail_of(&listed_view(&router, &case, &cluster_arn).await, row.action);
            assert_eq!(
                listed, detail,
                "case {case:?}: ListPendingMaintenanceActions must report what the \
                 opt-in reported ({detail}), got {listed}"
            );
        }
    }
}

#[tokio::test]
async fn an_opt_in_touches_only_the_action_the_request_named() {
    let (router, engine) = emulator();
    let cluster_arn = create_cluster(&router, "manyactions").await;

    // Every row's action pending on ONE cluster at the same time, so the suite can show
    // each call reaches exactly the action it named — whether that call is ignored or
    // recorded.
    let table = rows();
    let scheduled: Vec<PendingMaintenanceActionDetails> =
        table.iter().map(Row::scheduled).collect();
    schedule(&engine, &cluster_arn, scheduled);

    for (index, row) in table.iter().enumerate() {
        // The opt-in type the row's own published dates override where it publishes one,
        // so the rows differ along whether the call records or is ignored.
        let opt_in_type = if row.overrides("NEXT_MAINTENANCE") {
            "NEXT_MAINTENANCE"
        } else if row.overrides("IMMEDIATE") {
            "IMMEDIATE"
        } else {
            "APPLY_ON"
        };
        let case = format!("{} / optInType {opt_in_type} / one of many", row.case);

        let body = apply_body(&cluster_arn, row.action, opt_in_type);
        let detail = apply(&router, &case, body, row.action).await;
        if row.overrides(opt_in_type) {
            assert_unchanged(&case, row, &detail);
        } else {
            assert_recorded(&case, row, opt_in_type, &detail);
        }

        // Every action this call did not name is still exactly as it was scheduled.
        let view = pending_view(&router, &case, &cluster_arn).await;
        for other in table.iter().skip(index + 1) {
            let untouched = detail_of(&view, other.action);
            assert_unchanged(
                &format!("{case} / the still-untouched {}", other.action),
                other,
                &untouched,
            );
        }
    }
}
