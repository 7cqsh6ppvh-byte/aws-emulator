// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `UpdateTrigger`
//! (PATCH `/trigger/agent-space/{agentSpaceId}/triggers/{triggerId}`), read back
//! through `GetTrigger`.
//!
//! The rules under test:
//!
//! * `UpdateTrigger` changes the status of a stored Trigger and nothing else: the new
//!   status is persisted, reported by the update and by every later read, the rest of
//!   the Trigger is reported unchanged, and `updatedAt` moves to the instant the change
//!   applied while `createdAt` stays where the create put it.
//! * A request that names no new status changes nothing at all — it reports the stored
//!   Trigger and does not move `updatedAt`.
//! * `@idempotencyToken`: a repeat carrying the token a previous update of the same
//!   Trigger recorded applies nothing a second time and reports the Trigger as it
//!   stands; the same token presented for another Trigger is a different request, so it
//!   applies.
//! * The identifier that names a Trigger is the identifier of the goal whose schedule it
//!   is, so a value without that form is refused as invalid (400 `ValidationException`)
//!   before anything is looked up or written; a well-formed identifier that names
//!   nothing in a space the caller reached is 404 `ResourceNotFoundException`, and an
//!   `agentSpaceId` that resolves to no space fails closed with 403
//!   `AccessDeniedException`.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which is
/// how the router resolves which service claims a request. Signature verification is
/// switched off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// The form a Trigger identifier takes — a goal identifier — as the refusal states it.
const GOAL_ID_PATTERN: &str =
    "^goal-[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$";

/// The published bounds of `UpdateTriggerRequest$status` (`TriggerStatus`,
/// `@length(min: 1, max: 64)`), from
/// `smithy_query(query="operation", operation="UpdateTrigger")`. `TriggerStatus` is a
/// free-form string in the model: it declares no value set, so any value inside these
/// bounds is one the service stores.
const TRIGGER_STATUS_MIN_LEN: usize = 1;
const TRIGGER_STATUS_MAX_LEN: usize = 64;

/// One emulator: a single shared engine behind the production router.
fn new_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_devopsagent_devopsagent::EmulatedService::new(engine),
    );
    router
}

/// Send one request and return its status and parsed body (`Value::Null` for an empty
/// body).
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .as_ref()
        .map(|b| Bytes::from(serde_json::to_vec(b).expect("serialize request body")))
        .unwrap_or_default();
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "aidevops.us-west-2.amazonaws.com")
        .header("authorization", AUTHORIZATION);
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("build request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            panic!(
                "response body is not JSON ({e}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// The wire error code (`__type`) of an error response.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `message` of an error response.
fn error_message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// Create an agent space and return its minted id.
async fn create_space(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = call(router, "POST", "/v1/agentspaces", Some(json!({"name": name}))).await;
    assert_eq!(status, 201, "case {name:?}: expected 201, got {status}");
    body["agentSpace"]["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no agentSpaceId in {body}"))
        .to_string()
}

/// `POST .../triggers` in `space` and return the created Trigger.
async fn create_trigger(router: &MultiServiceRouter, space: &str, request: Value) -> Value {
    let (status, body) = call(
        router,
        "POST",
        &format!("/trigger/agent-space/{space}/triggers"),
        Some(request),
    )
    .await;
    assert_eq!(
        status, 201,
        "case create in {space:?}: expected 201, got {status} with {body}"
    );
    body["trigger"].clone()
}

/// A create request this plane serves, firing on a fixed schedule, with `status` named
/// only when the caller asks for one.
fn schedule_request(status: Option<&str>) -> Value {
    let mut request = json!({
        "type": "SCHEDULE",
        "condition": {"schedule": {"expression": "cron(0 9 * * ? *)"}},
        "action": {"agent": "custom", "prompt": "review the oncall backlog"},
    });
    if let Some(status) = status {
        request["status"] = json!(status);
    }
    request
}

/// `PATCH .../triggers/{trigger_id}` in `space`.
async fn update_trigger(
    router: &MultiServiceRouter,
    space: &str,
    trigger_id: &str,
    request: Value,
) -> (u16, Value) {
    call(
        router,
        "PATCH",
        &format!("/trigger/agent-space/{space}/triggers/{trigger_id}"),
        Some(request),
    )
    .await
}

/// `GET .../triggers/{trigger_id}` in `space`.
async fn get_trigger(router: &MultiServiceRouter, space: &str, trigger_id: &str) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!("/trigger/agent-space/{space}/triggers/{trigger_id}"),
        None,
    )
    .await
}

