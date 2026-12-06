// SPDX-License-Identifier: CC0-1.0

//! Withdrawing an opt-in already recorded on a pending maintenance action.
//!
//! The rule these suites assert: an `UNDO_OPT_IN` request is one the service IGNORES when
//! the opt-in the action has already recorded is of a type that cannot be taken back —
//! `optInType` documents that an opt-in request of type `IMMEDIATE` can't be undone — so
//! nothing is written and the action keeps the opt-in status and effective date it
//! carried; a withdrawal of any other recorded opt-in (and of an action carrying none) is
//! honoured, clearing both members. The dates the service published on the action survive
//! either way.
//!
//! The rows span what the rule generalises over: which opt-in the action already carries
//! (each of the three the service records, one recorded by the operation itself, one
//! written with a differently spelled status, and none at all), which of the two schedule
//! dates the action publishes, and which maintenance action is pending. Each row also
//! repeats the withdrawal, because an ignored request stays ignored however often it is
//! asked.
//!
//! Nothing in this service SCHEDULES a maintenance action — the real service does that —
//! so each row writes the action it needs onto the cluster's own record through the shared
//! engine, the same store the handlers read, and then drives the operations over HTTP.

use serde_json::{json, Value};
use service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::ops::types::PendingMaintenanceActionDetails;
use service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::state;
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

/// The region the suites sign with.
const REGION: &str = "ap-south-1";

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

/// A date in the documented `applyOn` form.
///
/// Source: `ApplyPendingMaintenanceActionInput$applyOn` doc — "Format: yyyy/MM/dd
/// HH:mm-yyyy/MM/dd HH:mm".
const APPLY_ON_WINDOW: &str = "2028/01/09 05:00-2028/01/09 06:00";

/// How many times a row asks for the withdrawal, so an ignored request is shown to stay
/// ignored rather than to be ignored once.
const REPEATED_WITHDRAWALS: usize = 3;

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
        .unwrap_or_else(|| {
            panic!("case {name:?}: the created cluster must carry its ARN: {response}")
        })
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
async fn apply(
    router: &MultiServiceRouter,
    case: &str,
    resource_arn: &str,
    action: &str,
    opt_in_type: &str,
) -> Value {
    let body = apply_body(resource_arn, action, opt_in_type);
    let (status, response) = call(router, "POST", "/pending-action", Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: an opt-in for an action that IS pending must answer 200, got \
         {status} with {response}"
    );
    detail_of(&response["resourcePendingMaintenanceAction"], action)
}

/// The detail `GetPendingMaintenanceAction` reports for one action of one cluster.
async fn read_back(
    router: &MultiServiceRouter,
    case: &str,
    cluster_arn: &str,
    action: &str,
) -> Value {
    let path = format!("/pending-action/{}", label(cluster_arn));
    let (status, response) = call(router, "GET", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetPendingMaintenanceAction must answer 200, got {status} with \
         {response}"
    );
    detail_of(&response["resourcePendingMaintenanceAction"], action)
}

