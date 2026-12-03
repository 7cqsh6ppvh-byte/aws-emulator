// SPDX-License-Identifier: CC0-1.0

//! Which resource a `DeleteAgentRuntimeEndpoint` reports missing, end to end over HTTP.
//!
//! One rule: the removal of an agent runtime endpoint resolves the PARENT runtime before
//! the name it is asked to take away, because there is nothing to remove an endpoint from
//! when the account holds no runtime of that id. So
//!
//! * a delete naming a runtime this service does not hold is the modelled 404
//!   `ResourceNotFoundException` reporting that RUNTIME, in the sentence this control plane
//!   words a runtime a change cannot resolve in — "Agent '<agentRuntimeId>' was not found.
//!   Please check the agent ID and try again." — whose only variable part is the
//!   `agentRuntimeId` the request path carried, with the endpoint name nowhere in it;
//! * the endpoint-granularity sentence ("Agent endpoint with name <endpointName> not found
//!   for agent <agentRuntimeId>") is what the same delete answers once the runtime IS there
//!   and does not carry the name, so the two cases are distinguishable by text;
//! * and neither refusal writes anything: an endpoint the runtime does hold is still there
//!   afterwards, and the delete that names it is served.
//!
//! Sources: `smithy_query(query="operation",operation="DeleteAgentRuntimeEndpoint,\
//! CreateAgentRuntimeEndpoint,GetAgentRuntimeEndpoint,CreateAgentRuntime,\
//! DeleteAgentRuntime")` for the routes (`DELETE
//! /runtimes/{agentRuntimeId}/runtime-endpoints/{endpointName}/`, success 202), the
//! `@required` `@httpLabel` members, the `@httpQuery` `@idempotencyToken` `clientToken` and
//! the modelled errors with their HTTP statuses, and the `AgentRuntimeId`
//! (`^[a-zA-Z][a-zA-Z0-9_]{0,99}-[a-zA-Z0-9]{10}$`), `EndpointName`
//! (`^[a-zA-Z][a-zA-Z0-9_]{0,47}$`) and `ClientToken` (length 33..256) grammars the rows
//! span.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The region every request here is signed for.
const REGION: &str = "us-east-1";

/// A role ARN inside `RoleArn`'s pattern `^arn:aws(-[^:]+)?:iam::([0-9]{12})?:role/.+$`.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AgentRole";

/// How long a poll loop waits for the clock-owed removal of a deleted runtime, and how long
/// it waits between two looks. Generous: the loop finishes as soon as the removal is due,
/// and the deadline only catches a removal that never comes.
const REMOVAL_DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(engine));
    router
}

/// A SigV4 `Authorization` header for this service: what the router routes on.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/\
         aws4_request, SignedHeaders=host, Signature=abc"
    )
}

/// One answer: the status, the error code `restJson1` puts in `__type`, the `message` the
/// body carries and the parsed body itself.
struct Answer {
    status: u16,
    code: String,
    message: String,
    body: Value,
}

async fn send(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<&Value>) -> Answer {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization())
        .header("host", "bedrock-agentcore-control.us-east-1.amazonaws.com");
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("a well-formed request");
    let response = router.dispatch(request).await;
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    Answer {
        status: response.status().as_u16(),
        code: parsed
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or("<no __type>")
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_string(),
        message: parsed
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        body: parsed,
    }
}