/// The refusal a Trigger identifier without the goal form gets: one sentence naming the
/// validated member and the pattern it must satisfy, with no echo of the rejected value.
fn identifier_refusal() -> String {
    format!(
        "1 validation error detected. Value at '/goalId' failed to satisfy constraint: \
         Member must satisfy regular expression pattern: {GOAL_ID_PATTERN}"
    )
}

/// A timestamp member of a reported Trigger, as a number.
fn timestamp(trigger: &Value, member: &str, case: &str) -> f64 {
    trigger[member]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case}: {member} must be a timestamp, got {trigger}"))
}

/// The statuses an update is driven through: rows differing in value, character class,
/// case and length, including both published bounds of `TriggerStatus`.
fn status_rows() -> Vec<String> {
    vec![
        "DISABLED".to_string(),
        "ENABLED".to_string(),
        "PAUSED".to_string(),
        "paused".to_string(),
        "Needs.Review_2".to_string(),
        "a".repeat(TRIGGER_STATUS_MIN_LEN),
        "z".repeat(TRIGGER_STATUS_MAX_LEN),
    ]
}

/// What an update persists is what it reports and what every later read reports, and it
/// changes nothing else about the Trigger.
#[tokio::test]
async fn update_trigger_persists_the_new_status_and_leaves_the_rest_of_the_trigger_alone() {
    let router = new_router();
    let space = create_space(&router, "trigger-status-updates").await;

    // The Trigger starts at the status its create named, and each row moves it to
    // another — including a row that names the status it is already at, so the update is
    // driven over a value that changes nothing about the status itself.
    let created = create_trigger(&router, &space, schedule_request(Some("ENABLED"))).await;
    let trigger_id = created["triggerId"]
        .as_str()
        .unwrap_or_else(|| panic!("no triggerId in {created}"))
        .to_string();
    let created_at = timestamp(&created, "createdAt", "create");

    let mut previous = created.clone();
    for status in status_rows() {
        let case = format!("status {status:?}");
        let (code, body) = update_trigger(
            &router,
            &space,
            &trigger_id,
            json!({"status": status.clone()}),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case}: expected 200, got {code} with {body}"
        );
        let updated = body["trigger"].clone();
        assert_eq!(
            updated["status"].as_str(),
            Some(status.as_str()),
            "case {case}: expected the submitted status, got {updated}"
        );
        // Every other member is what the create persisted.
        for member in ["triggerId", "agentSpaceId", "type", "condition", "action"] {
            assert_eq!(
                updated[member], created[member],
                "case {case}: {member} must be unchanged by the update, got {updated}"
            );
        }
        assert_eq!(
            timestamp(&updated, "createdAt", &case),
            created_at,
            "case {case}: createdAt must stay where the create put it, got {updated}"
        );
        // The change applied at this instant, so `updatedAt` is at or past the one the
        // previous report carried, and never before the create.
        let updated_at = timestamp(&updated, "updatedAt", &case);
        assert!(
            updated_at >= timestamp(&previous, "updatedAt", &case) && updated_at >= created_at,
            "case {case}: updatedAt must not move backwards, got {updated_at} after {previous}"
        );

        // The read reports exactly what the update stored, twice over: a report must not
        // change what a later caller sees.
        let (first_code, first) = get_trigger(&router, &space, &trigger_id).await;
        assert_eq!(
            first_code, 200,
            "case {case}: expected 200, got {first_code} with {first}"
        );
        assert_eq!(
            first["trigger"], updated,
            "case {case}: the read must report the updated Trigger"
        );
        let (_, second) = get_trigger(&router, &space, &trigger_id).await;
        assert_eq!(
            second, first,
            "case {case}: two reads of one Trigger must agree"
        );
        previous = updated;
    }

    // One character past the published `status` bound is outside the modelled length, so
    // the boundary validator refuses it and nothing is stored.
    let too_long = "z".repeat(TRIGGER_STATUS_MAX_LEN + 1);
    let (code, body) = update_trigger(&router, &space, &trigger_id, json!({"status": too_long})).await;
    assert_eq!(
        code, 400,
        "case status one past its bound: expected 400, got {code} with {body}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case status one past its bound: expected ValidationException, got {body}"
    );
    let (_, read) = get_trigger(&router, &space, &trigger_id).await;
    assert_eq!(
        read["trigger"], previous,
        "case status one past its bound: the refused update must store nothing"
    );
}

