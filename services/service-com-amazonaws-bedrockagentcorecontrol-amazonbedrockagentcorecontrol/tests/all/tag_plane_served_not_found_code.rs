// SPDX-License-Identifier: CC0-1.0

//! The CODE this control plane's tag plane refuses an unresolvable `resourceArn` with, read
//! off the wire in both places a `restJson1` client looks for it.
//!
//! THE RULE UNDER TEST: every tag operation (`TagResource`, `ListTagsForResource`,
//! `UntagResource`) answers an ARN of a taggable type that resolves to no resource of this
//! account with HTTP 404 and the error code `NotFoundException` — the code the service is
//! served with, which the model names no shape for — in the body's `__type` AND in the
//! `x-amzn-errortype` header `restJson1` resolves an error shape from, carrying the one fixed
//! sentence this plane words that condition with. One answer for one condition: an id nothing
//! ever held and an id whose resource has been deleted are indistinguishable to a caller, so
//! they are refused alike, and the resource is tagged normally for as long as it is there.
//!
//! The rows differ along what the rule generalises over: WHICH of the three operations asked,
//! and WHY the ARN resolves nothing (an id nothing ever held, a held id in another Region, a
//! held id under another account, and an id whose resource's deletion has run to completion).
//!
//! `tag_plane.rs` is the suite for what the plane does with the tags themselves; this one is
//! only about the refusal a client branches on.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bytes::Bytes;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::state;

// The pieces of the request harness that are this crate's and not this plane's: the router
// over one shared engine, how a request is signed, how a response's code and text are read.
// One copy, shared with the suites already using it, so no suite keeps its own idea of them.
use super::harness::{authorization, error_code, router, text, REGION};

/// The error code this plane's 404 carries. The model declares `ResourceNotFoundException`
/// for all three operations and no shape of this name at all
/// (`smithy_query(query="operation",operation="TagResource,ListTagsForResource,\
/// UntagResource")`); what a client matches on is the code the service answers.
const NOT_FOUND_CODE: &str = "NotFoundException";

/// The status that code is carried with.
const NOT_FOUND_STATUS: u16 = 404;

/// The one sentence this plane words an unresolvable `resourceArn` with: no variable part,
/// because the remedy — address a resource that exists — does not depend on the ARN.
const RESOURCE_MISSING: &str = "Resource was not found";

/// How long a row waits for a condition the clock owes (a deletion running to completion)
/// before giving up: generous, and never a span the row asserts on.
const CONDITION_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One request through the router, answering the status, the `x-amzn-errortype` header and the
/// parsed body — the three things a client reads an answer off.
async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, String, Value) {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization())
        .header("host", "bedrock-agentcore-control.amazonaws.com");
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, error_type, parsed)
}

/// Percent-encode every byte a URI component may not carry literally, leaving RFC 3986's
/// unreserved set alone.
fn percent_encoded(value: &str) -> String {
    const UNRESERVED: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    utf8_percent_encode(value, UNRESERVED).to_string()
}

/// The `/tags/{resourceArn}` path of `arn`.
fn tags_uri(arn: &str) -> String {
    format!("/tags/{}", percent_encoded(arn))
}

/// Each of the three tag operations against `arn`: the operation's name and what it answered.
async fn every_tag_operation(
    router: &MultiServiceRouter,
    arn: &str,
) -> Vec<(&'static str, (u16, String, Value))> {
    let mut tags = Map::new();
    tags.insert("probe".to_string(), Value::String("value".to_string()));
    let mut body = Map::new();
    body.insert("tags".to_string(), Value::Object(tags));
    vec![
        (
            "TagResource",
            send(router, "POST", &tags_uri(arn), Some(&Value::Object(body))).await,
        ),
        (
            "ListTagsForResource",
            send(router, "GET", &tags_uri(arn), None).await,
        ),
        (
            "UntagResource",
            send(
                router,
                "DELETE",
                &format!("{}?tagKeys=probe", tags_uri(arn)),
                None,
            )
            .await,
        ),
    ]
}

