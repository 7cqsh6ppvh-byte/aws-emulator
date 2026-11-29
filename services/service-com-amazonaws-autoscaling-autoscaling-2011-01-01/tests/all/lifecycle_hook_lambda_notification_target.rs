// SPDX-License-Identifier: CC0-1.0

//! A lifecycle hook whose notification target is a FUNCTION: the role such a target does not
//! carry, what admits the message instead, and the function being RUN with it.
//!
//! The RULES under test, each asserted over a set of inputs rather than one recorded case:
//!
//! 1. `RoleARN` is "the ARN of the IAM role that allows the Auto Scaling group to publish to the
//!    specified notification target", and it is "valid ONLY if the notification target is an
//!    Amazon SNS topic or an Amazon SQS queue"
//!    (`smithy_query(query="doc",shape="PutLifecycleHookType",member="RoleARN")`) — so a hook
//!    whose target is a function is written, read back and reported with NO `RoleARN` member at
//!    all, and the pairing refusal has no business with it.
//! 2. The target is still proved as the hook is put — "when you specify a notification target,
//!    Amazon EC2 Auto Scaling sends it a test message. Test messages contain the following
//!    additional key-value pair: "Event": "autoscaling:TEST_NOTIFICATION""
//!    (same shape, `NotificationTargetARN`) — but a function carries no role to publish under,
//!    so what admits the message is the FUNCTION's own resource-based policy, read for the
//!    service-linked role the group calls other services under
//!    (`CreateAutoScalingGroupType$ServiceLinkedRoleARN`): a function whose policy admits that
//!    invocation to nobody refuses the call with HTTP 400 `ValidationError` and stores no hook,
//!    while one that admits it is served AND RUN once with the test document for that group.
//!
//! The rows of the first table span what rule 2 generalises over: the FORM of the grant on the
//! function (no document at all, the invocation granted to the group's service-linked role, to
//! the service principal that role is linked to, to every principal, every action of that
//! service granted to the role, another action granted to it, and the invocation granted to
//! another service), beside both transitions a hook can be created for and both results it can
//! default to. The second table drives two groups, each naming its own function, so a document
//! delivered for the wrong group — or to the wrong function — fails a row.
//!
//! Nothing here reads the delivered document out of this crate: the deployed handler prints the
//! event it was invoked with into its own log group, and every member is asserted off THAT line,
//! so a document this service renders but never delivers fails. AWS Lambda and CloudWatch Logs
//! are mounted BESIDE Auto Scaling on the SAME engine, so the grant is the one that service
//! holds and the run is the one it makes.

use std::io::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_autoscaling_autoscaling_2011_01_01 as autoscaling;

use crate::lifecycle_hooks::{create_group, described_hook, described_hooks, put_hook};
use crate::support::{
    element_body, json_rpc, new_engine, p, query, rest_json, seed_launch_templates,
};

/// The two transitions a hook can be created for, written out here rather than taken from the
/// crate so a wrong constant in the implementation cannot make a row pass. From the model's own
/// documentation for `PutLifecycleHookType$LifecycleTransition`.
const TRANSITIONS: [&str; 2] = [
    "autoscaling:EC2_INSTANCE_LAUNCHING",
    "autoscaling:EC2_INSTANCE_TERMINATING",
];

/// The two results a hook can default to ("Valid values: CONTINUE | ABANDON",
/// `PutLifecycleHookType$DefaultResult`).
const RESULTS: [&str; 2] = ["CONTINUE", "ABANDON"];

/// The launch template every group here is created from: the name the hook harness's own group
/// create names, seeded in the account's Amazon EC2 store.
const TEMPLATE: &str = "lt-1";

/// The event a test message carries, spelled out here rather than imported.
const TEST_NOTIFICATION: &str = "autoscaling:TEST_NOTIFICATION";

/// The `Service` every notification of this service names itself by.
const NOTIFICATION_SERVICE: &str = "AWS Auto Scaling";

/// The IAM action an invocation of a function performs, which is what a grant admitting the
/// delivery has to name ("Actions defined by AWS Lambda", IAM Service Authorization Reference).
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The service principal Amazon EC2 Auto Scaling acts under, which the role a group is bound to
/// by default is linked to — the other spelling of the same caller.
const AUTOSCALING_SERVICE_PRINCIPAL: &str = "autoscaling.amazonaws.com";