/// A request that names no new status changes nothing at all, whatever status the
/// Trigger is in.
#[tokio::test]
async fn an_update_that_names_no_status_changes_nothing() {
    let router = new_router();
    let space = create_space(&router, "trigger-status-noop").await;

    // Rows differing in the status the Trigger is in when the empty update arrives: the
    // one a create defaults to, one the create named, and one a previous update applied.
    let rows: Vec<(&str, Option<&str>, Option<&str>)> = vec![
        ("created without a status", None, None),
        ("created with a status", Some("DISABLED"), None),
        ("already updated", Some("ENABLED"), Some("PAUSED")),
    ];
    for (case, created_status, updated_status) in rows {
        let trigger = create_trigger(&router, &space, schedule_request(created_status)).await;
        let trigger_id = trigger["triggerId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no triggerId in {trigger}"))
            .to_string();
        let before = match updated_status {
            Some(status) => {
                let (code, body) =
                    update_trigger(&router, &space, &trigger_id, json!({"status": status})).await;
                assert_eq!(
                    code, 200,
                    "case {case:?}: expected 200, got {code} with {body}"
                );
                body["trigger"].clone()
            }
            None => trigger,
        };

        let (code, body) = update_trigger(&router, &space, &trigger_id, json!({})).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected 200, got {code} with {body}"
        );
        assert_eq!(
            body["trigger"], before,
            "case {case:?}: an update naming no status must report the Trigger unchanged"
        );
        let (_, read) = get_trigger(&router, &space, &trigger_id).await;
        assert_eq!(
            read["trigger"], before,
            "case {case:?}: an update naming no status must change nothing a later caller sees"
        );
    }
}

/// A repeat carrying the token of a previous update of the same Trigger applies nothing
/// a second time; the same token presented for another Trigger is a different request.
#[tokio::test]
async fn update_trigger_replays_its_idempotency_token() {
    let router = new_router();
    let space = create_space(&router, "trigger-status-idempotency").await;

    let first_trigger = create_trigger(&router, &space, schedule_request(Some("ENABLED"))).await;
    let first_id = first_trigger["triggerId"]
        .as_str()
        .unwrap_or_else(|| panic!("no triggerId in {first_trigger}"))
        .to_string();
    let second_trigger = create_trigger(&router, &space, schedule_request(Some("ENABLED"))).await;
    let second_id = second_trigger["triggerId"]
        .as_str()
        .unwrap_or_else(|| panic!("no triggerId in {second_trigger}"))
        .to_string();

    let token = "update-token-one";
    let (code, applied) = update_trigger(
        &router,
        &space,
        &first_id,
        json!({"status": "DISABLED", "clientToken": token}),
    )
    .await;
    assert_eq!(
        code, 200,
        "case first update: expected 200, got {code} with {applied}"
    );
    let applied = applied["trigger"].clone();
    assert_eq!(
        applied["status"].as_str(),
        Some("DISABLED"),
        "case first update: expected the submitted status, got {applied}"
    );

    // The same token for the same Trigger, each row asking for a different change: none
    // of them applies, and each reports the Trigger as the first update left it.
    for status in ["ENABLED", "PAUSED"] {
        let case = format!("repeat asking for {status:?}");
        let (code, body) = update_trigger(
            &router,
            &space,
            &first_id,
            json!({"status": status, "clientToken": token}),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case}: expected 200, got {code} with {body}"
        );
        assert_eq!(
            body["trigger"], applied,
            "case {case}: a repeat must report the Trigger the first update left"
        );
        let (_, read) = get_trigger(&router, &space, &first_id).await;
        assert_eq!(
            read["trigger"], applied,
            "case {case}: a repeat must apply nothing a second time"
        );
    }

    // The same token addressed to ANOTHER Trigger is a different request, so it applies.
    let (code, body) = update_trigger(
        &router,
        &space,
        &second_id,
        json!({"status": "PAUSED", "clientToken": token}),
    )
    .await;
    assert_eq!(
        code, 200,
        "case other Trigger, same token: expected 200, got {code} with {body}"
    );
    assert_eq!(
        body["trigger"]["status"].as_str(),
        Some("PAUSED"),
        "case other Trigger, same token: the update must apply, got {}",
        body["trigger"]
    );
    let (_, read) = get_trigger(&router, &space, &second_id).await;
    assert_eq!(
        read["trigger"], body["trigger"],
        "case other Trigger, same token: the read must report the updated Trigger"
    );

    // A fresh token applies to the first Trigger, so the replay above is decided from
    // the token and not from the Trigger having been updated once.
    let (code, body) = update_trigger(
        &router,
        &space,
        &first_id,
        json!({"status": "ENABLED", "clientToken": "update-token-two"}),
    )
    .await;
    assert_eq!(
        code, 200,
        "case fresh token: expected 200, got {code} with {body}"
    );
    assert_eq!(
        body["trigger"]["status"].as_str(),
        Some("ENABLED"),
        "case fresh token: the update must apply, got {}",
        body["trigger"]
    );
}

