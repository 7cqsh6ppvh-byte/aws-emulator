// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation stack REPORTS when the Amazon Bedrock AgentCore control plane
//! refuses one of the `AWS::BedrockAgentCore::*` resources it declares.
//!
//! The rule under test: **a declaration the owning control plane refuses fails its resource
//! and rolls the deployment back, and the failed resource's `ResourceStatusReason` quotes the
//! exception that type's provider SDK raised — that service's own sentence followed by the
//! diagnostic its SDK words for the refused call — beside the `HandlerErrorCode` class that
//! type's provider files the refusal under.** Two declarations of this estate are refused on
//! their own rules: a second gateway rate limit scoped by dimension keys a limit of the same
//! gateway already holds ("Must be unique per gateway—no two rate limits can share the same
//! dimension keys"), which that type's provider reports as a resource that ALREADY EXISTS;
//! and a resource policy whose statement block names a resource other than the one the
//! document is attached to, which reaches the handler as a refusal of the REQUEST.
//!
//! Why it matters: a client branches on the `HandlerErrorCode` of a failed resource to decide
//! whether the failure is worth retrying and reads the quoted sentence to diagnose it — and a
//! declaration the real service refuses must not deploy at all, or the stack reports an estate
//! AWS would never have created (an over-broad authorization document, two rate limits whose
//! scopes overlap).
//!
//! Two crates have to agree for the rule to hold (CloudFormation makes the call and reports
//! the failure; the AgentCore control plane judges the declaration), so the suite lives here
//! rather than in either one.
//!
//! The rows differ along what the rule generalises over: which declaration is refused and on
//! which rule, how the refused value misses (dimension keys repeated in the same order and in
//! another order; a statement naming a type-wide wildcard, another resource, or no resource at
//! all), and the SHAPE of the diagnostic the type's own provider SDK words. The control rows
//! are the same stacks with the one value their rule admits: each completes, and the resource
//! it declared is really there in the control plane.
//!
//! Nothing here waits a fixed time for a stack: a deployment's transitions are clock-owed, so
//! every wait polls the condition it is waiting for until it holds or a generous deadline
//! passes.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML readers this crate writes ONCE
// (`tests/all/query_wire.rs`).
use crate::query_wire::{elements, form_encode, members_of, opt_element};

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The account id every ARN this emulator mints carries.
const ACCOUNT: &str = "000000000000";

/// The signing name both AgentCore planes share (`sigv4Name: bedrock-agentcore`): the route
/// decides which of the two serves a request.
const AGENTCORE: &str = "bedrock-agentcore";

/// The `StackStatus` values the rule is stated in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// The `ResourceStatus` a refused resource reaches.
const RESOURCE_CREATE_FAILED: &str = "CREATE_FAILED";

/// The logical ids the templates below use.
const GATEWAY: &str = "Gateway";
const FIRST_LIMIT: &str = "RateLimit1";
const SECOND_LIMIT: &str = "RateLimit2";
const ACCESS: &str = "Access";

/// How long a wait for a deployment to settle, or for its event to be recorded, is given.
/// Generous on purpose: what is waited FOR is a condition the clock makes true.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long one look-again waits before asking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly
/// as `core/router/src/lib.rs` mounts them: CloudFormation, the AgentCore control plane the
/// stack calls, and IAM — because that control plane resolves a declared role against this
/// account's IAM.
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

