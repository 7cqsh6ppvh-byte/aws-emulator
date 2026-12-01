// SPDX-License-Identifier: CC0-1.0

//! An APPLICATION inference profile that exists on the Amazon Bedrock control plane is a
//! `modelId` the Bedrock Runtime data plane invokes.
//!
//! The rule under test: **an identifier the inference surfaces resolve a model from names a
//! model either directly or through a PROFILE, and a profile is resolved out of the
//! profiles that exist — so an `application-inference-profile` ARN of a profile this
//! account holds is served as the model its `modelSource.copyFrom` names, with the
//! throughput that source asks for, and `ResourceNotFoundException` is reserved for an
//! identifier that resolves to nothing.** Three crates have to agree for that to hold
//! (CloudFormation deploys the profile, the Bedrock control plane creates it, the Bedrock
//! Runtime data plane resolves it), so the suite lives here: a crate-local test can only
//! ever see one side of it.
//!
//! The rows differ along what the rule generalises over: where the profile came from (a
//! `CreateInferenceProfile` call, a CloudFormation `AWS::Bedrock::ApplicationInferenceProfile`
//! resource), what its `modelSource.copyFrom` names (a SYSTEM_DEFINED cross-region profile,
//! a foundation model offered on demand, a foundation model offered through a profile
//! only), which model family that model belongs to, and which inference surface the ARN is
//! submitted to (`Converse`, `InvokeModel`, `CountTokens`).
//!
//! The refusal half is the same rule: an `application-inference-profile` ARN no profile was
//! created under — and one whose profile has since been deleted, through either plane — is
//! answered `ResourceNotFoundException`.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{form_encode, opt_element, outputs_of};

/// The Region every request here is signed for. A Region of a geography Amazon Bedrock
/// publishes cross-region inference profiles in, which is what lets a row copy from one.
const REGION: &str = "us-east-1";

/// The signing name the whole Bedrock family shares; the route decides which member serves
/// a request.
const BEDROCK: &str = "bedrock";

/// The hosts the two Bedrock planes are addressed at.
const CONTROL_HOST: &str = "bedrock.us-east-1.amazonaws.com";
const RUNTIME_HOST: &str = "bedrock-runtime.us-east-1.amazonaws.com";

/// How long one poll of a stack's status waits before asking again, and how many times: a
/// deployment settles well inside this budget, which is generous so a loaded host does not
/// decide the outcome.
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const POLLS: usize = 100;

/// The CloudFormation resource type that declares one of these profiles.
const PROFILE_TYPE: &str = "AWS::Bedrock::ApplicationInferenceProfile";

/// The `InferenceProfileType` a profile an account creates is classified as, beside the one
/// Amazon Bedrock publishes (`smithy_query(query="shape",shape="InferenceProfileType")`).
const SYSTEM_DEFINED: &str = "SYSTEM_DEFINED";

/// The error shape the inference surfaces answer an identifier that resolves to nothing
/// with (`smithy_query(query="operation",operation="Converse")`: client, HTTP 404).
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The cross-region profile the recorded deployment copies from, by the
/// `inferenceProfileId` Amazon Bedrock publishes it under in this geography — a profile over
/// a model that is offered through a profile ONLY, which is the case that cannot be served
/// as a foundation-model identifier at all.
const CROSS_REGION_PROFILE_ID: &str = "us.amazon.nova-micro-v1:0";

/// Foundation models of three families whose own `foundation-model` ARN a row copies from:
/// one Amazon Titan Text model and one Anthropic Claude model offered on demand, and the
/// Amazon Nova model that is offered through an inference profile only.
const TITAN_MODEL: &str = "amazon.titan-text-lite-v1";
const CLAUDE_MODEL: &str = "anthropic.claude-3-haiku-20240307-v1:0";
const PROFILE_ONLY_MODEL: &str = "amazon.nova-micro-v1:0";

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly
/// as `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_bedrock_amazonbedrockcontrolplaneservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what
/// routes the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, Signature=000000000000000000000000000000000000\
         0000000000000000000000000"
    )
}

/// What one call to either plane answered: the status, the wire error code a refusal names
/// and the parsed document.
struct Answer {
    status: u16,
    /// The `x-amzn-errortype` header restJson1 resolves an error shape from, falling back to
    /// the body's `__type`; empty where the answer named none.
    error_code: String,
    body: Value,
}