/// The module and attribute the deployment package carries its handler as.
const HANDLER: &str = "lambda_function.lambda_handler";

/// The runtime the deployed functions run under.
const RUNTIME: &str = "python3.12";

/// The execution role the created functions name. No IAM store is mounted here, so it is a value
/// the create carries rather than a record this suite relies on.
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/lambda-exec";

/// What the handler prefixes the event it was handed with, so the delivered document is told
/// from every other line the runtime writes into the log group.
const MARKER: &str = "DELIVERED:";

/// The handler the rows deploy: it prints the WHOLE event it was invoked with, as JSON, on one
/// line — so what is asserted is the document the function itself received.
const HANDLER_SOURCE: &str = r#"
import json


def lambda_handler(event, context):
    print("DELIVERED:" + json.dumps(event))
    return {"ok": True}
"#;

/// How long this suite waits for work another service owes — a created function becoming
/// `Active`, the asynchronous invocation, and the handler's own log delivery — before giving up
/// on it. Generous on purpose: nothing here is asserted about how fast the host runs.
const WORK_WAIT: Duration = Duration::from_secs(60);

/// How often it looks while waiting for one of those conditions.
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// The whole message a request whose function target admits the invocation to nobody is refused
/// with: fixed text around the ONE ARN the request carried. Spelled out here rather than taken
/// from the crate, so the assertion does not take the handler's own word for the sentence.
fn unable_to_publish_message(target_arn: &str) -> String {
    format!(
        "Unable to publish test message to notification target {target_arn}. Please check your \
         target configuration and try to put lifecycle hook again."
    )
}

/// The service-linked role a group created without naming one is bound to, as IAM spells one.
///
/// Written out here rather than taken from the crate: this is the principal AWS has a client
/// grant the invocation to, so a different spelling in the implementation must fail a row.
fn service_linked_role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/aws-service-role/{AUTOSCALING_SERVICE_PRINCIPAL}/\
         AWSServiceRoleForAutoScaling",
        ::engine::emulator_account_id()
    )
}

/// One emulator: Auto Scaling, AWS Lambda and CloudWatch Logs over ONE shared engine — the
/// three services the decision, the delivery and the run's own log travel through.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine = new_engine();
    seed_launch_templates(&engine, &[TEMPLATE]);
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(autoscaling::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    (router, engine)
}

/// One AWS Lambda call over its `restJson1` wire, answering its status and parsed body.
///
/// The wire itself is the harness's one `restJson1` sender (`support::rest_json`), so this suite
/// writes no second copy of it.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    rest_json(router, "lambda", method, path, body).await
}

