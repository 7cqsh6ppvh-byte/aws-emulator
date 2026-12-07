// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation stack PUBLISHES for an `AWS::BedrockAgentCore::PolicyEngine`, read
//! back through the Amazon Bedrock AgentCore control plane that owns the engine.
//!
//! The rule under test: **the identity a resource type's `Ref` returns is the type's primary
//! identifier — for this type the engine's ARN, the value the owning service's own create and
//! reads publish as `policyEngineArn` — while the identifier that service MINTED is published
//! only through the `PolicyEngineId` attribute.** The two are different values and only the
//! first is an ARN (`PolicyEngineArn` is
//! `arn:…:bedrock-agentcore:…:policy-engine/<name>-<10 chars>` and `ResourceId` is
//! `<name>-<10 chars>`,
//! `smithy_query(query="shape",shape="PolicyEngineArn,ResourceId",model_path="services/service-com-amazonaws-bedrockagentcorecontrol-amazonbedrockagentcorecontrol/smithy-model/com-amazonaws-bedrockagentcorecontrol-amazonbedrockagentcorecontrol.json")`),
//! so a client that wires `{"Ref": "<PolicyEngine>"}` into a place that requires an ARN — an
//! IAM policy `Resource`, a cross-stack `Export`, a `ListTagsForResource` call — must receive
//! the ARN.
//!
//! Two crates have to agree for the rule to hold — CloudFormation publishes the outputs, the
//! AgentCore control plane reports what it minted — so the suite lives here: a crate-local
//! test can only ever see one side of it. What it asserts is the published values AGAINST the
//! owning service's own reads: `Ref` equals the `policyEngineArn` that `ListPolicyEngines`
//! reports for the declared name and the one `GetPolicyEngine` answers for the published id,
//! and that id is what `PolicyEngineId` carries.
//!
//! The rows differ along what the rule generalises over: the declared NAME (the shortest the
//! model admits, a longer mixed-case one, one carrying the `_` its pattern allows), and
//! whether the declaration carries a tag set at all — none of which the identity a stack
//! publishes depends on.
//!
//! Nothing here waits a fixed time for a stack: a deployment's transitions are clock-owed, so
//! the wait polls the condition until it holds or a generous deadline passes
//! ([`settled_stack`]).

use std::collections::BTreeMap;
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

fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