/// The detail `ListPendingMaintenanceActions` reports for one action of one cluster.
async fn listed(router: &MultiServiceRouter, case: &str, cluster_arn: &str, action: &str) -> Value {
    let (status, response) = call(router, "GET", "/pending-actions", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListPendingMaintenanceActions must answer 200, got {status} with \
         {response}"
    );
    let view = response["resourcePendingMaintenanceActions"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the required list member is missing: {response}"))
        .iter()
        .find(|view| view["resourceArn"].as_str() == Some(cluster_arn))
        .unwrap_or_else(|| {
            panic!("case {case:?}: the listing must carry the cluster's view: {response}")
        })
        .clone();
    detail_of(&view, action)
}

/// One scheduled action a row withdraws the opt-in of: what the service published on it,
/// and the opt-in it had already recorded when the withdrawal arrives.
struct Row {
    case: &'static str,
    action: &'static str,
    auto_applied_after_date: Option<&'static str>,
    forced_apply_date: Option<&'static str>,
    opt_in_status: Option<&'static str>,
    current_apply_date: Option<&'static str>,
}

impl Row {
    /// The action as it stands before the row's withdrawal.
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

    /// Whether the recorded opt-in is one the service cannot take back, so the
    /// withdrawal is ignored. `IMMEDIATE` is the one `optInType` names as impossible to
    /// undo; which opt-in TYPE the status names is what decides it, not how the value
    /// was spelled onto the record.
    fn undo_is_ignored(&self) -> bool {
        self.opt_in_status
            .is_some_and(|status| status.trim().eq_ignore_ascii_case("IMMEDIATE"))
    }
}

/// The table: which opt-in the action already carries x which dates it publishes x which
/// maintenance action is pending.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an IMMEDIATE opt-in on an action publishing neither date",
            action: MAINTENANCE_ACTIONS[0],
            auto_applied_after_date: None,
            forced_apply_date: None,
            opt_in_status: Some("IMMEDIATE"),
            current_apply_date: Some("2027-11-02T08:15:00Z"),
        },
        Row {
            case: "an IMMEDIATE opt-in on an action publishing its maintenance window",
            action: MAINTENANCE_ACTIONS[1],
            auto_applied_after_date: Some("2027-12-01T03:00:00Z"),
            forced_apply_date: None,
            opt_in_status: Some("IMMEDIATE"),
            current_apply_date: Some("2027-11-20T11:45:00Z"),
        },
        Row {
            case: "an IMMEDIATE opt-in on an action publishing both dates",
            action: MAINTENANCE_ACTIONS[2],
            auto_applied_after_date: Some("2028-02-14T02:00:00Z"),
            forced_apply_date: Some("2028-02-21T02:00:00Z"),
            opt_in_status: Some("IMMEDIATE"),
            current_apply_date: Some("2028-01-30T09:00:00Z"),
        },
        Row {
            case: "an IMMEDIATE opt-in recorded with a differently spelled status",
            action: MAINTENANCE_ACTIONS[3],
            auto_applied_after_date: None,
            forced_apply_date: None,
            opt_in_status: Some(" immediate "),
            current_apply_date: Some("2028-03-03T03:03:00Z"),
        },
        Row {
            case: "an APPLY_ON opt-in, effective on the date its request named",
            action: MAINTENANCE_ACTIONS[4],
            auto_applied_after_date: None,
            forced_apply_date: None,
            opt_in_status: Some("APPLY_ON"),
            current_apply_date: Some("2027/05/03 01:00-2027/05/03 02:00"),
        },
        Row {
            case: "a NEXT_MAINTENANCE opt-in on an action publishing a forced date",
            action: MAINTENANCE_ACTIONS[0],
            auto_applied_after_date: None,
            forced_apply_date: Some("2028-04-04T04:00:00Z"),
            opt_in_status: Some("NEXT_MAINTENANCE"),
            current_apply_date: None,
        },
        Row {
            case: "an action carrying no opt-in at all",
            action: MAINTENANCE_ACTIONS[1],
            auto_applied_after_date: Some("2028-05-05T05:00:00Z"),
            forced_apply_date: None,
            opt_in_status: None,
            current_apply_date: None,
        },
    ]
}

/// Assert `detail` reports the action exactly as `row` had it before the withdrawal: an
/// ignored request records nothing at all.
fn assert_unchanged(case: &str, row: &Row, detail: &Value) {
    let before = row.scheduled();
    assert_eq!(
        detail["optInStatus"].as_str(),
        before.opt_in_status.as_deref(),
        "case {case:?}: an IMMEDIATE opt-in cannot be undone, so optInStatus must stay \
         {:?}, got {detail}",
        before.opt_in_status
    );
    assert_eq!(
        detail["currentApplyDate"].as_str(),
        before.current_apply_date.as_deref(),
        "case {case:?}: an ignored withdrawal must leave currentApplyDate as the action \
         carried it ({:?}), got {detail}",
        before.current_apply_date
    );
    assert_published_dates_survive(case, row, detail);
}

