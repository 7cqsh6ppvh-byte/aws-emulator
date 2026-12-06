// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that reports `CREATE_COMPLETE` has really created the rest of the
//! `AWS::BedrockAgentCore::*` ESTATE its template declares — in the Amazon Bedrock AgentCore
//! control plane that owns it.
//!
//! The rule under test: **every resource type AWS CloudFormation publishes is one template
//! validation accepts, and a stack creates each declared resource by calling the OWNING
//! service's own create API — so the identifier the stack publishes for a resource resolves
//! in that service.** An AgentCore resource is addressed by the identifier that control plane
//! MINTED for it (or, for a resource whose every call binds the resource it lives under, by
//! the PAIR of the two), so the id a deployed stack publishes has to be one that service's
//! own read resolves rather than a `ResourceNotFoundException` for a resource the stack just
//! reported as created. Two crates have to agree for that to hold (CloudFormation makes the
//! call, the AgentCore control plane serves it), so the suite lives here: a crate-local test
//! can only ever see one side of it.
//!
//! The sibling suite `cloudformation_provisions_agentcore_resources.rs` pins the same rule
//! for the agent runtime, the memory, the gateway and one of its targets; this one pins it for
//! the rest of that estate.
//!
//! The rows differ along what the rule generalises over: the resource FAMILY, whether the
//! create is bound to a collection URI or to one of its own, whether the identity is the one
//! the control plane minted, the ARN it minted, the NAME the declaration states or the ARN of
//! the resource a document is attached to, whether the resource is a top-level one or a CHILD
//! that can only be created once its parent is ready, and whether a declared property is a
//! document whose own KEYS are data rather than member names.
//!
//! Nothing here waits a fixed time for a stack: a deployment's own transition and the control
//! plane's are both clock-owed, so every wait polls the condition it is waiting for until it
//! holds or a generous deadline passes ([`settled_stack`], [`poll_until`]).

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery percent-encoder and the XML readers every awsQuery suite in this crate
// shares, written once in `all/query_wire.rs` so no suite re-derives the encoding or the
// reading its assertions depend on.
use crate::query_wire::{form_encode, opt_element, outputs_of};

/// The region every request here is signed for, and so the region the stack and its AgentCore
/// resources belong to.
const REGION: &str = "us-east-1";

/// How long a clock-owed transition is waited for before the wait is a failure: generously
/// more than the spans the stack and the control plane owe, so a loaded host still reaches
/// the condition.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How often a wait looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The signing name the AgentCore control plane shares with the AgentCore data plane
/// (`sigv4Name: bedrock-agentcore`): the route decides which of the two serves a request.
const AGENTCORE: &str = "bedrock-agentcore";

/// The service principal an execution role this control plane assumes has to admit.
const AGENTCORE_PRINCIPAL: &str = "bedrock-agentcore.amazonaws.com";

/// The container image an agent runtime's artifact names.
const CONTAINER_URI: &str = "public.ecr.aws/stack-deployed/estate-agent:1";

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly
/// as `core/router/src/lib.rs` mounts them: CloudFormation, the AgentCore control plane the
/// stack calls, and IAM — because the control plane resolves an agent runtime's execution
/// role against this account's IAM before it stores the runtime.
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
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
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

/// Call one AgentCore control-plane operation over its own restJson1 wire, on the method and
/// URI its `@http` binding names, under the signing name both AgentCore planes share.
async fn agentcore(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|document| document.to_string()).unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header(
            "host",
            format!("bedrock-agentcore-control.{REGION}.amazonaws.com"),
        )
        .header("content-type", "application/json")
        .header("authorization", authorization(AGENTCORE))
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answer: Value =
        serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answer)
}

/// The error code an AgentCore refusal carries, read off the `__type` its restJson1 error
/// document names the shape in.
fn error_code(answer: &Value) -> Option<&str> {
    answer["__type"].as_str()?.rsplit('#').next()
}

