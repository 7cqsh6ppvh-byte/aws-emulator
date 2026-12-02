// SPDX-License-Identifier: CC0-1.0

//! The request each response of this service names, and the audit record of the call that
//! answered it.
//!
//! RULE: every response this service sends carries the request id in the response header
//! this protocol reports it in (`x-amzn-RequestId`), freshly minted per call — a success, a
//! modelled error and a refusal no operation produced alike — and the management event
//! CloudTrail reports for a served call carries that very id as its `requestID`, with
//! `readOnly` true for an operation that reports state and false for one that changes it.
//!
//! The id is a property of the RESPONSE and not of any modelled shape: no output or error
//! shape of this model declares it, so nothing a handler returns can carry it, and a client
//! reads it off the response (`ResponseMetadata.RequestId` in an SDK) to name the call in a
//! support case or to find the audit record of it.
//!
//! Every case below is driven over the wire (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: CostOptimizationHubService.<Operation>`) on the same multi-service router
//! the emulator boots, over an engine the suite holds — the audit log is a store of that one
//! shared engine, which is where this service writes a record and CloudTrail reads it.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_costoptimizationhub_costoptimizationhubservice as cost_optimization_hub;
use smithy_server_runtime::MultiServiceRouter;

use cost_optimization_hub::service::management_events::EVENT_SOURCE;
use service_common::on_behalf_of_calls::management_event_log;
// The FORM of a request id is the shared statement of it, so this suite asserts the id its
// responses carry without restating that form.
use service_common::query_error_envelope::is_request_id;

use crate::cost_optimization_hub::{error_code, ORGANIZATION_VIEW_DENIAL};

/// The response header AWS reports a request id in, as this protocol carries it. Spelled in
/// lower case because that is how HTTP header names compare.
const REQUEST_ID_HEADER: &str = "x-amzn-requestid";

/// What one call answered: its status, the request it named, and its body.
struct Answered {
    status: u16,
    request_id: String,
    body: Value,
}

/// A router with only this service mounted, over `engine` — the assembly `core/router`
/// performs, minus the other services.
///
/// The suite builds it over an engine it keeps a handle on, which the sibling suites'
/// `router()` does not hand back: the record of a served call goes into a store of that
/// shared engine, and reading it back is half of what this suite asserts.
fn router_over(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    // In-process tests sign with a placeholder key; signature verification is a front-door
    // setting, not part of what these tests are about.
    router.set_request_authentication(false);
    router.register_service(cost_optimization_hub::EmulatedService::new(Arc::clone(
        engine,
    )));
    router
}

/// Call the operation `X-Amz-Target` names on `target`, answering what the caller sees —
/// including the header the response names its request in, which the sibling suites' `call`
/// does not report.
async fn dispatch(router: &MultiServiceRouter, target: &str, body: &Value) -> Answered {
    let request = http::Request::builder()
        .method("POST")
        .uri("https://cost-optimization-hub.us-east-1.amazonaws.com/")
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", target)
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEMULATOR/20260101/us-east-1/cost-optimization-hub/aws4_request, \
             SignedHeaders=host;x-amz-target, Signature=0000",
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("the request builds");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let request_id = response
        .headers()
        .get(REQUEST_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    Answered {
        status,
        request_id,
        body,
    }
}

/// Call one modelled operation of this service.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> Answered {
    dispatch(
        router,
        &format!("CostOptimizationHubService.{operation}"),
        body,
    )
    .await
}

/// The record documents the account's event history holds, newest last, as CloudTrail
/// reports each one.
fn records(engine: &Arc<engine::InMemoryEngine>) -> Vec<Value> {
    let log = management_event_log(&**engine).expect("the account's management-event log");
    let held = log.lock();
    held.iter()
        .map(::service_common::management_events::ManagementEvent::to_cloudtrail_event_json)
        .collect()
}