/// One call on either Bedrock plane's restJson1 wire.
async fn call(
    router: &MultiServiceRouter,
    host: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answer {
    let payload = body
        .map(|value| Bytes::from(value.to_string()))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", host)
        .header("content-type", "application/json")
        .header("authorization", authorization(BEDROCK))
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let header = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let bytes = response.into_body();
    let parsed: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    let error_code = if header.is_empty() {
        parsed
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    } else {
        header
    };
    Answer {
        status,
        // A value in either place may be qualified by a namespace or a URL.
        error_code: error_code
            .rsplit(['#', '/'])
            .next()
            .unwrap_or_default()
            .to_string(),
        body: parsed,
    }
}

/// One `modelId` (or `inferenceProfileIdentifier`) as a single path segment, the way an SDK
/// writes an ARN into a path label.
fn label(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace(':', "%3A")
        .replace('/', "%2F")
}

/// `CreateInferenceProfile` over `copy_from` (`POST /inference-profiles`), answering the
/// profile ARN that service minted.
async fn create_profile(router: &MultiServiceRouter, name: &str, copy_from: &str) -> String {
    let answered = call(
        router,
        CONTROL_HOST,
        "POST",
        "/inference-profiles",
        Some(json!({
            "inferenceProfileName": name,
            "modelSource": {"copyFrom": copy_from},
        })),
    )
    .await;
    assert_eq!(
        answered.status, 201,
        "case {name:?}: expected HTTP 201 from CreateInferenceProfile over {copy_from}, got \
         {} with {}",
        answered.status, answered.body
    );
    answered.body["inferenceProfileArn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {name:?}: a created profile carries an inferenceProfileArn, got {}",
                answered.body
            )
        })
        .to_string()
}

/// `GetInferenceProfile` on one identifier
/// (`GET /inference-profiles/{inferenceProfileIdentifier}`).
async fn get_profile(router: &MultiServiceRouter, identifier: &str) -> Answer {
    call(
        router,
        CONTROL_HOST,
        "GET",
        &format!("/inference-profiles/{}", label(identifier)),
        None,
    )
    .await
}

/// `DeleteInferenceProfile` on one identifier.
async fn delete_profile(router: &MultiServiceRouter, identifier: &str) -> Answer {
    call(
        router,
        CONTROL_HOST,
        "DELETE",
        &format!("/inference-profiles/{}", label(identifier)),
        None,
    )
    .await
}

/// `Converse` on one `modelId` (`POST /model/{modelId}/converse`), with the one-turn
/// request the recorded deployment makes.
async fn converse(router: &MultiServiceRouter, model_id: &str) -> Answer {
    call(
        router,
        RUNTIME_HOST,
        "POST",
        &format!("/model/{}/converse", label(model_id)),
        Some(json!({
            "messages": [{"role": "user", "content": [{"text": "Reply with the single word: ok"}]}],
            "inferenceConfig": {"maxTokens": 16},
        })),
    )
    .await
}

/// `CountTokens` on one `modelId` (`POST /model/{modelId}/count-tokens`), which NAMES a
/// model without invoking it — the other side of the same resolution stage.
async fn count_tokens(router: &MultiServiceRouter, model_id: &str) -> Answer {
    call(
        router,
        RUNTIME_HOST,
        "POST",
        &format!("/model/{}/count-tokens", label(model_id)),
        Some(json!({
            "input": {"converse": {"messages": [{"role": "user", "content": [{"text": "ok"}]}]}},
        })),
    )
    .await
}

/// `InvokeModel` on one `modelId` (`POST /model/{modelId}/invoke`) with `body` in the
/// family's own request envelope.
async fn invoke_model(router: &MultiServiceRouter, model_id: &str, body: Value) -> Answer {
    call(
        router,
        RUNTIME_HOST,
        "POST",
        &format!("/model/{}/invoke", label(model_id)),
        Some(body),
    )
    .await
}

/// The `foundation-model` ARN of a model in this Region, which is one of the two forms
/// `InferenceProfileModelSource$copyFrom` admits (a model ARN carries no account).
fn foundation_model_arn(model_id: &str) -> String {
    format!("arn:aws:bedrock:{REGION}::foundation-model/{model_id}")
}