/// One `AWS_QUERY` call to CloudFormation.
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
        .header("authorization", authorization("cloudformation"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    (status, text)
}

/// One `restJson1` call to the AgentCore control plane.
async fn agentcore(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    payload: Vec<u8>,
) -> (u16, Value) {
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

/// Deploy a stack whose one resource is a policy engine named `engine_name`, publishing its
/// `Ref` and both of its attributes, and answer the three outputs.
async fn deployed_outputs(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    engine_name: &str,
    declared_tags: &[(&str, &str)],
) -> BTreeMap<String, String> {
    let mut properties = json!({"Name": engine_name});
    if !declared_tags.is_empty() {
        properties["Tags"] = declared_tags
            .iter()
            .map(|(key, value)| json!({"Key": key, "Value": value}))
            .collect();
    }
    let template = json!({
        "Resources": {"PolicyEngine": {
            "Type": "AWS::BedrockAgentCore::PolicyEngine",
            "Properties": properties
        }},
        "Outputs": {
            "PolicyEngineRef": {"Value": {"Ref": "PolicyEngine"}},
            "PolicyEngineId": {"Value": {"Fn::GetAtt": ["PolicyEngine", "PolicyEngineId"]}},
            "PolicyEngineArn": {"Value": {"Fn::GetAtt": ["PolicyEngine", "PolicyEngineArn"]}}
        }
    })
    .to_string();

    let (status, body) = cloudformation(
        router,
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

    let settled = settled_stack(router, case, stack_name).await;
    if opt_element(&settled, "StackStatus").as_deref() != Some("CREATE_COMPLETE") {
        let (_, events) = cloudformation(
            router,
            "DescribeStackEvents",
            &[("StackName".to_string(), stack_name.to_string())],
        )
        .await;
        panic!("case {case:?}: expected the stack to complete, got {settled} with {events}");
    }
    outputs_of(&settled)
}

/// The `policyEngineArn` the control plane reports for the engine named `engine_name`, read
/// through its own listing (paginated, so every page is walked).
async fn listed_engine_arn(
    router: &MultiServiceRouter,
    case: &str,
    engine_name: &str,
) -> Option<String> {
    let mut next_token: Option<String> = None;
    loop {
        let uri = match &next_token {
            Some(token) => format!("/policy-engines?nextToken={}", form_encode(token)),
            None => "/policy-engines".to_string(),
        };
        let (status, answer) = agentcore(router, "GET", &uri, Vec::new()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from ListPolicyEngines, got {status} with {answer}"
        );
        for engine in answer
            .get("policyEngines")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            if engine.get("name").and_then(Value::as_str) == Some(engine_name) {
                return engine
                    .get("policyEngineArn")
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
        }
        next_token = answer
            .get("nextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        next_token.as_ref()?;
    }
}

/// The `policyEngineArn` `GetPolicyEngine` answers for `policy_engine_id`.
async fn read_engine_arn(router: &MultiServiceRouter, case: &str, policy_engine_id: &str) -> String {
    let (status, answer) = agentcore(
        router,
        "GET",
        &format!("/policy-engines/{policy_engine_id}"),
        Vec::new(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetPolicyEngine for the id the stack published, \
         got {status} with {answer}"
    );
    answer
        .get("policyEngineArn")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// One row: the declared engine name and whether the declaration carries tags.
struct Row {
    case: &'static str,
    stack: &'static str,
    engine_name: &'static str,
    declared_tags: &'static [(&'static str, &'static str)],
}

/// RULE: `Ref` of an `AWS::BedrockAgentCore::PolicyEngine` is the engine's ARN — the value the
/// owning control plane reports as `policyEngineArn` — while `PolicyEngineId` carries the
/// identifier that service minted, which is a different value and not an ARN.
#[tokio::test]
async fn ref_of_a_policy_engine_is_the_arn_the_control_plane_reports() {
    let router = build_router();
    // The names span `PolicyEngineName`'s own pattern `^[A-Za-z][A-Za-z0-9_]*$` and its
    // 1..48 length: the shortest it admits, a mixed-case one, and one carrying the `_` the
    // pattern allows. None of them changes which value the type publishes as its identity.
    let rows = [
        Row {
            case: "the shortest name the model admits, no tags",
            stack: "ref-short",
            engine_name: "E",
            declared_tags: &[],
        },
        Row {
            case: "a mixed-case name with a declared tag set",
            stack: "ref-mixed",
            engine_name: "RefCheckEngine",
            declared_tags: &[("owner", "governance"), ("tier", "test")],
        },
        Row {
            case: "a name carrying the underscore the pattern allows",
            stack: "ref-underscore",
            engine_name: "Ref_check_engine",
            declared_tags: &[("owner", "governance")],
        },
    ];

    for row in rows {
        let case = row.case;
        let outputs =
            deployed_outputs(&router, case, row.stack, row.engine_name, row.declared_tags).await;
        let published_ref = outputs
            .get("PolicyEngineRef")
            .unwrap_or_else(|| panic!("case {case:?}: no PolicyEngineRef output in {outputs:?}"))
            .clone();
        let published_id = outputs
            .get("PolicyEngineId")
            .unwrap_or_else(|| panic!("case {case:?}: no PolicyEngineId output in {outputs:?}"))
            .clone();
        let published_arn = outputs
            .get("PolicyEngineArn")
            .unwrap_or_else(|| panic!("case {case:?}: no PolicyEngineArn output in {outputs:?}"))
            .clone();

        // The owning service's own listing is what the published identity is checked against.
        let listed = listed_engine_arn(&router, case, row.engine_name)
            .await
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: ListPolicyEngines reports no engine named \
                     {:?} after the stack completed",
                    row.engine_name
                )
            });
        assert_eq!(
            published_ref, listed,
            "case {case:?}: expected Ref to be the policyEngineArn ListPolicyEngines reports \
             ({listed}), got {published_ref}"
        );
        assert_eq!(
            published_arn, listed,
            "case {case:?}: expected the PolicyEngineArn attribute to be that same ARN \
             ({listed}), got {published_arn}"
        );

        // And the id is the other value: the one the engine's own read is addressed by.
        let read = read_engine_arn(&router, case, &published_id).await;
        assert_eq!(
            read, listed,
            "case {case:?}: expected GetPolicyEngine(policyEngineId = the PolicyEngineId output) \
             to answer that same ARN ({listed}), got {read}"
        );
        assert_ne!(
            published_id, published_ref,
            "case {case:?}: expected the id and the Ref to be different values, got {published_id} \
             for both"
        );
        assert!(
            !published_id.starts_with("arn:"),
            "case {case:?}: expected PolicyEngineId to carry the minted identifier rather than an \
             ARN, got {published_id}"
        );
        assert_eq!(
            published_arn.rsplit('/').next().unwrap_or_default(),
            published_id,
            "case {case:?}: expected the ARN's last path segment to be the published id \
             ({published_id}), got {published_arn}"
        );
        assert!(
            published_id.starts_with(&format!("{}-", row.engine_name)),
            "case {case:?}: expected the minted id to carry the declared name as its stem, got \
             {published_id}"
        );
    }
}