fn text(body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The sentence a request asking to CHANGE a runtime owes for a runtime this service does
/// not hold: the id the path carried, in single quotes, and the remedy.
fn agent_not_found_on_change(runtime_id: &str) -> String {
    format!("Agent '{runtime_id}' was not found. Please check the agent ID and try again.")
}

/// The sentence a delete owes once the runtime is there and does not carry the name.
fn endpoint_not_found(endpoint_name: &str, runtime_id: &str) -> String {
    format!("Agent endpoint with name {endpoint_name} not found for agent {runtime_id}")
}

/// A container artifact whose URI satisfies `RuntimeContainerUri`'s ECR pattern.
fn container_artifact(tag: &str) -> Value {
    json!({"containerConfiguration": {
        "containerUri": format!("public.ecr.aws/agentcore/demo:{tag}")
    }})
}

/// Create one agent runtime and return the `agentRuntimeId` the service minted for it.
async fn create_runtime(router: &MultiServiceRouter, name: &str) -> String {
    let answer = send(
        router,
        "PUT",
        "/runtimes/",
        Some(&json!({
            "agentRuntimeName": name,
            "agentRuntimeArtifact": container_artifact("v1"),
            "roleArn": ROLE_ARN,
        })),
    )
    .await;
    assert_eq!(
        answer.status, 202,
        "setup: creating the runtime {name:?} must succeed for this suite to say anything, got {} \
         with {}",
        answer.status, answer.body
    );
    text(&answer.body, "/agentRuntimeId")
}

/// `PUT /runtimes/{agentRuntimeId}/runtime-endpoints/` — the create, which addresses the
/// runtime and names the endpoint in its body.
async fn create_endpoint(router: &MultiServiceRouter, runtime_id: &str, name: &str) -> Answer {
    send(
        router,
        "PUT",
        &format!("/runtimes/{runtime_id}/runtime-endpoints/"),
        Some(&json!({"name": name})),
    )
    .await
}

/// `DELETE /runtimes/{agentRuntimeId}/runtime-endpoints/{endpointName}/`, with the
/// `clientToken` the model binds to the query string when the row carries one.
async fn delete_endpoint(
    router: &MultiServiceRouter,
    runtime_id: &str,
    endpoint_name: &str,
    client_token: Option<&str>,
) -> Answer {
    let uri = match client_token {
        None => format!("/runtimes/{runtime_id}/runtime-endpoints/{endpoint_name}/"),
        Some(token) => format!(
            "/runtimes/{runtime_id}/runtime-endpoints/{endpoint_name}/?clientToken={token}"
        ),
    };
    send(router, "DELETE", &uri, None).await
}

/// Delete one runtime and look again until the removal the clock owes it has happened, so
/// a row asking about a runtime that is GONE is asking about one that is.
async fn delete_runtime_and_wait(router: &MultiServiceRouter, runtime_id: &str, case: &str) {
    let accepted = send(router, "DELETE", &format!("/runtimes/{runtime_id}/"), None).await;
    assert_eq!(
        accepted.status, 202,
        "case {case:?}: setup DeleteAgentRuntime must be accepted, got {} with {}",
        accepted.status, accepted.body
    );
    let deadline = Instant::now() + REMOVAL_DEADLINE;
    loop {
        let probe = send(router, "GET", &format!("/runtimes/{runtime_id}/"), None).await;
        if probe.status == 404 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the deleted runtime never went away, last answer {} with {}",
            probe.status,
            probe.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// THE RULE: a delete naming a runtime this service does not hold reports that runtime.
///
/// The rows differ along the form of the `agentRuntimeId` (the shortest the pattern admits,
/// one carrying underscores and digits, the longest it admits), along the form of the
/// `endpointName` (the shortest, one carrying digits and underscores, the 48-character
/// bound), and along whether the delete carries the modelled `clientToken`.
#[tokio::test]
async fn a_delete_naming_an_unknown_runtime_reports_the_runtime() {
    let router = router();

    // `AgentRuntimeId` is `^[a-zA-Z][a-zA-Z0-9_]{0,99}-[a-zA-Z0-9]{10}$`: the longest id is
    // 100 characters, a hyphen and 10 more. `EndpointName` is `^[a-zA-Z][a-zA-Z0-9_]{0,47}$`,
    // so the longest name is 48 characters.
    let longest_runtime_id = format!("r{}-0123456789", "a".repeat(99));
    let longest_endpoint_name = format!("e{}", "x".repeat(47));

    // (case, the agentRuntimeId the path carries, the endpointName it carries, the
    //  clientToken the delete carries)
    let rows: Vec<(&str, String, String, Option<&str>)> = vec![
        (
            "the shortest id the pattern admits, bare",
            "A-0000000000".to_string(),
            "live".to_string(),
            None,
        ),
        (
            "an id carrying underscores and digits, with an idempotency token",
            "a_runtime2-0123456789".to_string(),
            "canary_v2_0".to_string(),
            Some("deleteEndpointTokenAAAAAAAAAAAAAAAA"),
        ),
        (
            "the longest id the pattern admits, at the 48-character name bound",
            longest_runtime_id.clone(),
            longest_endpoint_name.clone(),
            None,
        ),
        (
            "the shortest endpoint name the pattern admits",
            "probe_runtime-ZZZZ999999".to_string(),
            "e".to_string(),
            Some("deleteEndpointTokenBBBBBBBBBBBBBBBB"),
        ),
    ];

    for (case, runtime_id, endpoint_name, client_token) in rows {
        let refused = delete_endpoint(&router, &runtime_id, &endpoint_name, client_token).await;
        let expected = agent_not_found_on_change(&runtime_id);
        assert_eq!(
            (refused.status, refused.code.as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a runtime that is not there is the modelled 404 \
             ResourceNotFoundException, got {} {:?} with {}",
            refused.status,
            refused.code,
            refused.body
        );
        assert_eq!(
            refused.message, expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            refused.message
        );
        assert!(
            !refused.message.contains("endpoint")
                && !refused.message.contains(::engine::emulator_account_id())
                && !refused.message.contains("version"),
            "case {case:?}: the sentence reports the runtime alone, so it speaks of no \
             endpoint, no account and no version, got {:?}",
            refused.message
        );
        assert_ne!(
            refused.message,
            endpoint_not_found(&endpoint_name, &runtime_id),
            "case {case:?}: the endpoint-granularity sentence belongs to a runtime that IS \
             there, got {:?}",
            refused.message
        );
    }
}

/// THE RULE's other half: once the runtime IS there, the same delete reports the ENDPOINT it
/// could not find — so the two refusals are distinguishable by text, and a client can tell
/// which resource is absent.
///
/// The rows differ along what is missing (a name the runtime never held, a name another
/// runtime holds, a name this very runtime held until the delete took it away) and along
/// whether the delete carries a `clientToken`.
#[tokio::test]
async fn a_delete_on_a_stored_runtime_reports_the_endpoint() {
    let router = router();
    let owner = create_runtime(&router, "owner_runtime").await;
    let other = create_runtime(&router, "other_runtime").await;
    let created = create_endpoint(&router, &owner, "onlyHere").await;
    assert_eq!(
        created.status, 202,
        "setup: the endpoint create must succeed for this suite to say anything, got {} with {}",
        created.status, created.body
    );
    let gone = create_endpoint(&router, &owner, "takenAway").await;
    assert_eq!(
        gone.status, 202,
        "setup: the second endpoint create must succeed, got {} with {}",
        gone.status, gone.body
    );
    let removed = delete_endpoint(&router, &owner, "takenAway", None).await;
    assert_eq!(
        removed.status, 202,
        "setup: removing that endpoint must be served, got {} with {}",
        removed.status, removed.body
    );

    // (case, the runtime the path carries, the endpointName it carries, the clientToken)
    let rows: Vec<(&str, &String, &str, Option<&str>)> = vec![
        (
            "a name the runtime never held",
            &owner,
            "neverCreated",
            None,
        ),
        (
            "a name another runtime holds",
            &other,
            "onlyHere",
            Some("endpointTokenCCCCCCCCCCCCCCCCCCCCC"),
        ),
        (
            "a name this runtime held until it was removed",
            &owner,
            "takenAway",
            None,
        ),
    ];

    for (case, runtime_id, endpoint_name, client_token) in rows {
        let refused = delete_endpoint(&router, runtime_id, endpoint_name, client_token).await;
        let expected = endpoint_not_found(endpoint_name, runtime_id);
        assert_eq!(
            (refused.status, refused.code.as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: an endpoint that is not there is the modelled 404 \
             ResourceNotFoundException, got {} {:?} with {}",
            refused.status,
            refused.code,
            refused.body
        );
        assert_eq!(
            refused.message, expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            refused.message
        );
        assert_ne!(
            refused.message,
            agent_not_found_on_change(runtime_id),
            "case {case:?}: a runtime that IS there must not be reported missing, got {:?}",
            refused.message
        );
    }

    // Neither refusal wrote anything: the endpoint the runtime does hold is still there, and
    // the delete that names it is served.
    let held = send(
        &router,
        "GET",
        &format!("/runtimes/{owner}/runtime-endpoints/onlyHere/"),
        None,
    )
    .await;
    assert_eq!(
        (held.status, text(&held.body, "/name").as_str()),
        (200, "onlyHere"),
        "the refusals above changed nothing, got {} with {}",
        held.status,
        held.body
    );
    let served = delete_endpoint(&router, &owner, "onlyHere", None).await;
    assert_eq!(
        (served.status, text(&served.body, "/endpointName").as_str()),
        (202, "onlyHere"),
        "the endpoint the runtime holds is removed on request, got {} with {}",
        served.status,
        served.body
    );
}

/// THE RULE is about the ORDER the two labels are resolved in, not about which of them was
/// never created: an endpoint that DID exist, on a runtime that has since gone away, is
/// reported as the missing runtime — the parent is resolved first, so the child is never
/// reached.
///
/// The rows differ along the endpoint the runtime carried (the service-managed one alone, a
/// caller-created one that was removed before the runtime) and along whether the delete
/// carries a `clientToken`.
#[tokio::test]
async fn a_delete_on_a_runtime_that_went_away_reports_the_runtime() {
    for (case, endpoint_name, created_first, client_token) in [
        ("the endpoint this service manages", "DEFAULT", false, None),
        (
            "an endpoint the caller created and removed before the runtime",
            "retired",
            true,
            Some("goneRuntimeTokenDDDDDDDDDDDDDDDDDD"),
        ),
    ] {
        let router = router();
        let runtime_id = create_runtime(&router, "runtime_that_goes_away").await;
        if created_first {
            let created = create_endpoint(&router, &runtime_id, endpoint_name).await;
            assert_eq!(
                created.status, 202,
                "case {case:?}: the endpoint create must succeed, got {} with {}",
                created.status, created.body
            );
            let removed = delete_endpoint(&router, &runtime_id, endpoint_name, None).await;
            assert_eq!(
                removed.status, 202,
                "case {case:?}: removing the endpoint must be served, got {} with {}",
                removed.status, removed.body
            );
        }
        delete_runtime_and_wait(&router, &runtime_id, case).await;

        let refused = delete_endpoint(&router, &runtime_id, endpoint_name, client_token).await;
        let expected = agent_not_found_on_change(&runtime_id);
        assert_eq!(
            (
                refused.status,
                refused.code.as_str(),
                refused.message.as_str()
            ),
            (404, "ResourceNotFoundException", expected.as_str()),
            "case {case:?}: the runtime is gone, so expected 404 ResourceNotFoundException \
             {expected:?}, got {} {:?} {:?}",
            refused.status,
            refused.code,
            refused.message
        );
    }
}