/// The ONE record naming request `request_id` — the join a client holding a response makes.
fn joined_by_request_id(case: &str, records: &[Value], request_id: &str) -> Value {
    let found: Vec<&Value> = records
        .iter()
        .filter(|record| record.get("requestID") == Some(&json!(request_id)))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected exactly one record naming request {request_id:?}, got {found:?}"
    );
    found[0].clone()
}

/// One row of the record table below: the call that was served, the response its caller got,
/// and what the record of it must say.
///
/// A struct rather than a tuple because the row carries six facts, and a reader of the
/// assertion has to see which is which.
struct RecordedCase<'a> {
    /// What this row is, as every assertion names it.
    case: &'a str,
    /// What the caller was answered, which is where the id the record is found by comes from.
    answered: &'a Answered,
    /// The `eventName` CloudTrail reports the call under.
    event_name: &'a str,
    /// The operation's own semantics, which is the event's `readOnly`.
    read_only: bool,
    /// The parameters the call was dispatched with, as the record reports them.
    parameters: Value,
    /// The `errorCode` the record carries, and `None` for a call that did not fail.
    error_code: Option<&'a str>,
}

/// RULE: every response names the request it answered in the protocol's request-id header,
/// as a lowercase 36-character UUID — whatever the response is.
///
/// The cases span the classes of answer this service can send: a read's success, a write's
/// success, a refusal a modelled constraint owes, a modelled error a handler raised, and a
/// failure NO operation produced (a target the model does not name), which is rendered by
/// the framework rather than by an operation.
#[tokio::test]
async fn every_response_names_the_request_it_answers() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_over(&engine);
    // (case, the target called, the body, the status expected)
    let cases: [(&str, &str, Value, u16); 7] = [
        (
            "a read's success",
            "CostOptimizationHubService.ListEnrollmentStatuses",
            json!({}),
            200,
        ),
        (
            "another read's success",
            "CostOptimizationHubService.GetPreferences",
            json!({}),
            200,
        ),
        (
            "a write's success",
            "CostOptimizationHubService.UpdateEnrollmentStatus",
            json!({"status": "Active"}),
            200,
        ),
        (
            "a refusal of a value outside the accepted set",
            "CostOptimizationHubService.UpdateEnrollmentStatus",
            json!({"status": "Enrolled"}),
            400,
        ),
        (
            "a refusal a modelled constraint owes",
            "CostOptimizationHubService.GetRecommendation",
            json!({}),
            400,
        ),
        (
            "a modelled error a handler raised",
            "CostOptimizationHubService.ListEnrollmentStatuses",
            json!({"includeOrganizationInfo": true}),
            403,
        ),
        (
            "a failure no operation produced",
            "CostOptimizationHubService.NoSuchOperation",
            json!({}),
            // The framework's own answer to a target this model does not name, rendered by
            // the definition rather than by an operation — which is the case this row is
            // here for: such a response names its request too.
            501,
        ),
    ];

    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (case, target, body, expected_status) in cases {
        let answered = dispatch(&router, target, &body).await;
        assert_eq!(
            answered.status, expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {} with {}",
            answered.status, answered.body
        );
        assert!(
            is_request_id(&answered.request_id),
            "case {case:?}: expected a lowercase UUID in {REQUEST_ID_HEADER}, got {:?}",
            answered.request_id
        );
        assert!(
            seen.insert(answered.request_id.clone()),
            "case {case:?}: expected an id no other response carried, got {:?}",
            answered.request_id
        );
    }
    // The two refusals are the answers a client most needs to name, so their wording is
    // pinned beside the header: the id is added to the response and nothing else about it
    // changes.
    let refused = dispatch(
        &router,
        "CostOptimizationHubService.ListEnrollmentStatuses",
        &json!({"includeOrganizationInfo": true}),
    )
    .await;
    assert_eq!(
        (
            error_code(&refused.body),
            refused.body["message"].as_str().unwrap_or_default(),
        ),
        ("AccessDeniedException".to_string(), ORGANIZATION_VIEW_DENIAL),
        "case \"a modelled error a handler raised\": expected the body the renderer wrote, \
         got {}",
        refused.body
    );
}

