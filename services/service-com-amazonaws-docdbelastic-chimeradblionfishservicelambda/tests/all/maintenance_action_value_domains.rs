// SPDX-License-Identifier: CC0-1.0

//! The value domains `ApplyPendingMaintenanceAction` documents for the two members that
//! carry one, end to end over HTTP.
//!
//! The rule these suites assert: a request member whose documentation states an exact
//! value domain — a `Format:` for `applyOn`, a list of valid actions for `applyAction` —
//! is held to that domain and refused with a 400 `ValidationException` naming the rule it
//! broke, before any pending action is looked at and before anything is recorded; a value
//! inside the domain is accepted and is what the action afterwards reports. The domain is
//! judged about an EXISTING resource, so a `resourceArn` that names none is answered the
//! not-found of its class first (`missing_resource_precedes_member_value_domains.rs`).
//!
//! The rows span what the rule generalises over: for the date, which field is out of the
//! documented form (separator, field width, calendar month, day of that month, hour,
//! minute, a whole different notation) and each published bound of the ones that have
//! bounds; for the action, which documented action is named and which way a value falls
//! outside the documented list (case, spelling, padding, an action another service
//! documents). The refused and the accepted sides are asserted against the SAME scheduled
//! action, so the refusal is shown to be about the value and not about the state.
//!
//! Nothing in this service SCHEDULES a maintenance action — the real service does that —
//! so each suite writes the action it needs straight onto the cluster's own record through
//! the shared engine, the same store the handlers read, and then drives the operations
//! over the wire.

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
/// Spelled out here rather than read from the crate, so the suites pin the crate's set
/// against the documented one.
const DOCUMENTED_ACTIONS: &[&str] = &[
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

/// A date in the documented `applyOn` form, used wherever a suite needs a date that is
/// not what it is testing.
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
/// is handed back as well, because the suites write the scheduled action onto the
/// cluster's record in that same store.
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

/// The action as the service published it: pending, with no date of its own published and
/// no opt-in recorded on it, so every change a suite sees comes from the call it made.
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

/// Write the pending actions a case needs onto the cluster's own record, replacing
/// whatever it held.
fn schedule(engine: &engine::InMemoryEngine, cluster_arn: &str, actions: &[&str]) {
    let store = state::service_state(engine).expect("this service's store in the shared engine");
    let mut guard = store.lock();
    let record = guard
        .clusters
        .get_mut(cluster_arn)
        .unwrap_or_else(|| panic!("the cluster {cluster_arn} must be in the store"));
    record.pending_maintenance_actions = actions.iter().copied().map(scheduled).collect();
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

/// The `pendingMaintenanceActionDetails` entry `GetPendingMaintenanceAction` reports for
/// one action of one cluster.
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
        "case {case:?}: GetPendingMaintenanceAction must answer 200, got {status} with {response}"
    );
    response["resourcePendingMaintenanceAction"]["pendingMaintenanceActionDetails"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the action list must be present, got {response}"))
        .iter()
        .find(|detail| detail["action"].as_str() == Some(action))
        .unwrap_or_else(|| {
            panic!("case {case:?}: the view must still carry the action {action}, got {response}")
        })
        .clone()
}

/// Assert the scheduled action is still exactly as it was published: a refused call
/// records nothing.
async fn assert_nothing_recorded(
    router: &MultiServiceRouter,
    case: &str,
    cluster_arn: &str,
    action: &str,
) {
    let detail = read_back(router, case, cluster_arn, action).await;
    assert!(
        detail["optInStatus"].is_null(),
        "case {case:?}: a refused call must record no optInStatus, got {detail}"
    );
    assert!(
        detail["currentApplyDate"].is_null(),
        "case {case:?}: a refused call must record no currentApplyDate, got {detail}"
    );
}

/// The refusal sentence for a value outside a member's documented domain: the subject,
/// then the rule it broke.
fn invalid_input(subject: &str, rule: &str) -> String {
    format!("Invalid Input - '{subject}'. {rule}")
}

/// The rule sentence `applyOn` is held to.
const APPLY_ON_RULE: &str = "ApplyOn must be of the form yyyy/MM/dd HH:mm-yyyy/MM/dd HH:mm.";

/// The rule sentence `applyAction` is held to.
fn apply_action_rule() -> String {
    format!(
        "ApplyAction must be one of {}.",
        DOCUMENTED_ACTIONS.join(", ")
    )
}

/// Dates that are NOT of the documented `yyyy/MM/dd HH:mm-yyyy/MM/dd HH:mm` form, each
/// with what makes it so. The calendar fields are tested on each published bound's far
/// side (month 00 and 13, day 00 and 32, hour 24, minute 60) as well as on a day that
/// does not exist in the month or the year it names.
fn malformed_dates() -> Vec<(&'static str, &'static str)> {
    vec![
        ("free text naming no date at all", "nightly"),
        ("a single instant with no second half", "2027/03/14 02:00"),
        (
            "two instants with no separator between them",
            "2027/03/14 02:00 2027/03/14 03:00",
        ),
        (
            "the ISO notation the service's own *Time members use",
            "2027-03-14T02:00:00Z-2027-03-14T03:00:00Z",
        ),
        (
            "a one-digit month and day where the form fixes two",
            "2027/3/4 02:00-2027/3/4 03:00",
        ),
        ("a two-digit year", "27/03/14 02:00-27/03/14 03:00"),
        ("month 00, below the first month", "2027/00/14 02:00-2027/00/14 03:00"),
        ("month 13, past the last month", "2027/13/14 02:00-2027/13/14 03:00"),
        ("day 00, below the first day", "2027/03/00 02:00-2027/03/00 03:00"),
        ("day 32, past the longest month", "2027/03/32 02:00-2027/03/32 03:00"),
        (
            "day 31 of a month that has 30",
            "2027/04/31 02:00-2027/04/31 03:00",
        ),
        (
            "February 29 of a year that is not a leap year",
            "2027/02/29 02:00-2027/02/29 03:00",
        ),
        (
            "February 29 of a century that is not a leap year",
            "2100/02/29 02:00-2100/02/29 03:00",
        ),
        ("hour 24, past the last hour", "2027/03/14 24:00-2027/03/14 23:00"),
        (
            "minute 60, past the last minute",
            "2027/03/14 02:60-2027/03/14 03:00",
        ),
        ("no time of day at all", "2027/03/14-2027/03/15"),
        (
            "a time with seconds the form does not carry",
            "2027/03/14 02:00:00-2027/03/14 03:00:00",
        ),
        (
            "dashes where the date form uses slashes",
            "2027-03-14 02:00-2027-03-14 03:00",
        ),
        ("a single space", " "),
        (
            "a well-formed window with trailing text",
            "2027/03/14 02:00-2027/03/14 03:00 UTC",
        ),
    ]
}

/// Dates that ARE of the documented form, including each published bound of the fields
/// that have one: the first and last hour and minute of a day, the first and last day of
/// a year, and the February 29 a leap year does have.
fn well_formed_dates() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "the first minute of a day to the last",
            "2027/01/01 00:00-2027/01/01 23:59",
        ),
        (
            "a leap day, which the calendar has",
            "2028/02/29 22:30-2028/03/01 01:15",
        ),
        (
            "a leap day of a century that is a leap year",
            "2000/02/29 00:00-2000/02/29 00:01",
        ),
        (
            "the last day of a year into the first of the next",
            "2027/12/31 23:00-2028/01/01 00:30",
        ),
        (
            "the longest month's last day",
            "2029/07/31 12:00-2029/07/31 12:30",
        ),
        (
            "a window a month wide",
            "2030/06/01 09:45-2030/07/01 09:45",
        ),
    ]
}

