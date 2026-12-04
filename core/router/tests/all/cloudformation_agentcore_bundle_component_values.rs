// SPDX-License-Identifier: CC0-1.0

//! What a component configuration's VALUES are, read through the Amazon Bedrock AgentCore
//! control plane, for a configuration bundle that reached it two ways: through the control
//! plane's own `CreateConfigurationBundle`, and through an
//! `AWS::BedrockAgentCore::ConfigurationBundle` a CloudFormation stack declared.
//!
//! The rule under test: **`ComponentConfiguration$configuration` is a Smithy `document`, so
//! the control plane stores and reports the document it was HANDED, type for type — a number
//! stays a number and a boolean stays a boolean — and the coercion of a template's scalars
//! to TEXT belongs to the CloudFormation property marshalling for a resource type whose
//! schema types that property's values as strings, not to the service's store.** Two crates
//! have to agree for the rule to hold (CloudFormation makes the create, the AgentCore
//! control plane answers the read), so the suite lives here: a crate-local test can only
//! ever see one side of it.
//!
//! The rows differ along what the rule generalises over: the KIND of leaf (boolean, whole
//! number, fractional number, string, null), where the leaf sits (directly under the
//! configuration, inside a nested object, inside an array), and which path the bundle
//! reached the control plane by.
//!
//! Nothing here waits a fixed time for a stack: a deployment's own transitions are
//! clock-owed, so the wait polls the condition it is waiting for until it holds or a
//! generous deadline passes ([`settled_stack`]).

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{form_encode, opt_element, outputs_of};

/// The region every request here is signed for.
const REGION: &str = "us-east-1";

/// How long a clock-owed transition is waited for before the wait is a failure.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How often a wait looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The signing name both AgentCore planes share (`sigv4Name: bedrock-agentcore`).
const AGENTCORE: &str = "bedrock-agentcore";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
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
        service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what
/// routes the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation action over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(String, String)],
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

/// Call one AgentCore control-plane operation over its own restJson1 wire.
async fn agentcore(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|document| document.to_string()).unwrap_or_default();
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header(
            "host",
            format!("bedrock-agentcore-control.{REGION}.amazonaws.com"),
        )
        .header("authorization", authorization(AGENTCORE));
    if !payload.is_empty() {
        request = request.header("content-type", "application/json");
    }
    let request = request
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answer: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answer)
}

/// Whether a stack status is one a deployment STOPS in.
fn is_terminal(stack_status: &str) -> bool {
    stack_status.ends_with("_COMPLETE") || stack_status.ends_with("_FAILED")
}