/// Look again until `condition` holds or [`SETTLE_DEADLINE`] passes, panicking with `case`
/// and whatever the last look saw.
///
/// Every wait in this suite goes through here: what is being waited for is a CONDITION the
/// clock makes true, never an elapsed time, so nothing in this file sleeps for a span and
/// then asserts.
async fn poll_until<F, Fut>(case: &str, waiting_for: &str, mut look: F) -> String
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = (bool, String)>,
{
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (held, seen) = look().await;
        if held {
            return seen;
        }
        if Instant::now() >= deadline {
            panic!("case {case:?}: timed out waiting for {waiting_for}; last saw {seen}");
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Whether a stack status is one a deployment STOPS in, rather than one it is passing
/// through: CloudFormation's own statuses end in `_IN_PROGRESS` while work is outstanding.
fn is_terminal(stack_status: &str) -> bool {
    stack_status.ends_with("_COMPLETE") || stack_status.ends_with("_FAILED")
}

/// Poll `DescribeStacks` until the stack rests in a terminal status, and answer that body.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack_name: &str) -> String {
    poll_until(case, "the stack to rest in a terminal status", || async {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_name)]).await;
        if status != 200 {
            return (false, format!("HTTP {status} from DescribeStacks: {body}"));
        }
        let settled = opt_element(&body, "StackStatus").is_some_and(|it| is_terminal(&it));
        (settled, body)
    })
    .await
}

/// Create a stack, acknowledging the IAM resources a template may declare, then wait for it
/// to settle and answer the `DescribeStacks` body.
async fn create_and_settle(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack_name),
            ("TemplateBody", template),
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    settled_stack(router, case, stack_name).await
}

/// Create a stack and assert it completed, answering the `DescribeStacks` body. The events
/// are quoted on failure, because what a failed resource reports is what says why.
async fn completed_stack(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    let body = create_and_settle(router, case, stack_name, template).await;
    if opt_element(&body, "StackStatus").as_deref() != Some("CREATE_COMPLETE") {
        let (_, events) =
            cloudformation(router, "DescribeStackEvents", &[("StackName", stack_name)]).await;
        panic!("case {case:?}: expected the stack to complete, got {body} with events {events}");
    }
    body
}

/// One output the stack must report, as the text it carries.
fn published(case: &str, body: &str, key: &str) -> String {
    outputs_of(body)
        .get(key)
        .unwrap_or_else(|| panic!("case {case:?}: no {key} output in {body}"))
        .clone()
}

/// The IAM role an agent runtime's declaration names, as the resources a template declares.
fn agent_role(role_name: &str) -> Value {
    json!({
        "Type": "AWS::IAM::Role",
        "Properties": {
            "RoleName": role_name,
            "AssumeRolePolicyDocument": {
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Principal": { "Service": AGENTCORE_PRINCIPAL },
                    "Action": "sts:AssumeRole"
                }]
            }
        }
    })
}

/// A template whose one resource is `logical` and whose `Outputs` publish its `Ref` and each
/// attribute in `attributes`, so one row's assertions read every value its type publishes.
fn one_resource_template(
    logical: &str,
    resource_type: &str,
    properties: Value,
    attributes: &[&str],
) -> String {
    let mut outputs = json!({"Ref": {"Value": {"Ref": logical}}});
    for attribute in attributes {
        outputs[*attribute] = json!({"Value": {"Fn::GetAtt": [logical, attribute]}});
    }
    json!({
        "Resources": {logical: {"Type": resource_type, "Properties": properties}},
        "Outputs": outputs
    })
    .to_string()
}

/// A `Source` carrying one inline example with the fields the AgentCore evaluation schemas
/// require of one: the scenario it belongs to and the turn's input.
fn inline_examples() -> Value {
    json!({
        "InlineExamples": {
            "Examples": [{
                "scenario_id": "scenario-one",
                "input": "the first turn",
                "expected": {"score": 1}
            }]
        }
    })
}

