// SPDX-License-Identifier: CC0-1.0

//! A lifecycle hook whose notification target is a LAMBDA FUNCTION — through the WHOLE mounted
//! service set, the one `core/router/src/lib.rs` assembles for the binary.
//!
//! The RULE under test: **`PutLifecycleHook` SENDS the test message to the notification target the
//! hook would stand with while it is handling the call — "when you specify a notification target,
//! Amazon EC2 Auto Scaling sends it a test message. Test messages contain the following additional
//! key-value pair: "Event": "autoscaling:TEST_NOTIFICATION""
//! (`smithy_query(query="doc",shape="PutLifecycleHookType",member="NotificationTargetARN")`) — so
//! a target the service cannot carry that message to refuses the call with HTTP 400, error code
//! `ValidationError` and the sentence naming the target, and stores NO hook. For the one kind of
//! target that is notified by being INVOKED rather than published to under the hook's `RoleARN`
//! (which is "valid only if the notification target is an Amazon SNS topic or an Amazon SQS
//! queue", `PutLifecycleHookType$RoleARN`), what admits the message is the TARGET's own
//! resource-based policy — the document `lambda:AddPermission` writes — evaluated for the
//! `lambda:InvokeFunction` the group's own service-linked role makes; so such a hook needs no
//! `RoleARN` at all, and where the policy admits the invocation the call succeeds, the hook is
//! listed with that `NotificationTargetARN` and NO `RoleARN`, and the function RUNS once with the
//! `autoscaling:TEST_NOTIFICATION` document for the group.**
//!
//! Sources: the two members' own documentation above for the test message and for which targets
//! carry a role; `CreateAutoScalingGroupType$ServiceLinkedRoleARN` ("the service-linked role that
//! the Auto Scaling group uses to call other Amazon Web Services service on your behalf") for the
//! identity the invocation is made as; "Actions defined by AWS Lambda" for the action an
//! invocation is authorized by; and `LoggingConfig$LogGroup` ("by default, Lambda functions send
//! logs to a default log group named `/aws/lambda/<function name>`") for where a client observes
//! the run. `PutLifecycleHook` models only `LimitExceededFault` and `ResourceContentionFault`, so
//! the refusal travels the service's own `ValidationError` envelope.
//!
//! Six crates have to agree for that to hold — Amazon EC2 holds the launch template the group is
//! configured with, Auto Scaling decides the target and sends the message, CloudFormation archives
//! the inline handler into a deployment package this emulator can run, AWS Lambda holds the
//! function's resource policy, decides the invocation against it and RUNS the handler, Amazon
//! CloudWatch Logs holds what that run printed, and IAM answers for the function's execution role
//! — and the invocation Auto Scaling makes is an in-process call addressed the way a client's own
//! `lambda`-scoped call is, so WHICH mounted model claims it is only decidable with every service
//! mounted. Every observation below is the one a client makes: what each API answered and what the
//! function's own log group holds, never an emulator internal.
//!
//! The rows differ along exactly what the rule generalises over — the SHAPE of the grant in the
//! function's own policy: no statement at all, the invoke granted to the service principal
//! unscoped, the same grant narrowed by `aws:SourceArn` to the group the hook belongs to, narrowed
//! by `aws:SourceAccount` to that group's account, granted to the group's service-linked role by
//! ARN, narrowed by `aws:SourceArn` to ANOTHER group, granted to another service's principal, and
//! a different action granted to the right principal. The accepted rows are the positive control
//! the refused ones are read against: their payloads arriving is what says the chain works, so a
//! refused row's function holding nothing is the refusal rather than a look taken too early.
//!
//! What is NOT asserted here, because it is asserted elsewhere:
//! [`crate::autoscaling_lifecycle_hook_target_receives_the_hold`] pins the messages a hook's
//! Amazon SQS and Amazon SNS targets receive for every hold its group takes, and
//! [`crate::autoscaling_lifecycle_hook_actions`] the EventBridge event announcing the same hold.
//! What only this suite reaches is the target a client reacts to a transition with no queue and no
//! role at all: a function this service has to be permitted to invoke.
//!
//! Nothing here waits out a span: every wait polls for the CONDITION it is about — a stack that
//! has settled, a function its service reports runnable, a payload that has arrived — never for a
//! duration, and nothing asserts on elapsed time.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The shared stack reader of this test crate, the awsQuery callers it writes ONCE rather than per
// suite, and the XML readers every awsQuery suite reads an answer through.
use crate::autoscaling_notification_reaches_its_subscribed_queue::ec2;
use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::{blocks_of, element, elements, form_encode, opt_element, outputs_of};
use crate::sns_lambda_subscription_permission_boundary::{
    cloudformation, iam, lambda, trust_policy, CREATE_COMPLETE,
};