/// Poll `DescribeStacks` until the stack rests in a terminal status, and answer that body.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack_name: &str) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) = cloudformation(
            router,
            "DescribeStacks",
            &[("StackName".to_string(), stack_name.to_string())],
        )
        .await;
        if status == 200 && opt_element(&body, "StackStatus").is_some_and(|it| is_terminal(&it)) {
            return body;
        }
        if Instant::now() >= deadline {
            panic!(
                "case {case:?}: timed out waiting for the stack to rest in a terminal status; \
                 last saw HTTP {status} with {body}"
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The component configuration every row of this suite writes, in the TYPES a caller states
/// it in: a boolean, a whole number, a fractional number, a string, a null, and the same
/// kinds again inside a nested object and an array.
fn declared_configuration() -> Value {
    json!({
        "enabled": true,
        "maxTokens": 4096,
        "temperature": 0.5,
        "model": "a-model",
        "fallback": null,
        "limits": {"depth": 2, "strict": false},
        "stages": [1, true, "two"]
    })
}

/// The same configuration with every scalar leaf as its own textual spelling: what a
/// property whose schema types its values as strings carries to the service, and therefore
/// what a read of the deployed bundle reports. Written out here from the rule rather than
/// read off either crate.
fn as_text_leaves(value: &Value) -> Value {
    match value {
        Value::Object(members) => Value::Object(
            members
                .iter()
                .map(|(name, member)| (name.clone(), as_text_leaves(member)))
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.iter().map(as_text_leaves).collect()),
        Value::Bool(flag) => json!(flag.to_string()),
        Value::Number(number) => json!(number.to_string()),
        other => other.clone(),
    }
}

/// The `components` map a read of `bundle_id` reports.
async fn components_of(router: &MultiServiceRouter, case: &str, bundle_id: &str) -> Value {
    let (status, read) = agentcore(
        router,
        "GET",
        &format!("/configuration-bundles/{bundle_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetConfigurationBundle, got {status} ({read})"
    );
    read["components"].clone()
}

/// RULE (the control plane's own write): the configuration a `CreateConfigurationBundle`
/// was handed is the configuration every read of the bundle reports, leaf types included.
#[tokio::test]
async fn the_control_planes_own_create_stores_the_document_it_was_handed() {
    let router = build_router();
    let case = "a bundle created through the control plane";
    let declared = declared_configuration();
    let (status, created) = agentcore(
        &router,
        "POST",
        "/configuration-bundles/create",
        Some(json!({
            "bundleName": "typedComponentValues",
            "components": {"agent-runtime-config": {"configuration": declared.clone()}}
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected HTTP 201 from CreateConfigurationBundle, got {status} ({created})"
    );
    let bundle_id = created["bundleId"].as_str().unwrap_or_default().to_string();
    let version_id = created["versionId"].as_str().unwrap_or_default().to_string();
    assert!(
        !bundle_id.is_empty() && !version_id.is_empty(),
        "case {case:?}: expected a bundleId and a versionId, got {created}"
    );

    let components = components_of(&router, case, &bundle_id).await;
    assert_eq!(
        components,
        json!({"agent-runtime-config": {"configuration": declared.clone()}}),
        "case {case:?}: expected the document the create was handed, got {components}"
    );

    // The read of that version by its own id reports the same document, so no reader
    // re-types what the write stored.
    let (status, version) = agentcore(
        &router,
        "GET",
        &format!("/configuration-bundles/{bundle_id}/versions/{version_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetConfigurationBundleVersion, got {status} \
         ({version})"
    );
    assert_eq!(
        version["components"],
        json!({"agent-runtime-config": {"configuration": declared}}),
        "case {case:?}: expected the version read to report the same document, got {}",
        version["components"]
    );
}

/// RULE (the stack's write): the scalars a TEMPLATE states inside the bundle's `Components`
/// property reach the control plane as text, so the deployed bundle reads back with string
/// leaves — and the same document written through the control plane's own create keeps its
/// types, which is what makes the coercion the stack's and not the store's.
#[tokio::test]
async fn a_stack_declared_bundle_reads_back_with_text_leaves() {
    let router = build_router();
    let case = "a bundle declared by a stack";
    let stack_name = "agentcore-bundle-component-values";
    let declared = declared_configuration();
    let template = json!({
        "Resources": {"Bundle": {
            "Type": "AWS::BedrockAgentCore::ConfigurationBundle",
            "Properties": {
                "BundleName": "stackComponentValues",
                "Description": "deployed by a CloudFormation stack",
                "Components": {"agent-runtime-config": {"Configuration": declared.clone()}}
            }
        }},
        "Outputs": {"BundleId": {"Value": {"Fn::GetAtt": ["Bundle", "BundleId"]}}}
    })
    .to_string();
    let (status, body) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName".to_string(), stack_name.to_string()),
            ("TemplateBody".to_string(), template),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );

    let settled = settled_stack(&router, case, stack_name).await;
    assert_eq!(
        opt_element(&settled, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the stack to complete, got {settled}"
    );
    let bundle_id = outputs_of(&settled)
        .get("BundleId")
        .unwrap_or_else(|| panic!("case {case:?}: no BundleId output in {settled}"))
        .clone();

    let components = components_of(&router, case, &bundle_id).await;
    let expected = json!({
        "agent-runtime-config": {"configuration": as_text_leaves(&declared)}
    });
    assert_eq!(
        components, expected,
        "case {case:?}: expected the stack's marshalled document {expected}, got {components}"
    );

    // The same document through the control plane's own create, on the same emulator: the
    // text leaves above are the stack's doing, so this one keeps every type.
    let (status, created) = agentcore(
        &router,
        "POST",
        "/configuration-bundles/create",
        Some(json!({
            "bundleName": "besideTheStack",
            "components": {"agent-runtime-config": {"configuration": declared.clone()}}
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected HTTP 201 from the control plane's own create, got {status} \
         ({created})"
    );
    let beside = created["bundleId"].as_str().unwrap_or_default().to_string();
    let components = components_of(&router, case, &beside).await;
    assert_eq!(
        components,
        json!({"agent-runtime-config": {"configuration": declared}}),
        "case {case:?}: expected the control plane's own create to keep every leaf type, got \
         {components}"
    );
}