/// Assert `detail` reports an action whose opt-in has been withdrawn: no opt-in status and
/// no effective date of its own.
fn assert_withdrawn(case: &str, row: &Row, detail: &Value) {
    assert!(
        detail["optInStatus"].is_null(),
        "case {case:?}: a withdrawal the service honours leaves no optInStatus, got {detail}"
    );
    assert!(
        detail["currentApplyDate"].is_null(),
        "case {case:?}: a withdrawal the service honours leaves no currentApplyDate, got \
         {detail}"
    );
    assert_published_dates_survive(case, row, detail);
}

/// Assert the dates the service published on the action are untouched by the withdrawal,
/// whichever way it went.
fn assert_published_dates_survive(case: &str, row: &Row, detail: &Value) {
    assert_eq!(
        detail["autoAppliedAfterDate"].as_str(),
        row.auto_applied_after_date,
        "case {case:?}: the published autoAppliedAfterDate must survive, got {detail}"
    );
    assert_eq!(
        detail["forcedApplyDate"].as_str(),
        row.forced_apply_date,
        "case {case:?}: the published forcedApplyDate must survive, got {detail}"
    );
}

#[tokio::test]
async fn a_withdrawal_is_ignored_for_an_immediate_opt_in_and_honoured_for_every_other() {
    let (router, engine) = emulator();
    let cluster_arn = create_cluster(&router, "undocluster").await;

    for row in rows() {
        // Every row starts from the action as it stood before the withdrawal, so each
        // request is judged against that recorded opt-in alone.
        schedule(&engine, &cluster_arn, vec![row.scheduled()]);

        for attempt in 1..=REPEATED_WITHDRAWALS {
            let case = format!("{} / withdrawal {attempt}", row.case);
            let detail = apply(&router, &case, &cluster_arn, row.action, "UNDO_OPT_IN").await;
            if row.undo_is_ignored() {
                assert_unchanged(&case, &row, &detail);
            } else {
                assert_withdrawn(&case, &row, &detail);
            }

            // Both readers report what the withdrawal reported: the answer came from the
            // record, so an ignored request left nothing behind for them either.
            let read = read_back(&router, &case, &cluster_arn, row.action).await;
            assert_eq!(
                read, detail,
                "case {case:?}: GetPendingMaintenanceAction must report what the \
                 withdrawal reported ({detail}), got {read}"
            );
            let in_listing = listed(&router, &case, &cluster_arn, row.action).await;
            assert_eq!(
                in_listing, detail,
                "case {case:?}: ListPendingMaintenanceActions must report what the \
                 withdrawal reported ({detail}), got {in_listing}"
            );
        }
    }
}