/// The Region every request below is signed for — the one the shared stack reader and the shared
/// awsQuery callers sign for — and the zone the groups place their (zero) capacity in.
const REGION: &str = "us-east-1";
const ZONE: &str = "us-east-1a";

/// The account every ARN of this emulator carries, which is the account the groups belong to.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// Auto Scaling's own form-wire API version.
const AUTOSCALING_VERSION: &str = "2011-01-01";

/// What the groups below launch from.
const TEMPLATE: &str = "hook-lambda-target-template";
const IMAGE_ID: &str = "ami-0abcdef1234567890";
const INSTANCE_TYPE: &str = "t3.micro";

/// The group every row's hook belongs to, and a SECOND group that exists only to be the source a
/// grant can be narrowed to the wrong one by.
const GROUP: &str = "hook-lambda-target-group";
const OTHER_GROUP: &str = "hook-lambda-target-other-group";

/// The transition every hook below holds: "to create a lifecycle hook for scale-out events,
/// specify autoscaling:EC2_INSTANCE_LAUNCHING" (`PutLifecycleHookType$LifecycleTransition`).
/// Spelled out here rather than imported from the service crate, so a wrong constant in the
/// implementation cannot make this suite pass.
const LAUNCHING: &str = "autoscaling:EC2_INSTANCE_LAUNCHING";

/// The `Event` the message that PROVES a target carries, and the fixed text that document names
/// the sending service by — as the member's own documentation and the Amazon EC2 Auto Scaling User
/// Guide's lifecycle-notification example carry them.
const TEST_NOTIFICATION: &str = "autoscaling:TEST_NOTIFICATION";
const NOTIFYING_SERVICE: &str = "AWS Auto Scaling";

/// The service principal Auto Scaling reaches another service as, and the action an invocation of
/// a function is authorized by ("Actions defined by AWS Lambda").
const AUTOSCALING_PRINCIPAL: &str = "autoscaling.amazonaws.com";
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The error code Amazon EC2 Auto Scaling answers a request it cannot satisfy with.
const VALIDATION_ERROR: &str = "ValidationError";

/// The `HeartbeatTimeout` every hook is put with, inside the documented range ("the range is from
/// 30 to 7200 seconds", `PutLifecycleHookType$HeartbeatTimeout`), and the `DefaultResult` beside
/// it (`LifecycleActionResult`).
const HEARTBEAT_TIMEOUT: &str = "60";
const DEFAULT_RESULT: &str = "CONTINUE";

/// The prefix the handler writes its event behind, so one line of the function's log is
/// recognisably the document it was handed.
const MARKER: &str = "ASG_HOOK_EVENT::";

/// How long a wait gives the condition it is about, and how often it looks again. Generous: what
/// is waited FOR is a condition another service owes, and every wait ends as soon as it holds.
const DELIVERY_BUDGET: Duration = Duration::from_secs(60);
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// The handler every function runs: it writes the WHOLE event it was handed behind [`MARKER`], so
/// the document read out of the log group is the one Auto Scaling delivered rather than anything
/// this suite put there. `index.handler` and `index.py` are what a template's inline source is
/// archived as for a Python runtime.
fn handler_source() -> String {
    format!(
        "\nimport json\n\n\ndef handler(event, context):\n\
         \x20   print(\"{MARKER}\" + json.dumps(event))\n\
         \x20   return {{\"handled\": True}}\n"
    )
}

