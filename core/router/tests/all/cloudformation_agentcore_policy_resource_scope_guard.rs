// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack whose `AWS::BedrockAgentCore::Policy` the Amazon Bedrock AgentCore
//! control plane REFUSES is rolled back, with the control plane's own refusal quoted as the
//! failed resource's reason.
//!
//! The rule under test: **a declared resource is created by the OWNING service's own create
//! API, so a declaration that service refuses fails the resource, is reported with that
//! service's own sentence in the provider envelope, and rolls the stack back — leaving
//! nothing of the estate behind.** A policy of that control plane whose Cedar statement
//! leaves the RESOURCE position of its scope unconstrained is such a declaration: the bare
//! variable matches every entity there is, so the statement decides about every resource the
//! engine evaluates and the create is refused `ValidationException` (HTTP 400). Two crates
//! have to agree for the rule to hold (CloudFormation makes the call, the AgentCore control
//! plane refuses it), so the suite lives here: a crate-local test can only ever see one side
//! of it.
//!
//! The rows differ along what the rule generalises over: which Cedar constraint form the
//! declared statement's resource position takes — the bare variable in two shapes, against
//! the forms that name a resource or restrict the position to a resource type — and so
//! whether the same template deploys or rolls back.
//!
//! Nothing here waits a fixed time for a stack: a deployment's own transitions and the
//! control plane's are both clock-owed, so every wait polls the condition it is waiting for
//! until it holds or a generous deadline passes ([`settled_stack`], [`poll_until`]).

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{elements, form_encode, members_of, opt_element, outputs_of};

/// The region every request here is signed for.
const REGION: &str = "us-east-1";

/// How long a clock-owed transition is waited for before the wait is a failure: generously
/// more than the spans the stack and the control plane owe, so a loaded host still reaches
/// the condition.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How often a wait looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The signing name both AgentCore planes share (`sigv4Name: bedrock-agentcore`).
const AGENTCORE: &str = "bedrock-agentcore";

/// The sentence that control plane refuses an unconstrained resource with — its own wording,
/// which CloudFormation does not restate but QUOTES in the failed resource's reason.
const WILDCARD_RESOURCE_MESSAGE: &str = "When parsing the policy statement, a wildcard \
     resource was detected. To avoid unexpected behavior changes, please constrain the \
     resource either to a specific AgentCore::Gateway resource or to the AgentCore::Gateway \
     resource type.";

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

/// Call one AgentCore control-plane operation over its own restJson1 wire.
async fn agentcore(router: &MultiServiceRouter, method: &str, uri: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header(
            "host",
            format!("bedrock-agentcore-control.{REGION}.amazonaws.com"),
        )
        .header("authorization", authorization(AGENTCORE))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answer: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answer)
}

/// Look again until `condition` holds or [`SETTLE_DEADLINE`] passes.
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

/// Whether a stack status is one a deployment STOPS in.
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

/// Create a stack and wait for it to settle, answering the `DescribeStacks` body.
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

/// A template declaring a policy engine and one policy of it whose Cedar statement is
/// `statement`, publishing the engine's id and the policy's.
fn template(statement: &str) -> String {
    json!({
        "Resources": {
            "Engine": {
                "Type": "AWS::BedrockAgentCore::PolicyEngine",
                "Properties": {"Name": "GuardedPolicyEngine"}
            },
            "Policy": {
                "Type": "AWS::BedrockAgentCore::Policy",
                "Properties": {
                    "PolicyEngineId": {"Ref": "Engine"},
                    "Name": "GuardedPolicy",
                    "Definition": {"Cedar": {"Statement": statement}}
                }
            }
        },
        "Outputs": {
            // The engine's own `Ref` is its ARN, so the id every call of that control plane on
            // an engine binds is read off the type's own attribute.
            "EngineId": {"Value": {"Fn::GetAtt": ["Engine", "PolicyEngineId"]}},
            "PolicyId": {"Value": {"Fn::GetAtt": ["Policy", "PolicyId"]}}
        }
    })
    .to_string()
}

/// One row: the declared statement, and whether the template deploys.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    statement: &'static str,
    deploys: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "every scope position unconstrained",
            stack_name: "agentcore-policy-wildcard-bare",
            statement: "permit(principal, action, resource);",
            deploys: false,
        },
        Row {
            case: "a constrained action with the resource left unconstrained",
            stack_name: "agentcore-policy-wildcard-action",
            statement: "forbid(principal, action == Action::\"invokeTool\", resource);",
            deploys: false,
        },
        Row {
            case: "the resource position restricted to a resource type",
            stack_name: "agentcore-policy-resource-type",
            statement: "permit(principal, action, resource is AgentCore::Gateway);",
            deploys: true,
        },
        Row {
            case: "a resource named by equality",
            stack_name: "agentcore-policy-resource-named",
            statement: "permit(principal, action, resource == AgentCore::Gateway::\"gw-1\");",
            deploys: true,
        },
    ]
}