#[tokio::test]
async fn an_immediate_opt_in_the_operation_itself_recorded_survives_a_withdrawal() {
    let (router, engine) = emulator();
    let cluster_arn = create_cluster(&router, "immediatecluster").await;

    // Each action is pending with nothing recorded on it and no forced date published, so
    // the IMMEDIATE opt-in below is the operation's own write rather than a fixture's.
    for action in MAINTENANCE_ACTIONS {
        let case = format!("an IMMEDIATE opt-in recorded for {action}");
        schedule(
            &engine,
            &cluster_arn,
            vec![PendingMaintenanceActionDetails {
                action: (*action).to_string(),
                auto_applied_after_date: None,
                forced_apply_date: None,
                opt_in_status: None,
                current_apply_date: None,
                description: Some(format!("{action} is pending for this cluster")),
            }],
        );

        let recorded = apply(&router, &case, &cluster_arn, action, "IMMEDIATE").await;
        assert_eq!(
            recorded["optInStatus"].as_str(),
            Some("IMMEDIATE"),
            "case {case:?}: the IMMEDIATE opt-in must be recorded, got {recorded}"
        );
        let effective_date = recorded["currentApplyDate"].as_str().map(str::to_string);
        assert!(
            effective_date.is_some(),
            "case {case:?}: an IMMEDIATE opt-in is effective on an instant of its own, \
             got {recorded}"
        );

        // The withdrawal of that opt-in is ignored: status and effective date are both
        // the ones the IMMEDIATE call recorded.
        for attempt in 1..=REPEATED_WITHDRAWALS {
            let case = format!("{case} / withdrawal {attempt}");
            let detail = apply(&router, &case, &cluster_arn, action, "UNDO_OPT_IN").await;
            assert_eq!(
                detail, recorded,
                "case {case:?}: the recorded IMMEDIATE opt-in must stand ({recorded}), \
                 got {detail}"
            );
            let read = read_back(&router, &case, &cluster_arn, action).await;
            assert_eq!(
                read, recorded,
                "case {case:?}: the readers must report the opt-in that still stands \
                 ({recorded}), got {read}"
            );
        }

        // Only the WITHDRAWAL is what the recorded IMMEDIATE opt-in overrides: an opt-in
        // that names another schedule is recorded as it is for any other action.
        let case = format!("{case} / then an APPLY_ON opt-in");
        let rescheduled = apply(&router, &case, &cluster_arn, action, "APPLY_ON").await;
        assert_eq!(
            rescheduled["optInStatus"].as_str(),
            Some("APPLY_ON"),
            "case {case:?}: an opt-in naming another schedule must be recorded, got \
             {rescheduled}"
        );
        assert_eq!(
            rescheduled["currentApplyDate"].as_str(),
            Some(APPLY_ON_WINDOW),
            "case {case:?}: an APPLY_ON opt-in is effective on the date the request \
             named, got {rescheduled}"
        );

        // And that opt-in — one the service can take back — is withdrawn when asked.
        let case = format!("{case} / then a withdrawal");
        let withdrawn = apply(&router, &case, &cluster_arn, action, "UNDO_OPT_IN").await;
        assert!(
            withdrawn["optInStatus"].is_null() && withdrawn["currentApplyDate"].is_null(),
            "case {case:?}: withdrawing an opt-in that can be undone clears both \
             members, got {withdrawn}"
        );
    }
}

#[tokio::test]
async fn an_ignored_withdrawal_touches_no_other_action_of_the_resource() {
    let (router, engine) = emulator();
    let cluster_arn = create_cluster(&router, "manyundo").await;

    // Every row's action pending on ONE cluster at the same time, so each withdrawal can
    // be shown to reach exactly the action it named. One action is pending at most once
    // for a resource, so a row repeating an action another row already brings is left to
    // the suites above; what remains still spans both branches of the rule.
    let mut taken: Vec<&str> = Vec::new();
    let table: Vec<Row> = rows()
        .into_iter()
        .filter(|row| {
            let first = !taken.contains(&row.action);
            if first {
                taken.push(row.action);
            }
            first
        })
        .collect();
    let scheduled: Vec<PendingMaintenanceActionDetails> =
        table.iter().map(Row::scheduled).collect();
    schedule(&engine, &cluster_arn, scheduled);

    for (index, row) in table.iter().enumerate() {
        let case = format!("{} / one of many", row.case);
        let detail = apply(&router, &case, &cluster_arn, row.action, "UNDO_OPT_IN").await;
        if row.undo_is_ignored() {
            assert_unchanged(&case, row, &detail);
        } else {
            assert_withdrawn(&case, row, &detail);
        }

        // Every action this call did not name is still exactly as it was scheduled.
        for other in table.iter().skip(index + 1) {
            let case = format!("{case} / the still-untouched {}", other.action);
            let untouched = read_back(&router, &case, &cluster_arn, other.action).await;
            assert_unchanged(&case, other, &untouched);
        }
    }
}