/// The SHAPE of the grant a row's function carries in its own resource-based policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grant {
    /// No statement at all: the function's own service reports no document for it.
    Nothing,
    /// The invoke, granted to the service principal, unscoped.
    ServicePrincipal,
    /// The same grant, narrowed by `aws:SourceArn` to the group the hook belongs to.
    ScopedToTheGroup,
    /// The same grant, narrowed by `aws:SourceAccount` to that group's account.
    ScopedToTheAccount,
    /// The invoke, granted to the group's own service-linked role by ARN.
    ServiceLinkedRole,
    /// The same grant, narrowed by `aws:SourceArn` to a DIFFERENT group.
    ScopedToAnotherGroup,
    /// The invoke, granted to another service's principal.
    AnotherPrincipal,
    /// A different action, granted to the right principal.
    AnotherAction,
}

/// One row of the table: the function its hook names, the grant that function's policy carries,
/// and whether the call that puts the hook is accepted.
struct Row {
    case: &'static str,
    /// The logical id the stack declares the row's function under.
    logical_id: &'static str,
    /// The name that function is created with, which is also its default log group's suffix.
    function: &'static str,
    /// The hook this row puts on [`GROUP`].
    hook: &'static str,
    grant: Grant,
    accepted: bool,
}

/// The table: one row per shape of grant, spanning what the rule generalises over.
const ROWS: &[Row] = &[
    Row {
        case: "a function whose policy carries no statement at all",
        logical_id: "Ungranted",
        function: "asg-hook-ungranted",
        hook: "hook-ungranted",
        grant: Grant::Nothing,
        accepted: false,
    },
    Row {
        case: "the invoke granted to the service principal, unscoped",
        logical_id: "ServicePrincipal",
        function: "asg-hook-service-principal",
        hook: "hook-service-principal",
        grant: Grant::ServicePrincipal,
        accepted: true,
    },
    Row {
        case: "the invoke narrowed by aws:SourceArn to the group the hook belongs to",
        logical_id: "ScopedToTheGroup",
        function: "asg-hook-scoped-to-the-group",
        hook: "hook-scoped-to-the-group",
        grant: Grant::ScopedToTheGroup,
        accepted: true,
    },
    Row {
        case: "the invoke narrowed by aws:SourceAccount to the group's account",
        logical_id: "ScopedToTheAccount",
        function: "asg-hook-scoped-to-the-account",
        hook: "hook-scoped-to-the-account",
        grant: Grant::ScopedToTheAccount,
        accepted: true,
    },
    Row {
        case: "the invoke granted to the group's own service-linked role by ARN",
        logical_id: "ServiceLinkedRole",
        function: "asg-hook-service-linked-role",
        hook: "hook-service-linked-role",
        grant: Grant::ServiceLinkedRole,
        accepted: true,
    },
    Row {
        case: "the invoke narrowed by aws:SourceArn to a different group",
        logical_id: "ScopedToAnotherGroup",
        function: "asg-hook-scoped-elsewhere",
        hook: "hook-scoped-elsewhere",
        grant: Grant::ScopedToAnotherGroup,
        accepted: false,
    },
    Row {
        case: "the invoke granted to another service's principal",
        logical_id: "AnotherPrincipal",
        function: "asg-hook-another-principal",
        hook: "hook-another-principal",
        grant: Grant::AnotherPrincipal,
        accepted: false,
    },
    Row {
        case: "a different action granted to the right principal",
        logical_id: "AnotherAction",
        function: "asg-hook-another-action",
        hook: "hook-another-action",
        grant: Grant::AnotherAction,
        accepted: false,
    },
];