/// Values that fall outside the documented action list, each with what puts them there.
fn undocumented_actions() -> Vec<(&'static str, &'static str)> {
    vec![
        ("a value that names no action", "not-an-action"),
        ("a documented action in lower case", "engine_update"),
        ("a documented action in mixed case", "Engine_Update"),
        ("a documented action with trailing padding", "ENGINE_UPDATE "),
        ("a documented action with a hyphen for its underscore", "ENGINE-UPDATE"),
        ("a documented action with extra text", "ENGINE_UPDATE_NOW"),
        ("an action another service documents", "system-update"),
        ("a single space", " "),
    ]
}

#[tokio::test]
async fn an_apply_on_outside_the_documented_form_is_refused_naming_the_format_rule() {
    let (router, engine) = emulator();
    let cluster_arn = create_cluster(&router, "applyondates").await;
    // The action the request names IS pending, so a refusal can only be about the date.
    let action = DOCUMENTED_ACTIONS[2];
    schedule(&engine, &cluster_arn, &[action]);

    for (why, date) in malformed_dates() {
        let case = format!("APPLY_ON with {why}: {date:?}");
        let body = apply_body(&cluster_arn, action, "APPLY_ON", Some(date));
        let (status, response) = call(&router, "POST", "/pending-action", Some(body)).await;

        assert_eq!(
            status, 400,
            "case {case:?}: a date outside the documented form is HTTP 400, got {status} \
             with {response}"
        );
        assert_eq!(
            error_code(&response),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {response}"
        );
        assert_eq!(
            message_of(&response),
            invalid_input(date, APPLY_ON_RULE),
            "case {case:?}: expected the refusal to name the applyOn format rule, got \
             {response}"
        );
        assert_nothing_recorded(&router, &case, &cluster_arn, action).await;
    }
}

