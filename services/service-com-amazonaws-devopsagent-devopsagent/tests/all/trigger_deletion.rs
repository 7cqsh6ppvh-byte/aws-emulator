// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `DeleteTrigger`
//! (DELETE `/trigger/agent-space/{agentSpaceId}/triggers/{triggerId}`), read back
//! through `GetTrigger`.
//!
//! The rules under test:
//!
//! * A delete removes the Trigger it names from the agent space that owns it: every
//!   later read of it reports it as absent, and every other Trigger of the space is
//!   untouched.
//! * The delete is idempotent: once the agent space the caller reached holds no Trigger
//!   under the identifier, the deletion has already happened, so the call reports
//!   success — whether the Trigger was deleted a moment ago, never existed, or lives in
//!   another space (which it is not removed from).
//! * The identifier that names a Trigger is the identifier of the goal whose schedule it
//!   is, so a value without that form is refused as invalid (400 `ValidationException`)
//!   before anything is looked up or removed; a well-formed identifier that names
//!   nothing is not an error, and an `agentSpaceId` that resolves to no space fails
//!   closed with 403 `AccessDeniedException` — and a refused delete removes nothing.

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

/// Create one Trigger in `space` and return its minted identifier.
async fn create_trigger(router: &MultiServiceRouter, space: &str, expression: &str) -> String {
    let (status, body) = call(
        router,
        "POST",
        &format!("/trigger/agent-space/{space}/triggers"),
        Some(json!({
            "type": "SCHEDULE",
            "condition": {"schedule": {"expression": expression}},
            "action": {"agent": "custom", "prompt": "review the oncall backlog"},
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case create in {space:?}: expected 201, got {status} with {body}"
    );
    body["trigger"]["triggerId"]
        .as_str()
        .unwrap_or_else(|| panic!("case create in {space:?}: no triggerId in {body}"))
        .to_string()
}

/// `DELETE .../triggers/{trigger_id}` in `space`.
async fn delete_trigger(
    router: &MultiServiceRouter,
    space: &str,
    trigger_id: &str,
) -> (u16, Value) {
    call(
        router,
        "DELETE",
        &format!("/trigger/agent-space/{space}/triggers/{trigger_id}"),
        None,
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

/// A delete takes the Trigger it names and nothing else, whichever of the space's
/// Triggers it names.
#[tokio::test]
async fn delete_trigger_removes_the_trigger_it_names_and_leaves_the_others() {
    let router = new_router();

    // The rows differ in which of a space's Triggers the delete names, and in how many
    // it holds: the only one, the first of three, the middle one, and the last one.
    let rows: Vec<(&str, usize, usize)> = vec![
        ("the only Trigger", 1, 0),
        ("the first of three", 3, 0),
        ("the middle of three", 3, 1),
        ("the last of three", 3, 2),
    ];
    for (case, count, target) in rows {
        let space = create_space(&router, &format!("trigger-deletion-{count}-{target}")).await;
        let mut ids: Vec<String> = Vec::with_capacity(count);
        for index in 0..count {
            ids.push(create_trigger(&router, &space, &format!("rate({} hours)", index + 1)).await);
        }
        let doomed = ids[target].clone();

        let (code, body) = delete_trigger(&router, &space, &doomed).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected 200, got {code} with {body}"
        );

        // The Trigger is gone for every later read, and asking for the deletion again
        // asks for something that has already happened.
        let (read_code, read) = get_trigger(&router, &space, &doomed).await;
        assert_eq!(
            read_code, 404,
            "case {case:?}: expected 404 reading the deleted Trigger, got {read_code} with {read}"
        );
        assert_eq!(
            error_message(&read),
            format!("Goal not found: {doomed}"),
            "case {case:?}: unexpected refusal message for the deleted Trigger"
        );
        let (repeat_code, repeat) = delete_trigger(&router, &space, &doomed).await;
        assert_eq!(
            repeat_code, 200,
            "case {case:?}: a repeat of the delete must succeed, got {repeat_code} with {repeat}"
        );

        // Every other Trigger of the space is still served.
        for (index, id) in ids.iter().enumerate() {
            if index == target {
                continue;
            }
            let (code, body) = get_trigger(&router, &space, id).await;
            assert_eq!(
                code, 200,
                "case {case:?}: Trigger {index} must survive the delete, got {code} with {body}"
            );
            assert_eq!(
                body["trigger"]["triggerId"].as_str(),
                Some(id.as_str()),
                "case {case:?}: the read must report Trigger {index}, got {body}"
            );
        }
    }
}

/// The three refusal arms of the delete, and what each one leaves in the store.
#[tokio::test]
async fn delete_trigger_refusals_name_the_resource_they_resolved_and_remove_nothing() {
    let router = new_router();
    let space = create_space(&router, "trigger-deletion-refusals").await;
    let other_space = create_space(&router, "trigger-deletion-refusals-other").await;
    let stored = create_trigger(&router, &space, "cron(0 9 * * ? *)").await;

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
        "my-goal-00000000-0000-0000-0000-000000000000",
        "goal-anything",
        "goal-0000000000009999",
        "goal-00000000-0000-0000-0000-00000000000",
    ];
    // Refused the same way whether or not the agent space exists: a value that names no
    // goal names no Trigger in any space, so nothing is looked up.
    for case in malformed {
        for space_id in [space.as_str(), "as-ffffffffffffffff"] {
            let (code, body) = delete_trigger(&router, space_id, case).await;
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
        }
    }

    // A well-formed goal identifier that names no Trigger in a space the caller reached
    // is not an error: the deletion it asks for has already happened. Rows differing in
    // the identifier's digits and case, plus the identifier of a Trigger that exists in
    // ANOTHER space — which is not removed from there by this call.
    let mut absent = vec![
        "goal-00000000-0000-0000-0000-000000000000".to_string(),
        "goal-ffffffff-ffff-ffff-ffff-ffffffffffff".to_string(),
        "goal-ABCDEF01-2345-6789-abcd-EF0123456789".to_string(),
    ];
    absent.push(stored.clone());
    for case in absent {
        let (code, body) = delete_trigger(&router, &other_space, &case).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected 200, got {code} with {body}"
        );
    }

    // An `agentSpaceId` that resolves to no space fails closed, and the refusal names no
    // identifier at all.
    for space_id in ["a", "7", "as-0000000000000000", &"z".repeat(64)] {
        let (code, body) = delete_trigger(&router, space_id, &stored).await;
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

    // Neither the refusals nor the idempotent no-ops above removed anything: the
    // Trigger is still served in the space that owns it.
    let (code, read) = get_trigger(&router, &space, &stored).await;
    assert_eq!(
        code, 200,
        "case refused deletes: expected 200, got {code} with {read}"
    );
    assert_eq!(
        read["trigger"]["triggerId"].as_str(),
        Some(stored.as_str()),
        "case refused deletes: a delete addressed elsewhere must remove nothing, got {read}"
    );
}

/// A deleted Trigger is gone for the operation that changes one too: an update of it
/// reports it as absent rather than resurrecting it.
#[tokio::test]
async fn an_update_of_a_deleted_trigger_reports_it_as_absent() {
    let router = new_router();
    let space = create_space(&router, "trigger-deletion-then-update").await;
    let trigger_id = create_trigger(&router, &space, "rate(1 hour)").await;

    // The Trigger is updated first, so the delete takes a Trigger whose state a previous
    // write had moved.
    let (code, body) = call(
        &router,
        "PATCH",
        &format!("/trigger/agent-space/{space}/triggers/{trigger_id}"),
        Some(json!({"status": "DISABLED"})),
    )
    .await;
    assert_eq!(
        code, 200,
        "case update before delete: expected 200, got {code} with {body}"
    );

    let (code, body) = delete_trigger(&router, &space, &trigger_id).await;
    assert_eq!(code, 200, "case delete: expected 200, got {code} with {body}");

    let (code, body) = call(
        &router,
        "PATCH",
        &format!("/trigger/agent-space/{space}/triggers/{trigger_id}"),
        Some(json!({"status": "ENABLED"})),
    )
    .await;
    assert_eq!(
        code, 404,
        "case update after delete: expected 404, got {code} with {body}"
    );
    assert_eq!(
        error_message(&body),
        format!("Goal not found: {trigger_id}"),
        "case update after delete: unexpected refusal message"
    );
    let (code, body) = get_trigger(&router, &space, &trigger_id).await;
    assert_eq!(
        code, 404,
        "case read after delete: expected 404, got {code} with {body}"
    );
}