/// The whole emulator over one engine, exactly as `core/router/src/lib.rs` assembles it for the
/// binary: the invocation Auto Scaling makes and the log delivery the function's own run makes are
/// dispatched back into this same router, so the policy this suite writes and the group it reads
/// are the ones those calls reached.
fn router() -> MultiServiceRouter {
    let mut router = aws_emulator_router::build_router(aws_emulator_router::new_engine());
    // Signature verification is the front door's concern, not this suite's.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
/// request. The signature is never checked: the router above runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One Auto Scaling form-wire call, WITH WHATEVER STATUS IT ANSWERED.
///
/// Written here rather than taken from the sibling suite's caller because the status is the thing
/// each row below expects: a caller that asserts 200 cannot carry the refused rows.
async fn autoscaling_answering(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={AUTOSCALING_VERSION}");
    for (key, value) in params {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("autoscaling.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("autoscaling"))
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// The same call, which must answer 200.
async fn autoscaling(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let (status, body) = autoscaling_answering(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Auto Scaling {action}, got {status} with {body}"
    );
    body
}

/// One Amazon CloudWatch Logs call, with whatever status it answered: a group no run has created
/// yet is a refusal this suite reads THROUGH rather than asserts on — it is exactly what a client
/// polling for a line that never came sees.
async fn logs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("logs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("Logs_20140328.{operation}"))
        .header("authorization", authorization("logs"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// An identity policy allowing `actions` on every resource.
fn allowing(actions: &[&str]) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{"Effect": "Allow", "Action": actions, "Resource": "*"}],
    })
    .to_string()
}

/// Create the execution role every function of this suite runs as, where IAM holds it, and answer
/// the ARN IAM ITSELF reports for it — so the value handed to CloudFormation is the owning
/// service's own answer rather than an ARN written out here.
///
/// Lambda writes a run's log ACTING AS that role, so the role grants the three CloudWatch Logs
/// calls that delivery makes — the grants AWS's own basic execution role carries.
async fn execution_role(router: &MultiServiceRouter, case: &str) -> String {
    let name = "asg-hook-lambda-target-exec";
    let created = iam(
        router,
        "CreateRole",
        &[
            ("RoleName", name),
            ("AssumeRolePolicyDocument", &trust_policy()),
        ],
    )
    .await;
    iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "deliver-its-own-logs"),
            (
                "PolicyDocument",
                &allowing(&[
                    "logs:CreateLogGroup",
                    "logs:CreateLogStream",
                    "logs:PutLogEvents",
                ]),
            ),
        ],
    )
    .await;
    let arn = element(&created, "Arn");
    assert!(
        !arn.is_empty(),
        "case {case:?}: CreateRole must report the role's ARN, got {created}"
    );
    arn
}

/// The template that declares EVERY row's function at once, each running as `role_arn`, publishing
/// each one's ARN as an output under its logical id.
///
/// One stack rather than one per row because CloudFormation starts independent resources together:
/// the whole table's functions come up in about the span one of them takes.
///
/// The functions come from a template because that is what archives inline source into a
/// deployment package this emulator can run: `Code.ZipFile` in a template is the function's SOURCE
/// TEXT, while the API's member of that name is the archive's bytes. Everything the rule is about
/// — the grant, the group and the hook — is then wired through each service's OWN API below, the
/// way a client wires it.
fn functions_template(role_arn: &str) -> String {
    let mut resources = ::serde_json::Map::new();
    let mut outputs = ::serde_json::Map::new();
    for row in ROWS {
        resources.insert(
            row.logical_id.to_string(),
            json!({
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": row.function,
                    "Role": role_arn,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Timeout": 10,
                    "Code": {"ZipFile": handler_source()},
                },
            }),
        );
        outputs.insert(
            row.logical_id.to_string(),
            json!({"Value": {"Fn::GetAtt": [row.logical_id, "Arn"]}}),
        );
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": Value::Object(resources),
        "Outputs": Value::Object(outputs),
    })
    .to_string()
}

/// Deploy the stack above and answer, per logical id, the function ARN Lambda minted — read out of
/// the stack's own outputs, so every ARN below is the owning service's answer.
async fn deployed_functions(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    role_arn: &str,
) -> ::std::collections::BTreeMap<String, String> {
    let template = functions_template(role_arn);
    cloudformation(
        router,
        "CreateStack",
        &[("StackName", stack), ("TemplateBody", &template)],
    )
    .await;
    let (status, described) = wait_for_stack_status(router, stack, CREATE_COMPLETE).await;
    assert_eq!(
        status, CREATE_COMPLETE,
        "case {case:?}: expected the handler stack to deploy, got {status} with {described}"
    );
    let published = outputs_of(&described);
    for row in ROWS {
        assert!(
            published.contains_key(row.logical_id),
            "case {case:?}: expected the stack to publish an ARN for {}, got {published:?}",
            row.logical_id
        );
    }
    published
}