/// A .zip deployment package holding the handler above as `lambda_function.py`, written in
/// memory the way a caller uploads one and base64-encoded as `FunctionCode$ZipFile` carries it.
fn package() -> String {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("lambda_function.py", options)
            .expect("the entry starts");
        writer
            .write_all(HANDLER_SOURCE.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    base64::engine::general_purpose::STANDARD.encode(buffer.into_inner())
}

/// Create the function `name` over AWS Lambda's own wire and answer the ARN it assigned.
async fn given_function(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, created) = lambda(
        router,
        "POST",
        "/2015-03-31/functions",
        Some(json!({
            "FunctionName": name,
            "Role": EXECUTION_ROLE,
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            "Timeout": 20,
            "Code": {"ZipFile": package()},
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected HTTP 201 from Lambda CreateFunction for {name:?}, got {status} \
         ({created})"
    );
    created["FunctionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a FunctionArn, got {created}"))
        .to_string()
}

/// Grant `action` on the function `name` to `principal`, the way a client does.
async fn given_permission(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    action: &str,
    principal: &str,
) {
    let (status, answered) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{name}/policy"),
        Some(json!({
            "StatementId": "autoscaling-lifecycle-hook",
            "Action": action,
            "Principal": principal,
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected HTTP 201 from Lambda AddPermission on {name:?}, got {status} \
         ({answered})"
    );
}

/// Past the span a created function spends in `Pending` before it is `Active`: waited out by
/// LOOKING at the function's own `State` until that service reports it ready, so nothing here
/// depends on how long the host took to get there.
///
/// "During this time, you can't invoke or modify the function" (`CreateFunction`).
async fn until_active(router: &MultiServiceRouter, case: &str, name: &str) {
    let deadline = Instant::now() + WORK_WAIT;
    loop {
        let (_, configuration) = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{name}/configuration"),
            None,
        )
        .await;
        if configuration["State"] == json!("Active") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the function {name:?} never became Active, last read {configuration}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Every document the function `name` was invoked with, as the handler printed it into the
/// function's own log group — "By default, Lambda functions send logs to a default log group
/// named `/aws/lambda/<function name>`" (`LoggingConfig$LogGroup`).
async fn delivered(router: &MultiServiceRouter, name: &str) -> Vec<Value> {
    let (status, body) = json_rpc(
        router,
        "logs",
        "Logs_20140328",
        "1.1",
        "FilterLogEvents",
        json!({"logGroupName": format!("/aws/lambda/{name}")}),
    )
    .await;
    if status != 200 {
        return Vec::new();
    }
    body["events"]
        .as_array()
        .map(|events| {
            events
                .iter()
                .filter_map(|event| event["message"].as_str())
                .filter_map(|line| line.split_once(MARKER))
                .filter_map(|(_, document)| ::serde_json::from_str::<Value>(document.trim()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Look until the function `name` has been handed a test-notification document, and answer every
/// document it was handed: a wait for the CONDITION rather than for a span, so a row asserts on
/// a delivery and never on the clock.
async fn until_delivered(router: &MultiServiceRouter, case: &str, name: &str) -> Vec<Value> {
    let deadline = Instant::now() + WORK_WAIT;
    loop {
        let documents = delivered(router, name).await;
        if documents
            .iter()
            .any(|document| document["Event"] == json!(TEST_NOTIFICATION))
        {
            return documents;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the function {name:?} was never handed a test-notification document, \
             got {documents:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// The raw `member` element `DescribeLifecycleHooks` reports the hook `hook` of `group` as, so
/// an assertion can tell a member the answer OMITS from one it carries empty.
async fn described_member(router: &MultiServiceRouter, group: &str, hook: &str) -> String {
    let (status, body) = query(
        router,
        "DescribeLifecycleHooks",
        &[
            ("AutoScalingGroupName", group),
            ("LifecycleHookNames.member.1", hook),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the read-back of {hook:?} must succeed, got {status} with {body:?}"
    );
    element_body(&body, "member")
        .unwrap_or_default()
        .to_string()
}

/// One row of the grant table: the grant the function carries, and whether the put must be
/// refused for it.
struct Row {
    case: &'static str,
    /// The `(Action, Principal)` one `AddPermission` grants on the function, or `None` for a
    /// function carrying no resource-based policy at all.
    grant: Option<(&'static str, String)>,
    refused: bool,
}

/// The rows, spanning the forms a grant on the target can take.
fn rows() -> Vec<Row> {
    let role = service_linked_role_arn();
    vec![
        Row {
            case: "a function carrying no resource policy at all",
            grant: None,
            refused: true,
        },
        Row {
            case: "the invocation granted to the group's service-linked role",
            grant: Some((INVOKE_ACTION, role.clone())),
            refused: false,
        },
        Row {
            case: "the invocation granted to the service principal that role is linked to",
            grant: Some((INVOKE_ACTION, AUTOSCALING_SERVICE_PRINCIPAL.to_string())),
            refused: false,
        },
        Row {
            case: "every action of that service granted to the role",
            grant: Some(("lambda:*", role.clone())),
            refused: false,
        },
        Row {
            case: "the invocation granted to every principal",
            grant: Some((INVOKE_ACTION, "*".to_string())),
            refused: false,
        },
        Row {
            case: "another action of that service granted to the role",
            grant: Some(("lambda:GetFunction", role)),
            refused: true,
        },
        Row {
            case: "the invocation granted to another service",
            grant: Some((INVOKE_ACTION, "events.amazonaws.com".to_string())),
            refused: true,
        },
    ]
}

/// RULE: a hook whose notification target is a function needs no `RoleARN` — it is refused or
/// served by what the FUNCTION's own resource policy says about the invocation this service's
/// service-linked role makes — and a served hook is reported with the target it named and no
/// role at all.
#[tokio::test]
async fn a_function_target_carries_no_role_and_is_proved_by_its_own_policy() {
    let (router, _engine) = emulator();
    let group = "asg-hook-fn-grants";
    create_group(&router, group).await;

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let function = format!("asg-hook-fn-{index}");
        let arn = given_function(&router, case, &function).await;
        if let Some((action, principal)) = row.grant.as_ref() {
            given_permission(&router, case, &function, action, principal).await;
        }

        // The hook carries NO `RoleARN`, which is the call AWS accepts for this kind of target.
        // The transition and the default result rotate across the rows, so neither is what any
        // row's outcome rests on.
        let hook = format!("hook-fn-{index}");
        let transition = TRANSITIONS[index % TRANSITIONS.len()];
        let result = RESULTS[index % RESULTS.len()];
        let (status, code, message) = put_hook(
            &router,
            group,
            &hook,
            &[
                p("LifecycleTransition", transition),
                p("NotificationTargetARN", arn.clone()),
                p("HeartbeatTimeout", "60"),
                p("DefaultResult", result),
            ],
        )
        .await;

        if row.refused {
            assert_eq!(
                (status, code.as_str()),
                (400, "ValidationError"),
                "case {case:?}: expected a 400 ValidationError, got {status} {code:?}: {message:?}"
            );
            assert_eq!(
                message,
                unable_to_publish_message(&arn),
                "case {case:?}: expected the publish-failure sentence for the target, got \
                 {message:?}"
            );
            let held = described_hooks(&router, group, &[&hook]).await;
            assert!(
                held.is_empty(),
                "case {case:?}: a refused put must store no hook, got {held:?}"
            );
            continue;
        }

        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} {code:?}: {message:?}"
        );
        let stored = described_hook(&router, group, &hook).await;
        assert_eq!(
            (
                stored.notification_target_arn.as_str(),
                stored.role_arn.as_str(),
                stored.transition.as_str(),
                stored.default_result.as_str(),
            ),
            (arn.as_str(), "", transition, result),
            "case {case:?}: the stored hook must carry the function it named and no role, got \
             {stored:?}"
        );
        // "No `RoleARN` member at all" is stronger than an empty one: the answer omits the
        // element for a hook that stands with no role.
        let member = described_member(&router, group, &hook).await;
        assert!(
            !member.contains("<RoleARN"),
            "case {case:?}: the answer must omit RoleARN for a hook that carries none, got \
             {member:?}"
        );
    }
}

/// RULE: a function the policy admits the invocation to is RUN once with the
/// `autoscaling:TEST_NOTIFICATION` document for the group whose hook names it — the service that
/// published it, the group and the account — and each group's document reaches its own function.
#[tokio::test]
async fn an_admitted_function_target_is_run_with_the_test_notification() {
    let (router, _engine) = emulator();
    let account = ::engine::emulator_account_id();

    // Two groups, each naming its OWN function: a document delivered for the wrong group, or to
    // the wrong function, fails a row.
    let mut wired: Vec<(String, String)> = Vec::new();
    for index in 0..2 {
        let case = "the delivery table";
        let group = format!("asg-hook-fn-delivery-{index}");
        let function = format!("asg-hook-delivery-fn-{index}");
        create_group(&router, &group).await;
        let arn = given_function(&router, case, &function).await;
        given_permission(
            &router,
            case,
            &function,
            INVOKE_ACTION,
            &service_linked_role_arn(),
        )
        .await;
        until_active(&router, case, &function).await;

        let (status, code, message) = put_hook(
            &router,
            &group,
            "to-the-function",
            &[
                p("LifecycleTransition", TRANSITIONS[index % 2]),
                p("NotificationTargetARN", arn),
                p("HeartbeatTimeout", "300"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "group {group:?}: the put naming a function must be served, got {status} {code:?}: \
             {message:?}"
        );
        wired.push((group, function));
    }

    for (group, function) in &wired {
        let case = group.as_str();
        let documents = until_delivered(&router, case, function).await;
        assert_eq!(
            documents.len(),
            1,
            "case {case:?}: the function {function:?} must be run once for the hook that was put, \
             got {documents:?}"
        );
        let document = &documents[0];
        for (member, key, wanted) in [
            ("the event", "Event", json!(TEST_NOTIFICATION)),
            ("the publishing service", "Service", json!(NOTIFICATION_SERVICE)),
            ("the group", "AutoScalingGroupName", json!(group)),
            ("the account", "AccountId", json!(account)),
        ] {
            let found = document.get(key).cloned().unwrap_or(Value::Null);
            assert_eq!(
                found, wanted,
                "case {case:?}: expected {member} at {key:?} to be {wanted}, got {found} in \
                 {document}"
            );
        }
    }
}