/// The three refusal arms of the update, and what each one leaves in the store.
#[tokio::test]
async fn update_trigger_refusals_name_the_resource_they_resolved() {
    let router = new_router();
    let space = create_space(&router, "trigger-status-refusals").await;
    let other_space = create_space(&router, "trigger-status-refusals-other").await;
    let stored = create_trigger(&router, &space, schedule_request(Some("ENABLED"))).await;
    let trigger_id = stored["triggerId"]
        .as_str()
        .unwrap_or_else(|| panic!("no triggerId in {stored}"))
        .to_string();

    // Values that satisfy `ResourceId` (`^[a-zA-Z0-9_.-]+$`, 1..128) — so the boundary
    // validator passes them and this service's own guard is what refuses them — and are
    // not goal identifiers: no prefix, a wrong prefix, the prefix alone, the prefix in
    // the wrong case or joined by the wrong separator, the prefix not at the start, and
    // the prefix followed by something that is not a UUID.
    let malformed = [
        "0001",
        "trigger-00000000-0000-0000-0000-000000000000",
        "task-0000000000000001",
        "goal",
        "goal-",
        "GOAL-00000000-0000-0000-0000-000000000000",
        "goal_00000000-0000-0000-0000-000000000000",
        "goal.00000000-0000-0000-0000-000000000000",
        "my-goal-00000000-0000-0000-0000-000000000000",
        "goal-anything",
        "goal-0000000000009999",
        "goal-00000000-0000-0000-0000-00000000000",
    ];
    // Refused the same way whether or not the agent space exists: a value that names no
    // goal names no Trigger in any space, so nothing is looked up.
    for case in malformed {
        for space_id in [space.as_str(), "as-ffffffffffffffff"] {
            let (code, body) =
                update_trigger(&router, space_id, case, json!({"status": "DISABLED"})).await;
            assert_eq!(
                code, 400,
                "case {case:?} in space {space_id:?}: expected 400, got {code} with {body}"
            );
            assert_eq!(
                error_code(&body),
                "ValidationException",
                "case {case:?} in space {space_id:?}: expected ValidationException, got {body}"
            );
            assert_eq!(
                error_message(&body),
                identifier_refusal(),
                "case {case:?} in space {space_id:?}: unexpected refusal message"
            );
            assert_eq!(
                body["fieldList"][0]["path"].as_str(),
                Some("/goalId"),
                "case {case:?} in space {space_id:?}: expected the goal identifier field path, \
                 got {}",
                body["fieldList"]
            );
        }
    }

    // A goal identifier that names no Trigger in a space the caller reached is a
    // different failure: the request is well formed, the resource is simply absent —
    // including the identifier of a Trigger that exists in another space.
    let mut absent = vec![
        "goal-00000000-0000-0000-0000-000000000000".to_string(),
        "goal-ffffffff-ffff-ffff-ffff-ffffffffffff".to_string(),
        "goal-ABCDEF01-2345-6789-abcd-EF0123456789".to_string(),
    ];
    absent.push(trigger_id.clone());
    for case in absent {
        let (code, body) =
            update_trigger(&router, &other_space, &case, json!({"status": "DISABLED"})).await;
        assert_eq!(
            code, 404,
            "case {case:?}: expected 404, got {code} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("Goal not found: {case}"),
            "case {case:?}: unexpected refusal message"
        );
    }

    // An `agentSpaceId` that resolves to no space fails closed, and the refusal names no
    // identifier at all.
    for space_id in ["a", "7", "as-0000000000000000", &"z".repeat(64)] {
        let (code, body) =
            update_trigger(&router, space_id, &trigger_id, json!({"status": "DISABLED"})).await;
        assert_eq!(
            code, 403,
            "case absent space {space_id:?}: expected 403, got {code} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "AccessDeniedException",
            "case absent space {space_id:?}: expected AccessDeniedException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            "Access denied",
            "case absent space {space_id:?}: unexpected refusal message"
        );
    }

    // Every refusal above stored nothing: the Trigger is as its create left it.
    let (code, read) = get_trigger(&router, &space, &trigger_id).await;
    assert_eq!(
        code, 200,
        "case refused updates: expected 200, got {code} with {read}"
    );
    assert_eq!(
        read["trigger"], stored,
        "case refused updates: a refused update must change nothing"
    );
}