/// Look again until AWS Lambda reports `function` runnable: "during this time, you can't invoke or
/// modify the function" (`CreateFunction`), so an invocation withheld there would be the
/// lifecycle's refusal rather than the rule under test.
async fn awaited_runnable(router: &MultiServiceRouter, case: &str, function: &str) {
    let giving_up_at = Instant::now() + DELIVERY_BUDGET;
    loop {
        let (_, reported) = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{function}/configuration"),
            None,
        )
        .await;
        if reported.get("State").and_then(Value::as_str) == Some("Active") {
            return;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: AWS Lambda never reported {function} Active, last answered {reported}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Create the launch template every group below is configured with.
async fn given_launch_template(router: &MultiServiceRouter, case: &str) {
    ec2(
        router,
        case,
        REGION,
        "CreateLaunchTemplate",
        &[
            ("LaunchTemplateName", TEMPLATE),
            ("LaunchTemplateData.ImageId", IMAGE_ID),
            ("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
        ],
    )
    .await;
}

/// Create the group `group` holding no capacity, and answer the `(ARN, ServiceLinkedRoleARN)` Auto
/// Scaling ITSELF reports for it — the group a grant can be narrowed to, and the identity the
/// invocation is made as.
async fn given_group(router: &MultiServiceRouter, case: &str, group: &str) -> (String, String) {
    autoscaling(
        router,
        case,
        "CreateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", group),
            ("MinSize", "0"),
            ("MaxSize", "1"),
            ("DesiredCapacity", "0"),
            ("LaunchTemplate.LaunchTemplateName", TEMPLATE),
            ("AvailabilityZones.member.1", ZONE),
        ],
    )
    .await;
    let described = autoscaling(
        router,
        case,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    let arn = element(&described, "AutoScalingGroupARN");
    let role = element(&described, "ServiceLinkedRoleARN");
    assert!(
        !arn.is_empty() && !role.is_empty(),
        "case {case:?}: the group must report its own ARN and service-linked role, got {described}"
    );
    (arn, role)
}

/// Write `grant`'s statement into `function`'s own resource-based policy, through AWS Lambda's own
/// `AddPermission`; a row that carries no statement writes nothing.
async fn given_grant(
    router: &MultiServiceRouter,
    row: &Row,
    group_arn: &str,
    other_group_arn: &str,
    service_linked_role: &str,
) {
    let statement = match row.grant {
        Grant::Nothing => return,
        Grant::ServicePrincipal => json!({
            "StatementId": "asg-invoke",
            "Action": INVOKE_ACTION,
            "Principal": AUTOSCALING_PRINCIPAL,
        }),
        Grant::ScopedToTheGroup => json!({
            "StatementId": "asg-invoke",
            "Action": INVOKE_ACTION,
            "Principal": AUTOSCALING_PRINCIPAL,
            "SourceArn": group_arn,
        }),
        Grant::ScopedToTheAccount => json!({
            "StatementId": "asg-invoke",
            "Action": INVOKE_ACTION,
            "Principal": AUTOSCALING_PRINCIPAL,
            "SourceAccount": ACCOUNT,
        }),
        Grant::ServiceLinkedRole => json!({
            "StatementId": "asg-invoke",
            "Action": INVOKE_ACTION,
            "Principal": service_linked_role,
        }),
        Grant::ScopedToAnotherGroup => json!({
            "StatementId": "asg-invoke",
            "Action": INVOKE_ACTION,
            "Principal": AUTOSCALING_PRINCIPAL,
            "SourceArn": other_group_arn,
        }),
        Grant::AnotherPrincipal => json!({
            "StatementId": "asg-invoke",
            "Action": INVOKE_ACTION,
            "Principal": "events.amazonaws.com",
        }),
        Grant::AnotherAction => json!({
            "StatementId": "asg-invoke",
            "Action": "lambda:GetFunction",
            "Principal": AUTOSCALING_PRINCIPAL,
        }),
    };
    let (status, answered) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{}/policy", row.function),
        Some(statement),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected HTTP 201 from AddPermission, got {status} with {answered}",
        case = row.case
    );
}

/// The sentence a call whose invoked target admits the invocation of nobody is refused with: fixed
/// text either side of the target the REQUEST named.
fn unable_to_publish(target_arn: &str) -> String {
    format!(
        "Unable to publish test message to notification target {target_arn}. Please check your \
         target configuration and try to put lifecycle hook again."
    )
}

/// The `<member>` block `DescribeLifecycleHooks` reports for the hook named `hook`, or `None` when
/// the group carries no hook of that name.
fn hook_block(described: &str, hook: &str) -> Option<String> {
    blocks_of(described, "member")
        .into_iter()
        .find(|block| opt_element(block, "LifecycleHookName").as_deref() == Some(hook))
        .map(ToString::to_string)
}

/// Every document the log group of `function` holds right now, as a client reads them: the events
/// of the group, narrowed to the lines the handler wrote behind [`MARKER`] and parsed back.
async fn logged_payloads(router: &MultiServiceRouter, function: &str) -> Vec<Value> {
    let group = format!("/aws/lambda/{function}");
    let (status, answered) = logs(router, "FilterLogEvents", &json!({"logGroupName": group})).await;
    if status != 200 {
        return Vec::new();
    }
    answered["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["message"].as_str().map(ToString::to_string))
        .filter_map(|message| {
            message
                .split_once(MARKER)
                .and_then(|(_, rest)| ::serde_json::from_str::<Value>(rest.trim()).ok())
        })
        .collect()
}

/// Look again until the log group of `function` holds at least one document, and answer them all.
async fn awaited_payloads(router: &MultiServiceRouter, case: &str, function: &str) -> Vec<Value> {
    let giving_up_at = Instant::now() + DELIVERY_BUDGET;
    loop {
        let held = logged_payloads(router, function).await;
        if !held.is_empty() {
            return held;
        }
        if Instant::now() >= giving_up_at {
            panic!(
                "case {case:?}: the hook's target was never invoked — /aws/lambda/{function} \
                 holds no {MARKER} line"
            );
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// RULE: a lifecycle hook naming a Lambda function as its notification target is put exactly where
/// that function's OWN resource-based policy admits the invoke Auto Scaling makes as the group's
/// service-linked role — the call then standing with no `RoleARN` at all and the function running
/// once with the `autoscaling:TEST_NOTIFICATION` document for the group — and is otherwise refused
/// with `ValidationError` and the sentence naming the target, storing no hook.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lambda_hook_target_is_proved_against_its_own_resource_policy() {
    let router = router();
    let setup = "setup";

    // 1. The functions every row's hook names, and the role they run as.
    let role_arn = execution_role(&router, setup).await;
    let published = deployed_functions(&router, setup, "asg-hook-lambda-targets", &role_arn).await;

    // 2. The group every hook belongs to, and the one a grant can be narrowed to the wrong group
    //    by. Both are read back through Auto Scaling itself for the ARN and the role.
    given_launch_template(&router, setup).await;
    let (group_arn, service_linked_role) = given_group(&router, setup, GROUP).await;
    let (other_group_arn, _) = given_group(&router, setup, OTHER_GROUP).await;

    // 3. The rows, in order: each one's grant, then the call that puts its hook.
    for row in ROWS {
        let case = row.case;
        let target_arn = published[row.logical_id].clone();
        awaited_runnable(&router, case, row.function).await;
        given_grant(
            &router,
            row,
            &group_arn,
            &other_group_arn,
            &service_linked_role,
        )
        .await;

        // The call names the target and NO role: the one target this service notifies by invoking
        // it carries none.
        let (status, answered) = autoscaling_answering(
            &router,
            "PutLifecycleHook",
            &[
                ("AutoScalingGroupName", GROUP),
                ("LifecycleHookName", row.hook),
                ("LifecycleTransition", LAUNCHING),
                ("NotificationTargetARN", &target_arn),
                ("HeartbeatTimeout", HEARTBEAT_TIMEOUT),
                ("DefaultResult", DEFAULT_RESULT),
            ],
        )
        .await;

        let described = autoscaling(
            &router,
            case,
            "DescribeLifecycleHooks",
            &[("AutoScalingGroupName", GROUP)],
        )
        .await;
        let stored = hook_block(&described, row.hook);

        if !row.accepted {
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400 from PutLifecycleHook, got {status} with \
                 {answered}"
            );
            let code = element(&answered, "Code");
            assert_eq!(
                code, VALIDATION_ERROR,
                "case {case:?}: expected the error code {VALIDATION_ERROR}, got {code:?} in \
                 {answered}"
            );
            let message = element(&answered, "Message");
            assert_eq!(
                message,
                unable_to_publish(&target_arn),
                "case {case:?}: unexpected refusal sentence, got {message:?}"
            );
            assert!(
                stored.is_none(),
                "case {case:?}: a refused call must store no hook, got {stored:?}"
            );
            continue;
        }

        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from PutLifecycleHook, got {status} with {answered}"
        );
        let stored = stored.unwrap_or_else(|| {
            panic!("case {case:?}: the hook {} must be listed, got {described}", row.hook)
        });
        assert_eq!(
            opt_element(&stored, "NotificationTargetARN").as_deref(),
            Some(target_arn.as_str()),
            "case {case:?}: the hook must stand with the target it was put with, got {stored}"
        );
        assert_eq!(
            opt_element(&stored, "RoleARN"),
            None,
            "case {case:?}: a hook whose target is invoked carries no RoleARN, got {stored}"
        );

        // The function RAN with the document that proves the pair, which is observable where every
        // run's output is: the function's own default log group.
        let held = awaited_payloads(&router, case, row.function).await;
        assert_eq!(
            held.len(),
            1,
            "case {case:?}: putting the hook owes the target ONE test notification, got {held:?}"
        );
        let payload = &held[0];
        assert_eq!(
            payload["Event"],
            json!(TEST_NOTIFICATION),
            "case {case:?}: expected the test notification's Event, got {payload}"
        );
        assert_eq!(
            payload["AutoScalingGroupName"],
            json!(GROUP),
            "case {case:?}: the document must name the group, got {payload}"
        );
        assert_eq!(
            payload["AutoScalingGroupARN"],
            json!(group_arn),
            "case {case:?}: the document must name the group's ARN, got {payload}"
        );
        assert_eq!(
            payload["AccountId"],
            json!(ACCOUNT),
            "case {case:?}: the document must name the caller's account, got {payload}"
        );
        assert_eq!(
            payload["Service"],
            json!(NOTIFYING_SERVICE),
            "case {case:?}: the document must name the sending service, got {payload}"
        );
    }

    // 4. The other half of each refused row, read once every accepted row's payload has arrived:
    //    the accepted rows are the positive control that says the chain works, so a refused row's
    //    function holding nothing is the refusal rather than a look taken too early.
    for row in ROWS.iter().filter(|row| !row.accepted) {
        let held = logged_payloads(&router, row.function).await;
        assert!(
            held.is_empty(),
            "case {:?}: a refused call invokes nothing, yet /aws/lambda/{} holds {held:?}",
            row.case,
            row.function
        );
    }

    // 5. The group carries exactly the hooks the accepted rows put, and no other.
    let described = autoscaling(
        &router,
        "the group's own hooks",
        "DescribeLifecycleHooks",
        &[("AutoScalingGroupName", GROUP)],
    )
    .await;
    let mut listed = elements(&described, "LifecycleHookName");
    listed.sort();
    let mut expected: Vec<String> = ROWS
        .iter()
        .filter(|row| row.accepted)
        .map(|row| row.hook.to_string())
        .collect();
    expected.sort();
    assert_eq!(
        listed, expected,
        "the group must carry exactly the hooks the accepted calls put, got {described}"
    );
}