/// Poll `stack` until its status is no longer an `*_IN_PROGRESS` one, and answer the status it
/// settled in with the body that reported it.
async fn settled_status(router: &MultiServiceRouter, case: &str, stack: &str) -> (String, String) {
    let giving_up_at = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body {body}"
        );
        let reached = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reached.ends_with("_IN_PROGRESS") {
            return (reached, body);
        }
        assert!(
            tokio::time::Instant::now() < giving_up_at,
            "case {case:?}: {stack} was still {reached:?} after {SETTLE_DEADLINE:?}: {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `ResourceStatusReason` of the event `logical_id` reached `RESOURCE_CREATE_FAILED` in,
/// looked for again until the stack has recorded it or [`SETTLE_DEADLINE`] passes.
///
/// Read from the `<member>` that carries the logical id, the status and the reason together,
/// so a reason is never read off another resource's event.
async fn failure_reason(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    logical_id: &str,
) -> String {
    let giving_up_at = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        if let Some(reason) = recorded_reason(router, case, stack, logical_id).await {
            return reason;
        }
        assert!(
            tokio::time::Instant::now() < giving_up_at,
            "case {case:?}: {logical_id} reported no {RESOURCE_CREATE_FAILED} reason within \
             {SETTLE_DEADLINE:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One look for that reason.
async fn recorded_reason(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    logical_id: &str,
) -> Option<String> {
    let (status, body) =
        cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackEvents, got {status} with body {body}"
    );
    members_of(&body).into_iter().find_map(|member| {
        let named = elements(member, "LogicalResourceId")
            .into_iter()
            .next()
            .is_some_and(|named| named == logical_id);
        let failed = elements(member, "ResourceStatus")
            .into_iter()
            .next()
            .is_some_and(|status| status == RESOURCE_CREATE_FAILED);
        (named && failed)
            .then(|| elements(member, "ResourceStatusReason").into_iter().next())
            .flatten()
            .filter(|reason| !reason.is_empty())
    })
}

/// The provider exception a `ResourceStatusReason` quotes, and the `HandlerErrorCode` class it
/// reports beside it.
fn quoted_and_class(case: &str, reason: &str) -> (String, String) {
    const OPENS: &str = "Resource handler returned message: \"";
    const TOKEN: &str = "\" (RequestToken: ";
    const CLASS: &str = "HandlerErrorCode: ";
    let rest = reason.strip_prefix(OPENS).unwrap_or_else(|| {
        panic!("case {case:?}: expected the reason to open with {OPENS:?}, got {reason:?}")
    });
    let (quoted, tail) = rest.split_once(TOKEN).unwrap_or_else(|| {
        panic!("case {case:?}: expected a quoted exception and a RequestToken, got {reason:?}")
    });
    let class = tail
        .split_once(CLASS)
        .and_then(|(_, class)| class.strip_suffix(')'))
        .unwrap_or_else(|| panic!("case {case:?}: expected a HandlerErrorCode, got {reason:?}"));
    (quoted.to_string(), class.to_string())
}

/// Whether `value` has the 8-4-4-4-12 lowercase-hexadecimal form an AWS request id carries.
fn is_a_request_id(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == 5
        && groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups.iter().all(|group| {
            group
                .chars()
                .all(|held| held.is_ascii_hexdigit() && !held.is_ascii_uppercase())
        })
}

/// The service's own sentence inside a quoted exception whose diagnostic is the
/// COMMA-separated envelope with an attempt count after it: `<sentence> (Service: <name>,
/// Status Code: <status>, Request ID: <id>) (SDK Attempt Count: <n>)`.
fn sentence_before_the_counted_envelope(
    case: &str,
    quoted: &str,
    service: &str,
    status: u16,
) -> String {
    let (sentence, diagnostic) = quoted.split_once(" (Service: ").unwrap_or_else(|| {
        panic!("case {case:?}: expected the SDK diagnostic after the sentence, got {quoted:?}")
    });
    let (envelope, attempts) = diagnostic.split_once(") (SDK Attempt Count: ").unwrap_or_else(|| {
        panic!("case {case:?}: expected the envelope and an attempt count, got {quoted:?}")
    });
    let fields: Vec<&str> = envelope.split(", ").collect();
    assert_eq!(
        fields.len(),
        3,
        "case {case:?}: expected the service, the status and the call's id, got {envelope:?}"
    );
    assert_eq!(
        fields[0], service,
        "case {case:?}: expected the SDK's own name for the service, got {:?}",
        fields[0]
    );
    assert_eq!(
        fields[1],
        format!("Status Code: {status}"),
        "case {case:?}: expected the status the owning service answered, got {:?}",
        fields[1]
    );
    let request_id = fields[2]
        .strip_prefix("Request ID: ")
        .unwrap_or_else(|| panic!("case {case:?}: expected a Request ID, got {:?}", fields[2]));
    assert!(
        is_a_request_id(request_id),
        "case {case:?}: expected the id of the call in the form that service answers, got \
         {request_id:?}"
    );
    let counted = attempts.strip_suffix(')').unwrap_or_else(|| {
        panic!("case {case:?}: expected the attempt count to close, got {quoted:?}")
    });
    assert!(
        counted.parse::<u32>().is_ok_and(|count| count >= 1),
        "case {case:?}: expected a count of the attempts the SDK made, got {counted:?}"
    );
    sentence.to_string()
}

/// The service's own sentence inside a quoted exception whose diagnostic is the
/// SEMICOLON-separated one naming the refused operation and its error code: `<sentence>
/// (Service: <name>; Operation: <op>; Status Code: <status>; Error Code: <code>; Request ID:
/// <id>)`.
fn sentence_before_the_operation_envelope(
    case: &str,
    quoted: &str,
    service: &str,
    operation: &str,
    status: u16,
    code: &str,
) -> String {
    let (sentence, diagnostic) = quoted.split_once(" (Service: ").unwrap_or_else(|| {
        panic!("case {case:?}: expected the SDK diagnostic after the sentence, got {quoted:?}")
    });
    let envelope = diagnostic.strip_suffix(')').unwrap_or_else(|| {
        panic!("case {case:?}: expected the diagnostic to close, got {quoted:?}")
    });
    let fields: Vec<&str> = envelope.split("; ").collect();
    assert_eq!(
        fields.len(),
        5,
        "case {case:?}: expected the service, the operation, the status, the code and the \
         call's id, got {envelope:?}"
    );
    assert_eq!(
        (fields[0], fields[1], fields[2], fields[3]),
        (
            service,
            format!("Operation: {operation}").as_str(),
            format!("Status Code: {status}").as_str(),
            format!("Error Code: {code}").as_str()
        ),
        "case {case:?}: expected the SDK's own diagnostic of the refused call, got {envelope:?}"
    );
    let request_id = fields[4]
        .strip_prefix("Request ID: ")
        .unwrap_or_else(|| panic!("case {case:?}: expected a Request ID, got {:?}", fields[4]));
    assert!(
        is_a_request_id(request_id),
        "case {case:?}: expected the id of the call in the form that service answers, got \
         {request_id:?}"
    );
    sentence.to_string()
}

/// A template declaring one gateway and two rate limits on it, the second scoped by
/// `second_keys`.
fn two_rate_limits_template(first_keys: &[&str], second_keys: &[&str]) -> String {
    json!({
        "Resources": {
            GATEWAY: gateway_resource("Refusal-Gateway-Limits"),
            FIRST_LIMIT: rate_limit_resource("first-limit", first_keys, None),
            SECOND_LIMIT: rate_limit_resource("second-limit", second_keys, Some(FIRST_LIMIT)),
        },
        "Outputs": {
            "GatewayId": {"Value": {"Fn::GetAtt": [GATEWAY, "GatewayId"]}},
        }
    })
    .to_string()
}

/// A template declaring one gateway and a resource policy on it, whose statement names
/// `resource`: a literal ARN for a row that declares one of its own, and `None` for the
/// control, which names the gateway's OWN ARN through `Fn::Sub`.
fn resource_policy_template(resource: Option<&str>) -> String {
    let policy = match resource {
        Some(resource) => json!(format!(
            "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Sid\":\"StackAccess\",\
             \"Effect\":\"Allow\",\"Principal\":{{\"AWS\":\"arn:aws:iam::{ACCOUNT}:root\"}},\
             \"Action\":\"bedrock-agentcore:InvokeGateway\",\"Resource\":\"{resource}\"}}]}}"
        )),
        None => json!({"Fn::Sub": [
            "{\"Version\":\"2012-10-17\",\"Statement\":[{\"Sid\":\"StackAccess\",\
             \"Effect\":\"Allow\",\"Principal\":{\"AWS\":\"arn:aws:iam::${Account}:root\"},\
             \"Action\":\"bedrock-agentcore:InvokeGateway\",\"Resource\":\"${Target}\"}]}",
            {"Account": {"Ref": "AWS::AccountId"}, "Target": {"Fn::GetAtt": [GATEWAY, "GatewayArn"]}}
        ]}),
    };
    json!({
        "Resources": {
            GATEWAY: gateway_resource("Refusal-Gateway-Policy"),
            ACCESS: {
                "Type": "AWS::BedrockAgentCore::ResourcePolicy",
                "Properties": {
                    "ResourceArn": {"Fn::GetAtt": [GATEWAY, "GatewayArn"]},
                    "Policy": policy
                }
            }
        },
        "Outputs": {
            "GatewayArn": {"Value": {"Fn::GetAtt": [GATEWAY, "GatewayArn"]}},
        }
    })
    .to_string()
}

/// A template declaring one gateway and a resource policy carrying no `Resource` element at
/// all, which the policy language itself admits in a resource-based document.
fn resource_policy_without_a_resource_template() -> String {
    json!({
        "Resources": {
            GATEWAY: gateway_resource("Refusal-Gateway-NoRes"),
            ACCESS: {
                "Type": "AWS::BedrockAgentCore::ResourcePolicy",
                "Properties": {
                    "ResourceArn": {"Fn::GetAtt": [GATEWAY, "GatewayArn"]},
                    "Policy": format!(
                        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Sid\":\"StackAccess\",\
                         \"Effect\":\"Allow\",\"Principal\":{{\"AWS\":\"arn:aws:iam::{ACCOUNT}:root\"}},\
                         \"Action\":\"bedrock-agentcore:InvokeGateway\"}}]}}"
                    )
                }
            }
        },
        "Outputs": {
            "GatewayArn": {"Value": {"Fn::GetAtt": [GATEWAY, "GatewayArn"]}},
        }
    })
    .to_string()
}

/// The gateway every template declares.
fn gateway_resource(name: &str) -> Value {
    json!({
        "Type": "AWS::BedrockAgentCore::Gateway",
        "Properties": {
            "Name": name,
            "RoleArn": format!("arn:aws:iam::{ACCOUNT}:role/GatewayRole"),
            "AuthorizerType": "NONE"
        }
    })
}

/// One rate limit of that gateway, scoped by `keys`.
///
/// `after` names the limit this one is declared AFTER, so a template declaring two of them
/// writes them one at a time rather than together: which of two limits a gateway cannot hold
/// is the one written SECOND, and `DependsOn` is what fixes that order.
fn rate_limit_resource(rate_limit_id: &str, keys: &[&str], after: Option<&str>) -> Value {
    let dimensions: serde_json::Map<String, Value> = keys
        .iter()
        .map(|key| ((*key).to_string(), json!("any")))
        .collect();
    let mut resource = json!({
        "Type": "AWS::BedrockAgentCore::GatewayRateLimit",
        "Properties": {
            "GatewayIdentifier": {"Ref": GATEWAY},
            "RateLimitId": rate_limit_id,
            "DimensionKeys": keys,
            "Entries": [{
                "Dimensions": Value::Object(dimensions),
                "Requests": [{"Rate": 5.0, "Period": "second"}]
            }]
        }
    });
    if let Some(after) = after {
        resource["DependsOn"] = json!(after);
    }
    resource
}

/// Create a stack and answer the status it settled in.
async fn deploy(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    template: &str,
) -> (String, String) {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[("StackName", stack), ("TemplateBody", template)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    settled_status(router, case, stack).await
}

/// RULE: a second rate limit over dimension keys a limit of the same gateway already holds
/// fails the resource and rolls the deployment back, and the failed resource reports the
/// control plane's own sentence under the class for a resource that is already there.
#[tokio::test]
async fn a_duplicate_rate_limit_scope_rolls_the_stack_back_as_already_existing() {
    // (case, the first limit's keys, the second limit's keys, the keys the refusal names)
    let rows: [(&str, Vec<&str>, Vec<&str>, &str); 3] = [
        (
            "one dimension key, declared twice",
            vec!["targetName"],
            vec!["targetName"],
            "targetName",
        ),
        (
            "two dimension keys, declared twice in the same order",
            vec!["targetName", "toolName"],
            vec!["targetName", "toolName"],
            "targetName, toolName",
        ),
        (
            "two dimension keys, declared again in the other order, which is the same scope",
            vec!["targetName", "toolName"],
            vec!["toolName", "targetName"],
            "toolName, targetName",
        ),
    ];

    for (index, (case, first, second, named)) in rows.into_iter().enumerate() {
        let router = build_router();
        let stack = format!("agentcore-duplicate-rate-limit-{index}");
        let template = two_rate_limits_template(&first, &second);

        let (settled, described) = deploy(&router, case, &stack, &template).await;
        assert_eq!(
            settled, ROLLBACK_COMPLETE,
            "case {case:?}: expected the deployment to roll back, got {settled:?} ({described})"
        );

        let reason = failure_reason(&router, case, &stack, SECOND_LIMIT).await;
        let (quoted, class) = quoted_and_class(case, &reason);
        let sentence = sentence_before_the_counted_envelope(
            case,
            &quoted,
            "BedrockAgentCoreControl",
            400,
        );
        assert_eq!(
            sentence,
            format!("A limit with dimensionKeys [{named}] already exists for this gateway"),
            "case {case:?}: expected the control plane's own sentence naming the keys, got \
             {sentence:?}"
        );
        assert_eq!(
            class, "AlreadyExists",
            "case {case:?}: expected the refusal reported as AlreadyExists, got {class:?}"
        );
    }
}

/// RULE: a resource policy whose statement block does not name exactly the resource it is
/// attached to fails the resource and rolls the deployment back, and the failed resource
/// reports the control plane's own sentence as a refusal of the request.
#[tokio::test]
async fn a_mismatched_resource_policy_rolls_the_stack_back_as_an_invalid_request() {
    // (case, the template the row deploys)
    let rows: [(&str, String); 4] = [
        (
            "the account and region wildcard of the gateway's own type",
            resource_policy_template(Some(&format!(
                "arn:aws:bedrock-agentcore:{REGION}:{ACCOUNT}:gateway/*"
            ))),
        ),
        (
            "another gateway of the same account",
            resource_policy_template(Some(&format!(
                "arn:aws:bedrock-agentcore:{REGION}:{ACCOUNT}:gateway/other-0123456789"
            ))),
        ),
        (
            "the bare wildcard the policy language admits",
            resource_policy_template(Some("*")),
        ),
        (
            "no resource element at all",
            resource_policy_without_a_resource_template(),
        ),
    ];

    for (index, (case, template)) in rows.into_iter().enumerate() {
        let router = build_router();
        let stack = format!("agentcore-mismatched-resource-policy-{index}");

        let (settled, described) = deploy(&router, case, &stack, &template).await;
        assert_eq!(
            settled, ROLLBACK_COMPLETE,
            "case {case:?}: expected the deployment to roll back, got {settled:?} ({described})"
        );

        let reason = failure_reason(&router, case, &stack, ACCESS).await;
        let (quoted, class) = quoted_and_class(case, &reason);
        let sentence = sentence_before_the_operation_envelope(
            case,
            &quoted,
            "Bedrock AgentCore Control",
            "PutResourcePolicy",
            400,
            "ValidationException",
        );
        assert_eq!(
            sentence,
            "Policy statement block must contain exactly one resource ARN that matches the \
             provided resource ARN",
            "case {case:?}: expected the control plane's own sentence, got {sentence:?}"
        );
        assert_eq!(
            class, "InvalidRequest",
            "case {case:?}: expected the refusal reported as InvalidRequest, got {class:?}"
        );
    }
}

/// The control: the same two stacks with the one value each rule admits complete, and the
/// resources they declared are really there in the control plane.
#[tokio::test]
async fn the_declarations_each_rule_admits_complete_and_are_really_created() {
    let router = build_router();

    // Two rate limits scoped by DIFFERENT keys: nothing refuses them.
    let case = "two rate limits over two scopes";
    let stack = "agentcore-distinct-rate-limits";
    let template = two_rate_limits_template(&["targetName"], &["toolName"]);
    let (settled, described) = deploy(&router, case, stack, &template).await;
    assert_eq!(
        settled, CREATE_COMPLETE,
        "case {case:?}: expected the deployment to complete, got {settled:?} ({described})"
    );
    let gateway_id = crate::query_wire::outputs_of(&described)
        .get("GatewayId")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no GatewayId output in {described}"));
    for rate_limit_id in ["first-limit", "second-limit"] {
        let (status, reported) = agentcore(
            &router,
            "GET",
            &format!("/gateways/{gateway_id}/rate-limits/{rate_limit_id}"),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the control plane to hold {rate_limit_id}, got {status} \
             with {reported}"
        );
    }

    // A resource policy whose statement names the gateway's own ARN: nothing refuses it, and
    // the document is really attached.
    let case = "a resource policy scoped to the gateway it is attached to";
    let stack = "agentcore-matching-resource-policy";
    let template = resource_policy_template(None);
    let (settled, described) = deploy(&router, case, stack, &template).await;
    assert_eq!(
        settled, CREATE_COMPLETE,
        "case {case:?}: expected the deployment to complete, got {settled:?} ({described})"
    );
    let gateway_arn = crate::query_wire::outputs_of(&described)
        .get("GatewayArn")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no GatewayArn output in {described}"));
    let (status, reported) = agentcore(
        &router,
        "GET",
        &format!(
            "/resourcepolicy/{}",
            gateway_arn.replace(':', "%3A").replace('/', "%2F")
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the control plane to hold the document, got {status} with \
         {reported}"
    );
    assert!(
        reported["policy"]
            .as_str()
            .is_some_and(|policy| policy.contains(&gateway_arn)),
        "case {case:?}: expected the stored document to name the gateway it is attached to, got \
         {reported}"
    );
}