#[tokio::test]
async fn a_policy_whose_resource_is_unconstrained_rolls_the_stack_back() {
    for row in rows() {
        let router = build_router();
        let case = row.case;
        let body = create_and_settle(&router, case, row.stack_name, &template(row.statement)).await;
        let (_, events) = cloudformation(
            &router,
            "DescribeStackEvents",
            &[("StackName", row.stack_name)],
        )
        .await;

        if row.deploys {
            assert_eq!(
                opt_element(&body, "StackStatus").as_deref(),
                Some("CREATE_COMPLETE"),
                "case {case:?}: expected the constrained statement to deploy, got {body} with \
                 events {events}"
            );
            // The policy the stack published is one the control plane really holds.
            let engine_id = published(case, &body, "EngineId");
            let policy_id = published(case, &body, "PolicyId");
            let (status, reported) = agentcore(
                &router,
                "GET",
                &format!("/policy-engines/{engine_id}/policies/{policy_id}"),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the control plane to hold the policy the stack \
                 published, got {status} with {reported}"
            );
            continue;
        }

        assert_eq!(
            opt_element(&body, "StackStatus").as_deref(),
            Some("ROLLBACK_COMPLETE"),
            "case {case:?}: expected the refused policy to roll the stack back, got {body} with \
             events {events}"
        );
        assert!(
            outputs_of(&body).is_empty(),
            "case {case:?}: expected no output for a resource nothing created, got {body}"
        );

        // The failed resource's reason quotes the control plane's own sentence, in the
        // envelope that type's provider reports a refusal in: the refused call named, the
        // error code it answered, and the invalid-request class the failure falls in.
        assert!(
            events.contains(WILDCARD_RESOURCE_MESSAGE),
            "case {case:?}: expected the control plane's own sentence in the failure reason, \
             got events {events}"
        );
        for fragment in [
            "Resource handler returned message:",
            "Service: Bedrock AgentCore Control",
            "Operation: CreatePolicy",
            "Status Code: 400",
            "Error Code: ValidationException",
            "HandlerErrorCode: InvalidRequest",
        ] {
            assert!(
                events.contains(fragment),
                "case {case:?}: expected {fragment:?} in the failure reason, got events {events}"
            );
        }
        // The stack reported no early-validation failure: the template is well-formed, and it
        // is the control plane's refusal of the resource that failed the deployment.
        assert!(
            !events.contains("VALIDATION_ERROR"),
            "case {case:?}: expected no early-validation row for a well-formed template, got \
             events {events}"
        );

        // And the rolled-back estate is gone: the policy engine the stack created, whose ARN
        // its own events reported as the resource's physical id, is no longer one the control
        // plane resolves, and the account's listing no longer carries it.
        let engine_identity = reported_physical_id(case, &events, "Engine");
        assert!(
            engine_identity.contains(":policy-engine/"),
            "case {case:?}: expected the engine's physical id to be its own ARN, got \
             {engine_identity:?}"
        );
        let engine_id = engine_identity
            .rsplit('/')
            .next()
            .unwrap_or(&engine_identity)
            .to_string();
        poll_until(case, "the control plane to let the policy engine go", || async {
            let (status, answer) =
                agentcore(&router, "GET", &format!("/policy-engines/{engine_id}")).await;
            (status == 404, format!("HTTP {status} with {answer}"))
        })
        .await;
        let (status, listed) = agentcore(&router, "GET", "/policy-engines").await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListPolicyEngines to answer, got {status} with {listed}"
        );
        let held = listed["policyEngines"]
            .as_array()
            .map(Vec::len)
            .unwrap_or_default();
        assert_eq!(
            held, 0,
            "case {case:?}: expected the rolled-back policy engine to be absent from the \
             account's listing, got {listed}"
        );
    }
}

/// The physical id the stack's own events report for the resource declared as `logical`: the
/// identifier the owning service minted for it, which is how a client addresses the resource
/// a rolled-back stack created and then removed.
///
/// The events are read member by member, taking the first one that carries an id at all: an
/// event filed before the create answered carries the logical id with no physical id yet.
fn reported_physical_id(case: &str, events: &str, logical: &str) -> String {
    members_of(events)
        .into_iter()
        .filter(|member| {
            elements(member, "LogicalResourceId")
                .first()
                .is_some_and(|reported| reported == logical)
        })
        .find_map(|member| {
            elements(member, "PhysicalResourceId")
                .into_iter()
                .find(|reported| !reported.is_empty())
        })
        .unwrap_or_else(|| {
            panic!("case {case:?}: no physical id for {logical:?} in events {events}")
        })
}

/// One output the stack must report, as the text it carries.
fn published(case: &str, body: &str, key: &str) -> String {
    outputs_of(body)
        .get(key)
        .unwrap_or_else(|| panic!("case {case:?}: no {key} output in {body}"))
        .clone()
}