#[tokio::test]
async fn an_apply_on_in_the_documented_form_is_the_effective_date_of_the_opt_in() {
    let (router, engine) = emulator();
    let cluster_arn = create_cluster(&router, "goodapplyon").await;

    // The rows differ along the date AND along which action is pending, so the accepted
    // form is shown to be independent of both.
    for (index, (why, date)) in well_formed_dates().into_iter().enumerate() {
        let action = DOCUMENTED_ACTIONS[index % DOCUMENTED_ACTIONS.len()];
        let case = format!("APPLY_ON with {why}: {date:?} / applyAction {action}");
        schedule(&engine, &cluster_arn, &[action]);

        let body = apply_body(&cluster_arn, action, "APPLY_ON", Some(date));
        let (status, response) = call(&router, "POST", "/pending-action", Some(body)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a date in the documented form is accepted, got {status} with \
             {response}"
        );

        let detail = read_back(&router, &case, &cluster_arn, action).await;
        assert_eq!(
            detail["optInStatus"].as_str(),
            Some("APPLY_ON"),
            "case {case:?}: the opt-in must be recorded on the action, got {detail}"
        );
        assert_eq!(
            detail["currentApplyDate"].as_str(),
            Some(date),
            "case {case:?}: the effective date must be the date the request named, got \
             {detail}"
        );
    }
}

#[tokio::test]
async fn an_apply_action_outside_the_documented_set_is_refused_naming_the_action_domain() {
    let (router, engine) = emulator();
    let cluster_arn = create_cluster(&router, "applyactions").await;
    // Every documented action is pending, so the only thing left to refuse a call for is
    // the value it named.
    schedule(&engine, &cluster_arn, DOCUMENTED_ACTIONS);

    for (why, action) in undocumented_actions() {
        for opt_in_type in OPT_IN_TYPES {
            let date = (*opt_in_type == "APPLY_ON").then_some(APPLY_ON_WINDOW);
            let case = format!("{why}: {action:?} / optInType {opt_in_type}");
            let body = apply_body(&cluster_arn, action, opt_in_type, date);
            let (status, response) = call(&router, "POST", "/pending-action", Some(body)).await;

            assert_eq!(
                status, 400,
                "case {case:?}: an action outside the documented set is HTTP 400, got \
                 {status} with {response}"
            );
            assert_eq!(
                error_code(&response),
                "ValidationException",
                "case {case:?}: expected a ValidationException, got {response}"
            );
            assert_eq!(
                message_of(&response),
                invalid_input(action, &apply_action_rule()),
                "case {case:?}: expected the refusal to name the applyAction value \
                 domain, got {response}"
            );
        }
    }

    // None of those calls reached any of the actions that ARE pending.
    for action in DOCUMENTED_ACTIONS {
        assert_nothing_recorded(&router, "after every refused action", &cluster_arn, action).await;
    }
}

#[tokio::test]
async fn a_documented_action_is_refused_for_the_resource_only_when_it_is_not_pending() {
    let (router, engine) = emulator();
    let cluster_arn = create_cluster(&router, "actiondomain").await;

    // One documented action pending at a time: that action is accepted, and each of the
    // others is refused for the RESOURCE — a different refusal from the value-domain one,
    // which is what tells a caller which rule it broke.
    for pending in DOCUMENTED_ACTIONS {
        schedule(&engine, &cluster_arn, &[pending]);

        let case = format!("{pending} is pending");
        let body = apply_body(&cluster_arn, pending, "IMMEDIATE", None);
        let (status, response) = call(&router, "POST", "/pending-action", Some(body)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a documented action that IS pending is accepted, got {status} \
             with {response}"
        );
        let detail = read_back(&router, &case, &cluster_arn, pending).await;
        assert_eq!(
            detail["optInStatus"].as_str(),
            Some("IMMEDIATE"),
            "case {case:?}: the opt-in must be recorded on the action, got {detail}"
        );

        for other in DOCUMENTED_ACTIONS.iter().filter(|other| *other != pending) {
            let case = format!("{other} while only {pending} is pending");
            let body = apply_body(&cluster_arn, other, "IMMEDIATE", None);
            let (status, response) = call(&router, "POST", "/pending-action", Some(body)).await;
            assert_eq!(
                status, 400,
                "case {case:?}: an action the resource has not pending is HTTP 400, got \
                 {status} with {response}"
            );
            assert_eq!(
                message_of(&response),
                format!("Pending maintenance action not found for ResourceArn {cluster_arn}"),
                "case {case:?}: a documented action must be refused for the resource, not \
                 for its value, got {response}"
            );
        }
    }
}