/// An LLM-as-a-Judge configuration, the `EvaluatorConfig` member that carries instructions
/// and a rating scale; the instructions name a placeholder every `EvaluatorLevel` allows.
fn llm_as_a_judge() -> Value {
    json!({
        "LlmAsAJudge": {
            "Instructions": "Rate the agent's answer given {context}.",
            "RatingScale": {"Numerical": [
                {"Definition": "the answer is wrong", "Value": 1.5, "Label": "poor"},
                {"Definition": "the answer is right", "Value": 3.5, "Label": "good"}
            ]},
            "ModelConfig": {"BedrockEvaluatorModelConfig": {
                "ModelId": "anthropic.claude-3-sonnet",
                "InferenceConfig": {"MaxTokens": 512, "Temperature": 0.5, "TopP": 0.25}
            }}
        }
    })
}

/// One row of the top-level table: a type, the resource it declares, and how a client reads
/// the resource back out of the control plane by what the stack published.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    resource_type: &'static str,
    properties: Value,
    /// The attributes the type publishes, which the template's `Outputs` read.
    attributes: &'static [&'static str],
    /// The output whose value this type's `Ref` must equal — the type's primary identifier.
    ref_output: &'static str,
    /// The output whose value addresses the resource in the control plane.
    address_output: &'static str,
    /// The read's URI, given that address.
    read_uri: fn(&str) -> String,
    /// `(output, member)` pairs: what the stack published, and the member the control plane's
    /// own read reports the same value under.
    reported: &'static [(&'static str, &'static str)],
}

/// The rows: one per top-level type of this estate, differing in the family, in whether the
/// create is bound to a collection URI or to one of its own, in whether the identity is the
/// identifier or the ARN the control plane minted, and in whether a declared property is a
/// document whose own keys are data.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a dataset, whose create is bound to the collection and answers the ARN it \
                   minted around the id",
            stack_name: "agentcore-estate-dataset",
            resource_type: "AWS::BedrockAgentCore::Dataset",
            properties: json!({
                "DatasetName": "stackDatasetOne",
                "Description": "deployed by a CloudFormation stack",
                "SchemaType": "AGENTCORE_EVALUATION_PREDEFINED_V1",
                "Source": inline_examples()
            }),
            attributes: &["DatasetArn", "DatasetId"],
            ref_output: "DatasetArn",
            address_output: "DatasetId",
            read_uri: |id| format!("/datasets/{id}"),
            reported: &[("DatasetId", "datasetId"), ("DatasetArn", "datasetArn")],
        },
        Row {
            case: "an evaluator, whose create is bound to a URI of its own",
            stack_name: "agentcore-estate-evaluator",
            resource_type: "AWS::BedrockAgentCore::Evaluator",
            properties: json!({
                "EvaluatorName": "stackEvaluatorOne",
                "Description": "deployed by a CloudFormation stack",
                "Level": "SESSION",
                "EvaluatorConfig": llm_as_a_judge()
            }),
            attributes: &["EvaluatorArn", "EvaluatorId"],
            ref_output: "EvaluatorArn",
            address_output: "EvaluatorId",
            read_uri: |id| format!("/evaluators/{id}"),
            reported: &[
                ("EvaluatorId", "evaluatorId"),
                ("EvaluatorArn", "evaluatorArn"),
            ],
        },
        Row {
            case: "a browser profile, which its create answers already ready",
            stack_name: "agentcore-estate-browser-profile",
            resource_type: "AWS::BedrockAgentCore::BrowserProfile",
            properties: json!({
                "Name": "stackBrowserProfile",
                "Description": "deployed by a CloudFormation stack"
            }),
            attributes: &["ProfileArn", "ProfileId"],
            ref_output: "ProfileArn",
            address_output: "ProfileId",
            read_uri: |id| format!("/browser-profiles/{id}"),
            reported: &[("ProfileId", "profileId"), ("ProfileArn", "profileArn")],
        },
        Row {
            case: "a configuration bundle, whose components map is keyed by component \
                   identifier and whose Ref is the ARN the control plane minted",
            stack_name: "agentcore-estate-bundle",
            resource_type: "AWS::BedrockAgentCore::ConfigurationBundle",
            properties: json!({
                "BundleName": "stackBundleOne",
                "Description": "deployed by a CloudFormation stack",
                // The KEYS of this map are component identifiers the caller chose, not member
                // names, so they travel to the create exactly as the template spells them —
                // which an upper-case initial is what proves.
                "Components": {"AgentModel": {"Configuration": {"model": "a-model"}}}
            }),
            attributes: &["BundleArn", "BundleId", "VersionId"],
            ref_output: "BundleArn",
            address_output: "BundleId",
            read_uri: |id| format!("/configuration-bundles/{id}"),
            reported: &[
                ("BundleId", "bundleId"),
                ("BundleArn", "bundleArn"),
                ("VersionId", "versionId"),
            ],
        },
        Row {
            case: "a policy engine, the parent the policies of a stack are evaluated by, whose \
                   Ref is the ARN the control plane minted",
            stack_name: "agentcore-estate-policy-engine",
            resource_type: "AWS::BedrockAgentCore::PolicyEngine",
            properties: json!({
                "Name": "StackPolicyEngine",
                "Description": "deployed by a CloudFormation stack"
            }),
            attributes: &["PolicyEngineArn", "PolicyEngineId"],
            ref_output: "PolicyEngineArn",
            address_output: "PolicyEngineId",
            read_uri: |id| format!("/policy-engines/{id}"),
            reported: &[
                ("PolicyEngineId", "policyEngineId"),
                ("PolicyEngineArn", "policyEngineArn"),
            ],
        },
    ]
}