/// The `inferenceProfileArn` Amazon Bedrock publishes `profile_id` under in this Region,
/// read out of that service's OWN listing rather than built here.
async fn published_profile_arn(router: &MultiServiceRouter, profile_id: &str) -> String {
    let listed = call(
        router,
        CONTROL_HOST,
        "GET",
        &format!("/inference-profiles?type={SYSTEM_DEFINED}"),
        None,
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "expected HTTP 200 from ListInferenceProfiles, got {} with {}",
        listed.status, listed.body
    );
    let summaries = listed.body["inferenceProfileSummaries"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let found = summaries.iter().find(|summary| {
        summary["inferenceProfileId"].as_str() == Some(profile_id)
    });
    found
        .and_then(|summary| summary["inferenceProfileArn"].as_str())
        .unwrap_or_else(|| {
            panic!(
                "Amazon Bedrock publishes {profile_id} in {REGION}, so the {SYSTEM_DEFINED} \
                 listing must carry it; got {} summaries",
                summaries.len()
            )
        })
        .to_string()
}

/// Call one CloudFormation action over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Poll `DescribeStacks` until the stack reports a status that is not `*_IN_PROGRESS`, or no
/// longer resolves at all — which is what a stack whose delete has finished does.
///
/// The settle is owed from the instant the resources reach their status, which no fixed
/// sleep can name, so the condition is polled rather than waited out.
async fn settled(router: &MultiServiceRouter, stack: &str) -> (u16, String) {
    let mut last = (0u16, String::new());
    for _ in 0..POLLS {
        let (status, body) = cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        last = (status, body);
        if status != 200 || !reported.ends_with("_IN_PROGRESS") {
            return last;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    last
}

/// The text a Converse turn answered with.
fn converse_text(answered: &Value) -> String {
    answered["output"]["message"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Every assertion a SERVED turn owes: the required members of `ConverseResponse`
/// (`smithy_query(query="operation",operation="Converse")`: `output`, `stopReason`, `usage`
/// and `metrics` are all required) and a non-empty text content block.
fn assert_served_turn(case: &str, answered: &Answer) {
    assert_eq!(
        answered.status, 200,
        "case {case:?}: expected HTTP 200 from Converse, got {} ({}) with {}",
        answered.status, answered.error_code, answered.body
    );
    let text = converse_text(&answered.body);
    assert!(
        !text.trim().is_empty(),
        "case {case:?}: expected a non-empty text content block, got {}",
        answered.body
    );
    assert_eq!(
        answered.body["output"]["message"]["role"].as_str(),
        Some("assistant"),
        "case {case:?}: expected the turn's role to be assistant, got {}",
        answered.body
    );
    for member in ["stopReason", "usage", "metrics"] {
        assert!(
            !answered.body[member].is_null(),
            "case {case:?}: expected the required {member} member, got {}",
            answered.body
        );
    }
    for counted in ["inputTokens", "outputTokens", "totalTokens"] {
        let reported = answered.body["usage"][counted].as_i64();
        assert!(
            reported.is_some_and(|tokens| tokens >= 0),
            "case {case:?}: expected usage.{counted} to be counted, got {}",
            answered.body
        );
    }
}

/// RULE: a profile a CloudFormation stack deployed is invocable by the ARN that stack
/// published, on every surface that resolves a `modelId`; deleting the stack deletes the
/// profile, and the ARN then resolves to nothing.
#[tokio::test]
async fn a_deployed_application_inference_profile_is_invocable_by_its_published_arn() {
    let router = build_router();
    let source = published_profile_arn(&router, CROSS_REGION_PROFILE_ID).await;
    let stack = "bedrock-app-profile-invocation";
    let template = json!({
        "Parameters": {"ProfileName": {"Type": "String"}},
        "Resources": {
            "Profile": {
                "Type": PROFILE_TYPE,
                "Properties": {
                    "InferenceProfileName": {"Ref": "ProfileName"},
                    "ModelSource": {"CopyFrom": source},
                },
            },
        },
        "Outputs": {
            "InferenceProfileArn": {
                "Value": {"Fn::GetAtt": ["Profile", "InferenceProfileArn"]}
            },
        },
    })
    .to_string();
    let (status, body) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", &template),
            ("Parameters.member.1.ParameterKey", "ProfileName"),
            ("Parameters.member.1.ParameterValue", "deployed-profile"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from CreateStack, got {status} with {body}"
    );
    let (_, described) = settled(&router, stack).await;
    let reported = opt_element(&described, "StackStatus").unwrap_or_default();
    assert_eq!(
        reported, "CREATE_COMPLETE",
        "expected the stack to reach CREATE_COMPLETE, got {reported} with {described}"
    );
    let profile_arn = outputs_of(&described)
        .get("InferenceProfileArn")
        .cloned()
        .unwrap_or_default();
    assert!(
        !profile_arn.is_empty(),
        "expected the stack to publish the profile ARN, got {described}"
    );

    // The control plane holds the profile the stack published — the two planes are asked
    // about the same resource.
    let read = get_profile(&router, &profile_arn).await;
    assert_eq!(
        read.status, 200,
        "expected GetInferenceProfile on the published ARN to answer 200, got {} ({}) with {}",
        read.status, read.error_code, read.body
    );

    // Every surface that resolves a `modelId` resolves it.
    assert_served_turn("the deployed profile, Converse", &converse(&router, &profile_arn).await);
    let invoked = invoke_model(
        &router,
        &profile_arn,
        json!({
            "messages": [{"role": "user", "content": [{"text": "Reply with the single word: ok"}]}],
            "inferenceConfig": {"maxTokens": 16},
        }),
    )
    .await;
    assert_eq!(
        invoked.status, 200,
        "case \"the deployed profile, InvokeModel\": expected HTTP 200, got {} ({}) with {}",
        invoked.status, invoked.error_code, invoked.body
    );
    let counted = count_tokens(&router, &profile_arn).await;
    let counted_directly = count_tokens(&router, CROSS_REGION_PROFILE_ID).await;
    assert_eq!(
        (counted.status, counted.error_code.as_str()),
        (counted_directly.status, counted_directly.error_code.as_str()),
        "case \"the deployed profile, CountTokens\": naming the model through the profile must \
         answer what naming it directly answers: got {} ({}) with {} against {} ({}) with {}",
        counted.status,
        counted.error_code,
        counted.body,
        counted_directly.status,
        counted_directly.error_code,
        counted_directly.body
    );
    assert_ne!(
        counted.error_code, RESOURCE_NOT_FOUND,
        "case \"the deployed profile, CountTokens\": a profile this account holds must not be \
         reported as absent, got {} with {}",
        counted.status, counted.body
    );

    // Deleting the stack deletes the profile, and the ARN then names nothing.
    let (status, body) = cloudformation(&router, "DeleteStack", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from DeleteStack, got {status} with {body}"
    );
    settled(&router, stack).await;
    let read = get_profile(&router, &profile_arn).await;
    assert_eq!(
        read.status, 404,
        "expected the deleted profile to be gone from the control plane, got {} with {}",
        read.status, read.body
    );
    let refused = converse(&router, &profile_arn).await;
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (404, RESOURCE_NOT_FOUND),
        "case \"the deleted profile\": expected 404 {RESOURCE_NOT_FOUND}, got {} ({}) with {}",
        refused.status,
        refused.error_code,
        refused.body
    );
}

/// One row: the source a profile copies from, and the identifier that names the SAME model
/// without going through a profile.
struct Row {
    case: &'static str,
    name: &'static str,
    /// `modelSource.copyFrom`, built from the Region's published listing where the row
    /// copies a cross-region profile.
    copy_from: String,
    /// The `modelId` that names what the source names, directly: the published profile's own
    /// id, or the foundation model's bare id.
    directly: String,
}

/// RULE: a profile is served exactly as the source it copies from is — the model, and the
/// throughput that source asks for.
#[tokio::test]
async fn an_application_profile_is_served_as_the_source_it_copies_from() {
    let router = build_router();
    let rows = vec![
        Row {
            case: "a cross-region profile over a model offered through a profile only",
            name: "profile-over-published",
            copy_from: published_profile_arn(&router, CROSS_REGION_PROFILE_ID).await,
            directly: CROSS_REGION_PROFILE_ID.to_string(),
        },
        Row {
            case: "a foundation model offered on demand (Amazon Titan Text)",
            name: "profile-over-titan",
            copy_from: foundation_model_arn(TITAN_MODEL),
            directly: TITAN_MODEL.to_string(),
        },
        Row {
            case: "a foundation model of another family (Anthropic Claude)",
            name: "profile-over-claude",
            copy_from: foundation_model_arn(CLAUDE_MODEL),
            directly: CLAUDE_MODEL.to_string(),
        },
        Row {
            case: "a foundation model offered through a profile only",
            name: "profile-over-profile-only-model",
            copy_from: foundation_model_arn(PROFILE_ONLY_MODEL),
            directly: PROFILE_ONLY_MODEL.to_string(),
        },
    ];

    for row in rows {
        let case = row.case;
        let profile_arn = create_profile(&router, row.name, &row.copy_from).await;
        let read = get_profile(&router, &profile_arn).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: expected the created profile to be readable, got {} with {}",
            read.status, read.body
        );

        let through_profile = converse(&router, &profile_arn).await;
        let direct = converse(&router, &row.directly).await;
        assert_eq!(
            (through_profile.status, through_profile.error_code.as_str()),
            (direct.status, direct.error_code.as_str()),
            "case {case:?}: naming the model through the profile must answer what naming it \
             directly ({}) answers: got {} ({}) with {} against {} ({}) with {}",
            row.directly,
            through_profile.status,
            through_profile.error_code,
            through_profile.body,
            direct.status,
            direct.error_code,
            direct.body
        );
        // Whichever of the two answers the source earns, the profile is RESOLVED: the
        // identifier never answers that the resource it names does not exist.
        assert_ne!(
            through_profile.error_code, RESOURCE_NOT_FOUND,
            "case {case:?}: a profile this account holds must not be reported as absent, got \
             {} with {}",
            through_profile.status, through_profile.body
        );
        if direct.status == 200 {
            assert_served_turn(case, &through_profile);
        }

        // The same holds for a surface that only NAMES a model: the profile is resolved to
        // the same model, so the count it reports is that model's own.
        let counted = count_tokens(&router, &profile_arn).await;
        let counted_directly = count_tokens(&router, &row.directly).await;
        assert_eq!(
            (counted.status, counted.error_code.as_str()),
            (
                counted_directly.status,
                counted_directly.error_code.as_str()
            ),
            "case {case:?}: CountTokens through the profile must answer what naming the model \
             directly ({}) answers: got {} ({}) with {} against {} ({}) with {}",
            row.directly,
            counted.status,
            counted.error_code,
            counted.body,
            counted_directly.status,
            counted_directly.error_code,
            counted_directly.body
        );
        if counted_directly.status == 200 {
            assert_eq!(
                counted.body["inputTokens"], counted_directly.body["inputTokens"],
                "case {case:?}: the profile counts the same model's input, got {} against {}",
                counted.body, counted_directly.body
            );
        }
    }
}

/// RULE: the refusal is reserved for an identifier that resolves to nothing — an
/// `application-inference-profile` ARN no profile of this account was created under.
#[tokio::test]
async fn an_application_profile_arn_that_names_no_profile_is_not_found() {
    let router = build_router();
    // A profile created and then DELETED through the control plane's own call, so the ARN is
    // one this account really minted and no longer holds.
    let deleted = create_profile(
        &router,
        "profile-to-delete",
        &foundation_model_arn(TITAN_MODEL),
    )
    .await;
    let dropped = delete_profile(&router, &deleted).await;
    assert_eq!(
        dropped.status, 200,
        "expected DeleteInferenceProfile to answer 200, got {} with {}",
        dropped.status, dropped.body
    );
    // One that is still there, as the control for every row below.
    let held = create_profile(&router, "profile-held", &foundation_model_arn(TITAN_MODEL)).await;
    // The held profile's own id, which the two rows below address in another Region and
    // under another account: an identity is the whole ARN, so neither of those names it.
    let held_id = held.rsplit('/').next().unwrap_or_default().to_string();
    let elsewhere =
        format!("arn:aws:bedrock:eu-west-1:000000000000:application-inference-profile/{held_id}");
    let other_account =
        format!("arn:aws:bedrock:{REGION}:123456789012:application-inference-profile/{held_id}");
    for alien in [&elsewhere, &other_account] {
        assert_ne!(
            alien, &held,
            "the rows below must address an ARN that is not the held profile's"
        );
    }

    let rows = vec![
        ("a profile this account holds", held.clone(), true),
        ("a profile this account deleted", deleted, false),
        (
            "an id no create ever minted",
            format!(
                "arn:aws:bedrock:{REGION}:000000000000:application-inference-profile/0000zzzz0000"
            ),
            false,
        ),
        (
            "the held profile's id in another Region",
            elsewhere,
            false,
        ),
        (
            "the held profile's id under another account",
            other_account,
            false,
        ),
    ];

    for (case, model_id, resolves) in rows {
        let answered = converse(&router, &model_id).await;
        if resolves {
            assert_served_turn(case, &answered);
        } else {
            assert_eq!(
                (answered.status, answered.error_code.as_str()),
                (404, RESOURCE_NOT_FOUND),
                "case {case:?}: expected 404 {RESOURCE_NOT_FOUND} for {model_id}, got {} ({}) \
                 with {}",
                answered.status,
                answered.error_code,
                answered.body
            );
        }
    }
}