/// RULE: the id is minted PER CALL, so two calls — the same operation with the same input
/// included — are never answered under the same id. A client that could not tell two calls
/// apart by id could not correlate either of them.
#[tokio::test]
async fn two_identical_calls_are_answered_under_different_ids() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_over(&engine);
    // (case, the operation, the body) — one read and one write, each called twice with the
    // very same input.
    let cases: [(&str, &str, Value); 3] = [
        ("a read", "ListEnrollmentStatuses", json!({})),
        (
            "a write",
            "UpdateEnrollmentStatus",
            json!({"status": "Inactive"}),
        ),
        (
            "a refusal",
            "UpdateEnrollmentStatus",
            json!({"status": "Enrolled"}),
        ),
    ];
    for (case, operation, body) in cases {
        let first = call(&router, operation, &body).await;
        let again = call(&router, operation, &body).await;
        assert!(
            is_request_id(&first.request_id) && is_request_id(&again.request_id),
            "case {case:?}: expected a lowercase UUID on both answers, got {:?} and {:?}",
            first.request_id,
            again.request_id
        );
        assert_ne!(
            first.request_id, again.request_id,
            "case {case:?}: expected a freshly minted id per call, got {:?} twice",
            first.request_id
        );
    }
}

/// RULE: a call this service serves is a management event of the account, recorded under the
/// id the CALLER was answered with, so a client holding a response finds the record of that
/// very call — with `readOnly` true for an operation that reports state and false for one
/// that changes it, the parameters it was dispatched with, and what a write answered. A
/// failure a HANDLER answered is a dispatched call too, so its record carries that fault
/// SHAPE's own name and the parameters the call carried — unlike the refusal this service's
/// permission check answers ahead of the handler, which carries the authorization layer's own
/// code and no parameters (asserted end to end, with a principal IAM holds policies for, in
/// `core/router/tests/all/cost_optimization_hub_management_events.rs`).
#[tokio::test]
async fn a_served_call_is_recorded_under_the_id_its_caller_was_answered_with() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_over(&engine);

    let write = call(&router, "UpdateEnrollmentStatus", &json!({"status": "Active"})).await;
    let read = call(&router, "ListEnrollmentStatuses", &json!({})).await;
    let preferences = call(
        &router,
        "UpdatePreferences",
        &json!({"preferredCommitment": {"term": "OneYear", "paymentOption": "NoUpfront"}}),
    )
    .await;
    // The organization-scoped read a HANDLER of this service refuses with the model's own
    // `AccessDeniedException` at the same 403 the permission check answers: a dispatched call,
    // which is what its record has to say.
    let refused_by_the_handler = call(
        &router,
        "ListEnrollmentStatuses",
        &json!({"includeOrganizationInfo": true}),
    )
    .await;
    for (case, answered, expected_status) in [
        ("the enrollment write", &write, 200),
        ("the enrollment read", &read, 200),
        ("the preference write", &preferences, 200),
        (
            "the read a handler refused",
            &refused_by_the_handler,
            403,
        ),
    ] {
        assert_eq!(
            answered.status, expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {} with {}",
            answered.status, answered.body
        );
    }

    let history = records(&engine);
    let rows: [RecordedCase<'_>; 4] = [
        RecordedCase {
            case: "the enrollment write",
            answered: &write,
            event_name: "UpdateEnrollmentStatus",
            read_only: false,
            parameters: json!({"status": "Active"}),
            error_code: None,
        },
        RecordedCase {
            case: "the enrollment read",
            answered: &read,
            event_name: "ListEnrollmentStatuses",
            read_only: true,
            // The member carrying the read's scope is expressed in the built input, so the
            // parameters a record carries are the ones the call was dispatched with rather
            // than the bytes the request held.
            parameters: json!({"includeOrganizationInfo": false}),
            error_code: None,
        },
        RecordedCase {
            case: "the preference write",
            answered: &preferences,
            event_name: "UpdatePreferences",
            read_only: false,
            parameters: json!({
                "preferredCommitment": {"term": "OneYear", "paymentOption": "NoUpfront"}
            }),
            error_code: None,
        },
        RecordedCase {
            case: "the read a handler refused",
            answered: &refused_by_the_handler,
            event_name: "ListEnrollmentStatuses",
            read_only: true,
            parameters: json!({"includeOrganizationInfo": true}),
            // The fault SHAPE's own name, because the call WAS dispatched — and the
            // parameters beside it, for the same reason.
            error_code: Some("AccessDeniedException"),
        },
    ];
    for RecordedCase {
        case,
        answered,
        event_name,
        read_only,
        parameters,
        error_code,
    } in rows
    {
        let record = joined_by_request_id(case, &history, &answered.request_id);
        assert_eq!(
            (
                record.get("eventName"),
                record.get("eventSource"),
                record.get("readOnly"),
                record.get("managementEvent"),
                record.get("errorCode").and_then(Value::as_str),
                record.get("requestParameters"),
            ),
            (
                Some(&json!(event_name)),
                Some(&json!(EVENT_SOURCE)),
                Some(&json!(read_only)),
                Some(&json!(true)),
                error_code,
                Some(&parameters),
            ),
            "case {case:?}: expected the served call's own record, got {record}"
        );
        // CloudTrail records a READ with a null `responseElements`; a write carries what it
        // answered — the very body its caller got, which is what a reader auditing the
        // change needs. A failed call answered none.
        let answered_with = record
            .get("responseElements")
            .cloned()
            .unwrap_or(Value::Null);
        let expected = if read_only || error_code.is_some() {
            Value::Null
        } else {
            answered.body.clone()
        };
        assert_eq!(
            answered_with, expected,
            "case {case:?}: expected the elements of a {} call, got {record}",
            if read_only { "reporting" } else { "mutating" }
        );
    }
}