/// Create one agent runtime, answering its ARN and its id.
async fn create_runtime(router: &MultiServiceRouter, name: &str) -> (String, String) {
    let (status, _, created) = send(
        router,
        "PUT",
        "/runtimes/",
        Some(&json!({
            "agentRuntimeName": name,
            "agentRuntimeArtifact": {"containerConfiguration": {
                "containerUri": "public.ecr.aws/agentcore/demo:v1"
            }},
            "roleArn": "arn:aws:iam::000000000000:role/AgentRole",
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: the agent runtime the rows address is created, got {status} ({created})"
    );
    let arn = text(&created, "agentRuntimeArn");
    let id = text(&created, "agentRuntimeId");
    assert!(
        !arn.is_empty() && !id.is_empty(),
        "setup: the create answers an ARN and an id, got {created}"
    );
    (arn, id)
}

/// Assert that every tag operation refuses `arn` the one way this plane refuses an ARN it
/// resolves nothing for.
async fn assert_refused(router: &MultiServiceRouter, case: &str, arn: &str) {
    for (operation, (status, error_type, answer)) in every_tag_operation(router, arn).await {
        assert_eq!(
            (
                status,
                error_code(&answer).as_str(),
                error_type.as_str(),
                text(&answer, "message").as_str()
            ),
            (
                NOT_FOUND_STATUS,
                NOT_FOUND_CODE,
                NOT_FOUND_CODE,
                RESOURCE_MISSING
            ),
            "case {case:?} ({operation}): expected HTTP {NOT_FOUND_STATUS} {NOT_FOUND_CODE} \
             {RESOURCE_MISSING:?} in the body and the x-amzn-errortype header, got {status} \
             {error_type:?} ({answer})"
        );
    }
}

/// RULE: an ARN of a taggable type that resolves to no resource of this account is refused
/// 404 `NotFoundException` with this plane's fixed sentence, in the body and in the header,
/// by each of the three operations — however it comes to resolve nothing.
#[tokio::test]
async fn every_unresolvable_arn_is_refused_with_the_served_not_found_code() {
    let router = router();
    let (held_arn, _) = create_runtime(&router, "held_runtime").await;
    let held_id = held_arn
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_string();

    // The positive control: while the runtime is there, the plane serves it — so the rows
    // below are about resolution and not about the operations.
    let mut tags = Map::new();
    tags.insert("owner".to_string(), Value::String("held".to_string()));
    let mut request = Map::new();
    request.insert("tags".to_string(), Value::Object(tags));
    let (status, _, answer) = send(
        &router,
        "POST",
        &tags_uri(&held_arn),
        Some(&Value::Object(request)),
    )
    .await;
    assert_eq!(
        status, 204,
        "control: a held runtime accepts tags, got {status} ({answer})"
    );
    let (status, _, listed) = send(&router, "GET", &tags_uri(&held_arn), None).await;
    let reported: BTreeMap<String, String> = listed
        .get("tags")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        value.as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        (status, reported.get("owner").map(String::as_str)),
        (200, Some("held")),
        "control: a held runtime's tags are reported, got {status} ({listed})"
    );

    // (case, the ARN addressed) — each carries a taggable resource type and resolves to no
    // resource of this account in the Region signed for.
    let unresolvable: Vec<(&str, String)> = vec![
        (
            "a runtime id nothing ever held",
            state::runtime_arn(REGION, "absent_runtime-0123456789"),
        ),
        (
            "a gateway id nothing ever held",
            state::gateway_arn(REGION, "absentgateway-0123456789"),
        ),
        (
            "a code-interpreter id nothing ever held",
            state::code_interpreter_arn(REGION, "absentInterpreter-0123456789"),
        ),
        (
            "a held runtime's id in another Region than the request",
            state::runtime_arn("eu-west-2", &held_id),
        ),
        (
            "a held runtime's id under another account",
            state::runtime_arn(REGION, &held_id)
                .replace(::engine::emulator_account_id(), "210987654321"),
        ),
    ];
    for (case, arn) in unresolvable {
        assert_refused(&router, case, &arn).await;
    }
}

/// RULE, on the other way an ARN comes to resolve nothing: once a deletion has run to
/// completion the resource is indistinguishable from one nothing ever held, so its tag plane
/// answers the same 404 `NotFoundException` — the tags went with the resource.
#[tokio::test]
async fn a_runtime_whose_deletion_completed_is_refused_the_same_way() {
    let router = router();
    let (arn, id) = create_runtime(&router, "doomed_runtime").await;

    // Tagged while it was there, so what the deletion takes away is a tag set that really
    // was readable.
    let mut tags = Map::new();
    tags.insert("owner".to_string(), Value::String("doomed".to_string()));
    let mut request = Map::new();
    request.insert("tags".to_string(), Value::Object(tags));
    let (status, _, answer) = send(
        &router,
        "POST",
        &tags_uri(&arn),
        Some(&Value::Object(request)),
    )
    .await;
    assert_eq!(
        status, 204,
        "setup: the live runtime accepts tags, got {status} ({answer})"
    );

    let resource_uri = format!("/runtimes/{id}/");
    // A runtime still coming up refuses its own delete, so the delete waits for the
    // CONDITION — the runtime reporting itself ready — rather than for a span of the test's
    // choosing.
    let deadline = Instant::now() + CONDITION_DEADLINE;
    loop {
        let (status, _, body) = send(&router, "GET", &resource_uri, None).await;
        if status == 200 && text(&body, "status") == "READY" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the runtime never reported READY, last answer {status} ({body})"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    let (status, _, accepted) = send(&router, "DELETE", &resource_uri, None).await;
    assert_eq!(
        status, 202,
        "the deletion is accepted, got {status} ({accepted})"
    );

    // The removal is owed by the clock, so the row looks again until the runtime is gone.
    let deadline = Instant::now() + CONDITION_DEADLINE;
    loop {
        let (status, _, body) = send(&router, "GET", &resource_uri, None).await;
        if status == NOT_FOUND_STATUS {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the runtime's removal never completed, last answer {status} ({body})"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    assert_refused(&router, "a runtime whose deletion completed", &arn).await;
}