#[tokio::test]
async fn every_declared_estate_resource_resolves_through_the_control_plane() {
    for row in rows() {
        let router = build_router();
        let case = row.case;
        let template = one_resource_template(
            "Declared",
            row.resource_type,
            row.properties.clone(),
            row.attributes,
        );
        let body = completed_stack(&router, case, row.stack_name, &template).await;

        let identity = published(case, &body, row.ref_output);
        assert_eq!(
            published(case, &body, "Ref"),
            identity,
            "case {case:?}: expected `Ref` to answer the type's primary identifier \
             ({identity:?}), got {body}"
        );

        let address = published(case, &body, row.address_output);
        let (status, reported) = agentcore(&router, "GET", &(row.read_uri)(&address), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the control plane to hold the resource the stack \
             published ({address:?}), got {status} with {reported}"
        );
        for (output, member) in row.reported {
            assert_eq!(
                reported[*member].as_str(),
                Some(published(case, &body, output).as_str()),
                "case {case:?}: expected the published {output} to be the value the control \
                 plane reports under {member}, got {reported}"
            );
        }
    }
}

#[tokio::test]
async fn a_gateways_declared_children_are_created_on_the_gateway_the_template_names() {
    let router = build_router();
    let case = "a gateway, a rate limit, a rule and a resource policy in one template";
    let stack_name = "agentcore-estate-gateway-children";
    let template = json!({
        "Resources": {
            "Gateway": {
                "Type": "AWS::BedrockAgentCore::Gateway",
                "Properties": {
                    "Name": "Estate-Gateway-One",
                    "RoleArn": "arn:aws:iam::123456789012:role/GatewayRole",
                    "AuthorizerType": "NONE"
                }
            },
            "RateLimit": {
                "Type": "AWS::BedrockAgentCore::GatewayRateLimit",
                "Properties": {
                    "GatewayIdentifier": {"Ref": "Gateway"},
                    "RateLimitId": "estate-rate-limit",
                    "Description": "deployed by a CloudFormation stack",
                    "DimensionKeys": ["targetName"],
                    "Entries": [{
                        "Dimensions": {"targetName": "orders"},
                        "Requests": [{"Rate": 5.0, "Period": "second"}]
                    }]
                }
            },
            "Rule": {
                "Type": "AWS::BedrockAgentCore::GatewayRule",
                "Properties": {
                    "GatewayIdentifier": {"Ref": "Gateway"},
                    "Priority": 10,
                    "Description": "deployed by a CloudFormation stack",
                    "Actions": [
                        {"RouteToTarget": {"StaticRoute": {"TargetName": "orders"}}}
                    ]
                }
            },
            "Access": {
                "Type": "AWS::BedrockAgentCore::ResourcePolicy",
                "Properties": {
                    "ResourceArn": {"Fn::GetAtt": ["Gateway", "GatewayArn"]},
                    "Policy": {"Fn::Sub": [
                        "{\"Version\":\"2012-10-17\",\"Statement\":[{\"Sid\":\"StackAccess\",\
                         \"Effect\":\"Allow\",\"Principal\":{\"AWS\":\"arn:aws:iam::${Account}:root\"},\
                         \"Action\":\"bedrock-agentcore:InvokeGateway\",\"Resource\":\"${Target}\"}]}",
                        {"Account": {"Ref": "AWS::AccountId"}, "Target": {"Fn::GetAtt": ["Gateway", "GatewayArn"]}}
                    ]}
                }
            }
        },
        "Outputs": {
            "GatewayId": {"Value": {"Fn::GetAtt": ["Gateway", "GatewayId"]}},
            "GatewayArn": {"Value": {"Fn::GetAtt": ["Gateway", "GatewayArn"]}},
            "RateLimitId": {"Value": {"Fn::GetAtt": ["RateLimit", "RateLimitId"]}},
            "RateLimitRef": {"Value": {"Ref": "RateLimit"}},
            "RuleId": {"Value": {"Fn::GetAtt": ["Rule", "RuleId"]}},
            "RuleGatewayArn": {"Value": {"Fn::GetAtt": ["Rule", "GatewayArn"]}},
            "RuleRef": {"Value": {"Ref": "Rule"}},
            "AccessRef": {"Value": {"Ref": "Access"}}
        }
    })
    .to_string();

    let body = completed_stack(&router, case, stack_name, &template).await;
    let gateway_id = published(case, &body, "GatewayId");
    let gateway_arn = published(case, &body, "GatewayArn");
    let rate_limit_id = published(case, &body, "RateLimitId");
    let rule_id = published(case, &body, "RuleId");

    // A child's primary identifier is the PAIR every call on one binds: the gateway holding
    // it and its own identifier.
    assert_eq!(
        published(case, &body, "RateLimitRef"),
        format!("{gateway_id}|{rate_limit_id}"),
        "case {case:?}: expected a rate limit's `Ref` to answer the gateway and its own id, \
         got {body}"
    );
    assert_eq!(
        published(case, &body, "RuleRef"),
        format!("{gateway_id}|{rule_id}"),
        "case {case:?}: expected a rule's `Ref` to answer the gateway and its own id, got \
         {body}"
    );
    // A document attached to another resource is identified by that resource's ARN.
    assert_eq!(
        published(case, &body, "AccessRef"),
        gateway_arn,
        "case {case:?}: expected a resource policy's `Ref` to answer the ARN it is attached \
         to, got {body}"
    );
    assert_eq!(
        published(case, &body, "RuleGatewayArn"),
        gateway_arn,
        "case {case:?}: expected the rule to publish the ARN of the gateway it governs, got \
         {body}"
    );

    // And every one of them resolves in the control plane that owns it.
    let (status, reported) = agentcore(
        &router,
        "GET",
        &format!("/gateways/{gateway_id}/rate-limits/{rate_limit_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the control plane to hold the rate limit the stack \
         published, got {status} with {reported}"
    );
    assert_eq!(
        reported["dimensionKeys"],
        json!(["targetName"]),
        "case {case:?}: expected the declared dimension keys to reach the create, got \
         {reported}"
    );
    assert_eq!(
        reported["status"].as_str(),
        Some("ACTIVE"),
        "case {case:?}: expected a completed stack to have waited for the rate limit, got \
         {reported}"
    );

    let (status, reported) = agentcore(
        &router,
        "GET",
        &format!("/gateways/{gateway_id}/rules/{rule_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the control plane to hold the rule the stack published, got \
         {status} with {reported}"
    );
    assert_eq!(
        reported["priority"],
        json!(10),
        "case {case:?}: expected the declared priority to reach the create, got {reported}"
    );

    let (status, reported) = agentcore(
        &router,
        "GET",
        &format!("/resourcepolicy/{}", urlencoded(&gateway_arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the control plane to hold the resource policy the stack \
         published, got {status} with {reported}"
    );
    assert!(
        reported["policy"]
            .as_str()
            .is_some_and(|policy| policy.contains("StackAccess")),
        "case {case:?}: expected the declared document to be the one stored, got {reported}"
    );
}

#[tokio::test]
async fn a_policy_is_created_on_the_engine_the_template_names() {
    let router = build_router();
    let case = "a policy engine and one of its policies in one template";
    let stack_name = "agentcore-estate-policy";
    let template = json!({
        "Resources": {
            "Engine": {
                "Type": "AWS::BedrockAgentCore::PolicyEngine",
                "Properties": {"Name": "EstatePolicyEngine"}
            },
            "Policy": {
                "Type": "AWS::BedrockAgentCore::Policy",
                "Properties": {
                    "PolicyEngineId": {"Ref": "Engine"},
                    "Name": "EstatePolicy",
                    "Definition": {"Cedar": {
                        "Statement": "permit(principal, action == Action::\"invokeTool\", \
                                      resource is AgentCore::Gateway);"
                    }}
                }
            }
        },
        "Outputs": {
            // The engine's own `Ref` is its ARN, so the id every call of that control plane on
            // an engine binds is read off the type's own attribute.
            "EngineId": {"Value": {"Fn::GetAtt": ["Engine", "PolicyEngineId"]}},
            "EngineRef": {"Value": {"Ref": "Engine"}},
            "PolicyId": {"Value": {"Fn::GetAtt": ["Policy", "PolicyId"]}},
            "PolicyArn": {"Value": {"Fn::GetAtt": ["Policy", "PolicyArn"]}},
            "PolicyRef": {"Value": {"Ref": "Policy"}}
        }
    })
    .to_string();

    let body = completed_stack(&router, case, stack_name, &template).await;
    let engine_id = published(case, &body, "EngineId");
    let policy_id = published(case, &body, "PolicyId");
    // The declaration named its engine with a `Ref`, which answers the engine's ARN: a policy is
    // created on the engine that ARN names, and the identity it is addressed by is the ARN the
    // control plane minted for it, which nests it under that engine.
    assert_eq!(
        published(case, &body, "EngineRef"),
        format!(
            "arn:aws:bedrock-agentcore:{REGION}:{}:policy-engine/{engine_id}",
            ::engine::emulator_account_id()
        ),
        "case {case:?}: expected an engine's `Ref` to answer its ARN, got {body}"
    );
    assert_eq!(
        published(case, &body, "PolicyRef"),
        published(case, &body, "PolicyArn"),
        "case {case:?}: expected a policy's `Ref` to answer the ARN the control plane minted \
         for it, which nests it under its engine, got {body}"
    );

    let (status, reported) = agentcore(
        &router,
        "GET",
        &format!("/policy-engines/{engine_id}/policies/{policy_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the control plane to hold the policy the stack published, \
         got {status} with {reported}"
    );
    assert_eq!(
        reported["policyArn"].as_str(),
        Some(published(case, &body, "PolicyArn").as_str()),
        "case {case:?}: expected the published ARN to be the one the control plane minted, \
         got {reported}"
    );
    assert_eq!(
        reported["status"].as_str(),
        Some("ACTIVE"),
        "case {case:?}: expected a completed stack to have waited for the policy, got \
         {reported}"
    );
}

#[tokio::test]
async fn an_endpoint_is_created_on_the_runtime_the_template_names() {
    let router = build_router();
    let case = "an agent runtime and one of its endpoints in one template";
    let stack_name = "agentcore-estate-runtime-endpoint";
    let template = json!({
        "Resources": {
            "AgentRole": agent_role("estate-runtime-role"),
            "Runtime": {
                "Type": "AWS::BedrockAgentCore::Runtime",
                "Properties": {
                    "AgentRuntimeName": "estateRuntimeOne",
                    "RoleArn": {"Fn::GetAtt": ["AgentRole", "Arn"]},
                    "AgentRuntimeArtifact": {
                        "ContainerConfiguration": {"ContainerUri": CONTAINER_URI}
                    },
                    "NetworkConfiguration": {"NetworkMode": "PUBLIC"}
                }
            },
            "Endpoint": {
                "Type": "AWS::BedrockAgentCore::RuntimeEndpoint",
                "Properties": {
                    "AgentRuntimeId": {"Ref": "Runtime"},
                    "Name": "estateEndpoint",
                    "Description": "deployed by a CloudFormation stack"
                }
            }
        },
        "Outputs": {
            "RuntimeId": {"Value": {"Ref": "Runtime"}},
            "EndpointRef": {"Value": {"Ref": "Endpoint"}},
            "EndpointArn": {"Value": {"Fn::GetAtt": ["Endpoint", "AgentRuntimeEndpointArn"]}},
            "RuntimeArn": {"Value": {"Fn::GetAtt": ["Endpoint", "AgentRuntimeArn"]}},
            "TargetVersion": {"Value": {"Fn::GetAtt": ["Endpoint", "TargetVersion"]}}
        }
    })
    .to_string();

    let body = completed_stack(&router, case, stack_name, &template).await;
    let runtime_id = published(case, &body, "RuntimeId");
    assert_eq!(
        published(case, &body, "EndpointRef"),
        published(case, &body, "EndpointArn"),
        "case {case:?}: expected an endpoint's `Ref` to answer the ARN the control plane \
         minted for it, which nests it under its runtime, got {body}"
    );
    assert_eq!(
        published(case, &body, "TargetVersion"),
        "1",
        "case {case:?}: expected the endpoint of a runtime the stack just declared to point \
         at that runtime's first version, got {body}"
    );

    let (status, reported) = agentcore(
        &router,
        "GET",
        &format!("/runtimes/{runtime_id}/runtime-endpoints/estateEndpoint/"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the control plane to hold the endpoint the stack published, \
         got {status} with {reported}"
    );
    assert_eq!(
        reported["agentRuntimeEndpointArn"].as_str(),
        Some(published(case, &body, "EndpointArn").as_str()),
        "case {case:?}: expected the published ARN to be the one the control plane minted, \
         got {reported}"
    );
    assert_eq!(
        reported["agentRuntimeArn"].as_str(),
        Some(published(case, &body, "RuntimeArn").as_str()),
        "case {case:?}: expected the endpoint to publish the ARN of the runtime it serves, \
         got {reported}"
    );
    assert_eq!(
        reported["status"].as_str(),
        Some("READY"),
        "case {case:?}: expected a completed stack to have waited for the endpoint, got \
         {reported}"
    );
}

#[tokio::test]
async fn deleting_the_stack_deletes_the_estate_it_created() {
    let router = build_router();
    let case = "a dataset and a policy engine deleted with their stack";
    let stack_name = "agentcore-estate-deleted";
    let template = json!({
        "Resources": {
            "Dataset": {
                "Type": "AWS::BedrockAgentCore::Dataset",
                "Properties": {
                    "DatasetName": "deletedDataset",
                    "SchemaType": "AGENTCORE_EVALUATION_PREDEFINED_V1",
                    "Source": inline_examples()
                }
            },
            "Engine": {
                "Type": "AWS::BedrockAgentCore::PolicyEngine",
                "Properties": {"Name": "DeletedPolicyEngine"}
            }
        },
        "Outputs": {
            // The dataset's own `Ref` is its ARN, so the id the control plane's read binds is
            // read off the type's own attribute, exactly as the engine's is.
            "DatasetId": {"Value": {"Fn::GetAtt": ["Dataset", "DatasetId"]}},
            // The engine's own `Ref` is its ARN, so the id the control plane's read binds is
            // read off the type's own attribute.
            "EngineId": {"Value": {"Fn::GetAtt": ["Engine", "PolicyEngineId"]}}
        }
    })
    .to_string();

    let body = completed_stack(&router, case, stack_name, &template).await;
    let dataset_id = published(case, &body, "DatasetId");
    let engine_id = published(case, &body, "EngineId");

    let (status, _) = cloudformation(&router, "DeleteStack", &[("StackName", stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status}"
    );
    poll_until(case, "the control plane to let the dataset go", || async {
        let (status, answer) =
            agentcore(&router, "GET", &format!("/datasets/{dataset_id}"), None).await;
        (status == 404, format!("HTTP {status} with {answer}"))
    })
    .await;
    let (_, answer) = agentcore(&router, "GET", &format!("/datasets/{dataset_id}"), None).await;
    assert_eq!(
        error_code(&answer),
        Some("ResourceNotFoundException"),
        "case {case:?}: expected ResourceNotFoundException for the deleted dataset, got \
         {answer}"
    );
    poll_until(case, "the control plane to let the policy engine go", || async {
        let (status, answer) =
            agentcore(&router, "GET", &format!("/policy-engines/{engine_id}"), None).await;
        (status == 404, format!("HTTP {status} with {answer}"))
    })
    .await;
}

#[tokio::test]
async fn a_declaration_the_control_plane_refuses_fails_the_stack() {
    let router = build_router();
    let case = "a dataset example missing a field the declared schema requires";
    let stack_name = "agentcore-estate-refused";
    // Every example of an AgentCore evaluation dataset carries the scenario it belongs to and
    // the turn's input, so the control plane refuses this one — which is what the stack must
    // report rather than completing with an id nothing created.
    let template = json!({
        "Resources": {
            "Dataset": {
                "Type": "AWS::BedrockAgentCore::Dataset",
                "Properties": {
                    "DatasetName": "refusedDataset",
                    "SchemaType": "AGENTCORE_EVALUATION_PREDEFINED_V1",
                    "Source": {"InlineExamples": {"Examples": [{"expected": {"score": 1}}]}}
                }
            }
        },
        "Outputs": {"DatasetId": {"Value": {"Ref": "Dataset"}}}
    })
    .to_string();

    let body = create_and_settle(&router, case, stack_name, &template).await;
    assert_eq!(
        opt_element(&body, "StackStatus").as_deref(),
        Some("ROLLBACK_COMPLETE"),
        "case {case:?}: expected the failed create to be rolled back rather than publish an \
         id the control plane never created, got {body}"
    );
    assert!(
        outputs_of(&body).is_empty(),
        "case {case:?}: expected no output for a resource nothing created, got {body}"
    );

    // And the control plane holds no dataset at all: nothing was created.
    let (status, listed) = agentcore(
        &router,
        "POST",
        "/datasets/list",
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ListDatasets to answer, got {status} with {listed}"
    );
    let count = listed["datasets"].as_array().map(Vec::len).unwrap_or_default();
    assert_eq!(
        count, 0,
        "case {case:?}: expected the control plane to hold no dataset, got {listed}"
    );
}

/// One value as a single URI path segment: everything outside RFC 3986's unreserved set
/// escaped, which is what a non-greedy `@httpLabel` carrying an ARN is sent as.
fn urlencoded(value: &str) -> String {
    form_encode(value)
}