/// RULE: a call refused BEFORE it was dispatched is not recorded as a call the API served: a
/// request a modelled constraint refuses reached no operation, so event history holds no
/// record of it — while the response still names its request, so the caller can name the
/// attempt.
///
/// The counterpart of the authorization refusal, which IS a served call of the account and is
/// recorded with the authorization layer's own code — asserted end to end, with a principal
/// IAM holds policies for, in
/// `core/router/tests/all/cost_optimization_hub_management_events.rs`.
#[tokio::test]
async fn a_request_refused_before_dispatch_leaves_no_record_but_still_names_its_request() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_over(&engine);
    // (case, the operation, the body a modelled constraint refuses)
    let cases: [(&str, &str, Value); 3] = [
        (
            "a required member absent",
            "UpdateEnrollmentStatus",
            json!({}),
        ),
        (
            "another required member absent",
            "GetRecommendation",
            json!({}),
        ),
        (
            "two required members absent",
            "ListEfficiencyMetrics",
            json!({}),
        ),
    ];
    for (case, operation, body) in cases {
        let refused = call(&router, operation, &body).await;
        assert_eq!(
            (refused.status, error_code(&refused.body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected the modelled refusal, got {} with {}",
            refused.status,
            refused.body
        );
        assert!(
            is_request_id(&refused.request_id),
            "case {case:?}: expected a lowercase UUID in {REQUEST_ID_HEADER}, got {:?}",
            refused.request_id
        );
        let named: Vec<Value> = records(&engine)
            .into_iter()
            .filter(|record| record.get("requestID") == Some(&json!(refused.request_id)))
            .collect();
        assert!(
            named.is_empty(),
            "case {case:?}: expected no record of a request that reached no operation, got \
             {named:?}"
        );
    }
}
