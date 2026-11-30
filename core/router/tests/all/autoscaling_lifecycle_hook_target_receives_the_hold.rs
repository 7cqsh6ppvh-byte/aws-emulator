// SPDX-License-Identifier: CC0-1.0

//! A lifecycle hook's own NOTIFICATION TARGET receives the hold the hook took — through the
//! WHOLE mounted service set, the one `core/router/src/lib.rs` assembles for the binary.
//!
//! The RULE under test: **a lifecycle hook standing with a `NotificationTargetARN` receives one
//! message for EVERY hold its group takes at that hook's `LifecycleTransition` — not only the
//! `autoscaling:TEST_NOTIFICATION` the pair is proved by when the hook is put — and that message
//! carries the hold itself: the `LifecycleActionToken` a client completes the action with, the
//! group, the hook, the held instance, the transition, the hook's own `NotificationMetadata`, the
//! two ends of the move the hold stands inside, the account and the request; the instance stays in
//! that transition's wait state until the token the message carried is passed back through
//! `CompleteLifecycleAction`, and a hold is delivered only to the target of the hook whose
//! transition is being taken.**
//!
//! Why it matters: the notification and its token ARE the lifecycle hook. A client that
//! bootstraps, registers or drains an instance during the wait watches the hook's own queue or
//! topic rather than the event bus, so a hold that reaches the bus alone never wakes it and leaves
//! it with no token to complete the action with — the launch then hangs on the heartbeat or is
//! abandoned by the hook's `DefaultResult` without the client ever learning a hook fired.
//!
//! Five services have to agree for that to hold — Auto Scaling holds the instance and publishes,
//! Amazon EC2 holds the instance it names, IAM holds the role the publish is proved against,
//! Amazon SNS fans a topic target out, Amazon SQS holds what arrived — and the publish Auto
//! Scaling makes is an in-process call addressed the way a client's own `sqs`- or `sns`-scoped
//! call is addressed, so WHICH mounted model claims it is only decidable with every service
//! mounted. The sibling suite
//! [`crate::autoscaling_lifecycle_hook_actions`] pins the same hold as the EventBridge event
//! announcing it; what only this suite reaches is the hook's OWN target.
//!
//! The rows differ along what the rule generalises over: which service holds the target (an
//! Amazon SQS queue, an Amazon SNS topic a queue is subscribed to), whether the hook carries
//! notification metadata, and how many hooks of one group — each with its own target — hold the
//! same instance. The second test is the other half of the rule, over both transitions: the
//! target of the hook whose transition is taken receives the hold, and the target of the hook for
//! the other transition receives nothing for that move.
//!
//! Nothing here waits out a span: every wait polls for the CONDITION it is about — a message that
//! has arrived, an instance the group reports in a state — never for a duration.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::autoscaling_notification_reaches_its_subscribed_queue::{
    autoscaling, ec2, form_call, sqs,
};
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::{
    given_topic_with_subscriber, router, Grant,
};
use crate::query_wire::{element, is_minted_uuid, pairs_of};

/// The Region every request below is signed for, and the zone every group places its capacity in.
const REGION: &str = "us-west-2";
const ZONE: &str = "us-west-2a";

/// The API version IAM's query wire carries.
const IAM_VERSION: &str = "2010-05-08";

/// What the groups below launch from.
const TEMPLATE: &str = "hook-target-template";
const IMAGE_ID: &str = "ami-0abcdef1234567890";
const INSTANCE_TYPE: &str = "t3.micro";

/// The two transitions a hook can hold, from that member's own documentation: "to create a
/// lifecycle hook for scale-out events, specify autoscaling:EC2_INSTANCE_LAUNCHING… for scale-in
/// events, specify autoscaling:EC2_INSTANCE_TERMINATING"
/// (`PutLifecycleHookType$LifecycleTransition`). Spelled out here rather than imported from the
/// service crate, so a wrong constant in the implementation cannot make this suite pass.
const LAUNCHING: &str = "autoscaling:EC2_INSTANCE_LAUNCHING";
const TERMINATING: &str = "autoscaling:EC2_INSTANCE_TERMINATING";

/// The `Event` the message that PROVES a target carries, and which therefore is not a hold:
/// "test messages contain the following additional key-value pair: "Event":
/// "autoscaling:TEST_NOTIFICATION"" (`PutLifecycleHookType$NotificationTargetARN`).
const TEST_NOTIFICATION: &str = "autoscaling:TEST_NOTIFICATION";

/// The two wait states a held instance is reported in, and the state a launch that carried on
/// reaches — the model's own `LifecycleState` values, written out for the same reason.
const PENDING_WAIT: &str = "Pending:Wait";
const TERMINATING_WAIT: &str = "Terminating:Wait";
const IN_SERVICE: &str = "InService";

/// The two results a callback may carry (`LifecycleActionResult`).
const CONTINUE: &str = "CONTINUE";
const ABANDON: &str = "ABANDON";

/// How long a `LifecycleActionToken` is: `@length(min: 36, max: 36)` on the model's own
/// `LifecycleActionToken` shape.
const TOKEN_LENGTH: usize = 36;

/// How long an `AccountId` is: the twelve digits an Amazon Web Services account id has.
const ACCOUNT_ID_LENGTH: usize = 12;

/// The actions the delivery of a notification to each of the two targets is authorized by, from
/// those services' own action lists ("Actions defined by Amazon SQS", "Actions defined by Amazon
/// SNS") — what the hook's role has to allow for the pair to be usable.
const QUEUE_PUBLISH: &str = "sqs:SendMessage";
const TOPIC_PUBLISH: &str = "sns:Publish";

/// The two ends of the move a held LAUNCH stands inside, as the published document names them —
/// the instance is coming from Amazon EC2 into the group. A held termination names them the other
/// way round.
const ENDPOINT_EC2: &str = "EC2";
const ENDPOINT_GROUP: &str = "AutoScalingGroup";

/// The fixed text the published document names the publishing service by, as the Amazon EC2 Auto
/// Scaling User Guide's own lifecycle-notification example carries it (`"Service": "AWS Auto
/// Scaling"`).
const NOTIFYING_SERVICE: &str = "AWS Auto Scaling";

/// The `HeartbeatTimeout` every hook below is put with, inside the documented range ("the range
/// is from 30 to 7200 seconds", `PutLifecycleHookType$HeartbeatTimeout`): long enough that no
/// hold of this suite is ever resolved by its own deadline instead of by the token.
const HEARTBEAT_TIMEOUT: &str = "600";

/// How long a wait gives the condition it is about, and how often it looks again. Generous: what
/// is waited FOR is a condition on the emulator's own clock, and every wait ends as soon as it
/// holds.
const DEADLINE: Duration = Duration::from_secs(90);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Which service HOLDS a hook's notification target, which is the pair of things that follow from
/// it: the publish the hook's role has to allow, and how the message reaches a queue a client can
/// read it off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// An Amazon SQS queue, which receives the document as its message body.
    Queue,
    /// An Amazon SNS topic, which fans the document out to the queue subscribed to it.
    Topic,
}

/// One hook a row's group carries: its name, the service holding its target, and the
/// `NotificationMetadata` it carries — "additional information that you want to include any time
/// Amazon EC2 Auto Scaling sends a message to the notification target"
/// (`PutLifecycleHookType$NotificationMetadata`), which a hook that carries none adds nothing for.
#[derive(Debug, Clone, Copy)]
struct Hook {
    name: &'static str,
    target: Target,
    metadata: Option<&'static str>,
}

/// One row of the table.
struct Row {
    case: &'static str,
    hooks: &'static [Hook],
}

/// A hook that has been put, with the target it stands with and the queue a client reads that
/// target's messages off.
#[derive(Debug, Clone)]
struct StandingHook {
    hook: Hook,
    /// The url of the queue the hook's messages arrive on: the target itself for a queue target,
    /// and the subscriber for a topic target.
    url: String,
}

/// Create the queue `name` through Amazon SQS's own wire; answers its url and the ARN a hook
/// names it by, both as that service reports them.
async fn given_queue(router: &MultiServiceRouter, case: &str, name: &str) -> (String, String) {
    let created = sqs(
        router,
        case,
        REGION,
        "CreateQueue",
        &json!({"QueueName": name}),
    )
    .await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        REGION,
        "GetQueueAttributes",
        &json!({"QueueUrl": &url, "AttributeNames": ["QueueArn"]}),
    )
    .await;
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueArn in {attributes}"))
        .to_string();
    (url, arn)
}

/// Create the IAM role `role_name`, trusted by this service's own principal and allowing
/// `action` on `resource`; answers the ARN IAM ITSELF reports for it, which is the value a hook
/// names it by.
async fn given_role(
    router: &MultiServiceRouter,
    case: &str,
    role_name: &str,
    action: &str,
    resource: &str,
) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "autoscaling.amazonaws.com"},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = form_call(
        router,
        case,
        REGION,
        "iam",
        IAM_VERSION,
        "CreateRole",
        &[
            ("RoleName", role_name),
            ("AssumeRolePolicyDocument", &trust),
        ],
    )
    .await;
    let arn = element(&created, "Arn");
    assert!(
        !arn.is_empty(),
        "case {case:?}: CreateRole must report the role's ARN, got {created}"
    );
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{"Effect": "Allow", "Action": action, "Resource": resource}],
    })
    .to_string();
    form_call(
        router,
        case,
        REGION,
        "iam",
        IAM_VERSION,
        "PutRolePolicy",
        &[
            ("RoleName", role_name),
            ("PolicyName", "publish"),
            ("PolicyDocument", &document),
        ],
    )
    .await;
    arn
}

/// Create the launch template this suite's groups launch from.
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

/// Create the group `group` holding no capacity yet.
async fn given_group(router: &MultiServiceRouter, case: &str, group: &str) {
    autoscaling(
        router,
        case,
        REGION,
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
}

/// Put `hook` on `group` for `transition`, standing with a target of the service that hook names
/// and a role of this account that may publish to it; answers the hook and the queue a client
/// reads its messages off.
///
/// The target is PROVED by the call, so the test message it publishes is drained here: what a row
/// reads afterwards is what the group's own capacity change published.
async fn given_standing_hook(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    transition: &str,
    hook: Hook,
) -> StandingHook {
    let (target_arn, url, publish) = match hook.target {
        Target::Queue => {
            let (url, arn) = given_queue(router, case, hook.name).await;
            (arn, url, QUEUE_PUBLISH)
        }
        Target::Topic => {
            let (topic, url) =
                given_topic_with_subscriber(router, case, REGION, hook.name, Grant::Unscoped).await;
            (topic, url, TOPIC_PUBLISH)
        }
    };
    let role = given_role(router, case, hook.name, publish, &target_arn).await;
    let mut params: Vec<(&str, &str)> = vec![
        ("AutoScalingGroupName", group),
        ("LifecycleHookName", hook.name),
        ("LifecycleTransition", transition),
        ("NotificationTargetARN", &target_arn),
        ("RoleARN", &role),
        ("HeartbeatTimeout", HEARTBEAT_TIMEOUT),
        ("DefaultResult", ABANDON),
    ];
    if let Some(metadata) = hook.metadata {
        params.push(("NotificationMetadata", metadata));
    }
    autoscaling(router, case, REGION, "PutLifecycleHook", &params).await;

    // The hook reports both halves of the pair it now stands with, read back through the service
    // that owns it: the delivery below is made to the target this reader names.
    let described = autoscaling(
        router,
        case,
        REGION,
        "DescribeLifecycleHooks",
        &[("AutoScalingGroupName", group)],
    )
    .await;
    let targets = pairs_of(&described, "LifecycleHookName", "NotificationTargetARN");
    assert_eq!(
        targets.get(hook.name).map(String::as_str),
        Some(target_arn.as_str()),
        "case {case:?}: the stored hook must stand with the target it was put with, got \
         {targets:?}"
    );
    let roles = pairs_of(&described, "LifecycleHookName", "RoleARN");
    assert_eq!(
        roles.get(hook.name).map(String::as_str),
        Some(role.as_str()),
        "case {case:?}: the stored hook must stand with the role it was put with, got {roles:?}"
    );

    // Putting the hook proved the target by publishing to it, so that message is taken off before
    // a row reads what the group's own move published — and nothing else is owed yet, so anything
    // else that arrived with it is reported rather than passed over.
    let (proof, others) = awaited(router, case, &url, "Event", TEST_NOTIFICATION, 1).await;
    assert!(
        others.is_empty(),
        "case {case:?}: putting the hook {} owes its target the test message and nothing else, \
         got {others:?}",
        hook.name
    );
    assert_eq!(
        proof.len(),
        1,
        "case {case:?}: putting the hook {} must prove its target with one \
         {TEST_NOTIFICATION}, got {proof:?}",
        hook.name
    );
    assert_eq!(
        proof[0]["AutoScalingGroupName"],
        json!(group),
        "case {case:?}: the test message must name the group, got {}",
        proof[0]
    );
    StandingHook { hook, url }
}

/// Ask for `desired` capacity on the group.
async fn set_desired_capacity(router: &MultiServiceRouter, case: &str, group: &str, desired: i32) {
    autoscaling(
        router,
        case,
        REGION,
        "SetDesiredCapacity",
        &[
            ("AutoScalingGroupName", group),
            ("DesiredCapacity", &desired.to_string()),
        ],
    )
    .await;
}

/// Every document now waiting on the queue at `url`, taken off it.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        router,
        case,
        REGION,
        "ReceiveMessage",
        &json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
    )
    .await;
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut documents = Vec::with_capacity(messages.len());
    for message in &messages {
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                router,
                case,
                REGION,
                "DeleteMessage",
                &json!({"QueueUrl": url, "ReceiptHandle": handle}),
            )
            .await;
        }
        let body = message["Body"].as_str().unwrap_or_default();
        let carried: Value = serde_json::from_str(body).unwrap_or_else(|error| {
            panic!("case {case:?}: the body is not a JSON document ({error}): {body}")
        });
        documents.push(published_document(case, &carried));
    }
    documents
}

/// The document Auto Scaling published, out of whatever the queue carried it in: a message
/// published to a TOPIC reaches a queue subscribed to it inside the Amazon SNS envelope, whose
/// `Message` is the document itself, while a message published to a queue IS the document.
fn published_document(case: &str, carried: &Value) -> Value {
    match carried["Message"].as_str() {
        Some(inner) => serde_json::from_str(inner).unwrap_or_else(|error| {
            panic!("case {case:?}: the envelope's message is not a JSON document ({error}): {inner}")
        }),
        None => carried.clone(),
    }
}

/// Look at the queue at `url` until `wanted` documents carrying `value` under `member` have
/// arrived, or [`DEADLINE`] passes; answer EVERYTHING that arrived, so a leg can assert what was
/// published as well as what was not.
///
/// Nothing in this loop calls Auto Scaling, which is the point: a client that reacts to a
/// lifecycle hook through the hook's own target makes no further call to the service that
/// published.
async fn drained_until(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    member: &str,
    value: &str,
    wanted: usize,
) -> Vec<Value> {
    let deadline = Instant::now() + DEADLINE;
    let mut arrived: Vec<Value> = Vec::new();
    loop {
        arrived.extend(drain(router, case, url).await);
        let found = arrived
            .iter()
            .filter(|document| document[member] == json!(value))
            .count();
        if found >= wanted || Instant::now() >= deadline {
            return arrived;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Everything [`drained_until`] took off the queue, split into the documents carrying `value`
/// under `member` and everything else.
///
/// Split rather than filtered, so a message the target was never owed is reported by the leg that
/// read it instead of being passed over.
async fn awaited(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    member: &str,
    value: &str,
    wanted: usize,
) -> (Vec<Value>, Vec<Value>) {
    drained_until(router, case, url, member, value, wanted)
        .await
        .into_iter()
        .partition(|document| document[member] == json!(value))
}

/// The `LifecycleState` the service reports for each Auto Scaling instance of the account.
async fn reported_states(
    router: &MultiServiceRouter,
    case: &str,
) -> std::collections::BTreeMap<String, String> {
    let described = autoscaling(
        router,
        case,
        REGION,
        "DescribeAutoScalingInstances",
        &[],
    )
    .await;
    pairs_of(&described, "InstanceId", "LifecycleState")
}

/// Look at the service's own reader until it reports `expected` for `instance_id` — `None`
/// meaning it holds that instance no more — or [`DEADLINE`] passes.
async fn settles_at(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
    expected: Option<&str>,
) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let states = reported_states(router, case).await;
        if states.get(instance_id).map(String::as_str) == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the service must report {expected:?} for {instance_id}, got {states:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What a published hold has to say, beside the per-run values it mints.
struct Hold<'a> {
    group: &'a str,
    hook: Hook,
    transition: &'a str,
    origin: &'a str,
    destination: &'a str,
}

/// Assert `document` reports the hold `expected` describes, and answer the instance id and the
/// token it carries — the token being the only thing a client can complete the action with.
fn assert_hold(case: &str, document: &Value, expected: &Hold<'_>) -> (String, String) {
    for (member, value) in [
        ("AutoScalingGroupName", expected.group),
        ("LifecycleHookName", expected.hook.name),
        ("LifecycleTransition", expected.transition),
        ("Origin", expected.origin),
        ("Destination", expected.destination),
        ("Service", NOTIFYING_SERVICE),
    ] {
        assert_eq!(
            document[member],
            json!(value),
            "case {case:?}: expected {member} {value:?} in the hold, got {document}"
        );
    }
    assert_eq!(
        document["NotificationMetadata"].as_str(),
        expected.hook.metadata,
        "case {case:?}: expected the hook's own notification metadata {:?}, got {document}",
        expected.hook.metadata
    );
    let instance_id = document["EC2InstanceId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        instance_id.starts_with("i-")
            && instance_id.len() > 2
            && instance_id[2..]
                .bytes()
                .all(|digit| digit.is_ascii_hexdigit()),
        "case {case:?}: the hold must name the held instance as Amazon EC2 ids are formed, got \
         {document}"
    );
    let token = document["LifecycleActionToken"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        token.chars().count(),
        TOKEN_LENGTH,
        "case {case:?}: the token must be {TOKEN_LENGTH} characters, got {token:?}"
    );
    assert!(
        is_minted_uuid(&token),
        "case {case:?}: the token must be the uuid shape the member is modelled as, got {token:?}"
    );
    let account = document["AccountId"].as_str().unwrap_or_default();
    assert!(
        account.len() == ACCOUNT_ID_LENGTH && account.bytes().all(|digit| digit.is_ascii_digit()),
        "case {case:?}: the hold must name the account as an account id, got {document}"
    );
    assert!(
        is_minted_uuid(document["RequestId"].as_str().unwrap_or_default()),
        "case {case:?}: the hold must name the request that produced it, got {document}"
    );
    let time = document["Time"].as_str().unwrap_or_default();
    assert!(
        time.contains('T') && time.ends_with('Z'),
        "case {case:?}: the hold must state its instant as UTC date-time text, got {document}"
    );
    (instance_id, token)
}

/// Complete the action `token` addresses with `result`.
async fn complete(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    hook: &str,
    token: &str,
    result: &str,
) {
    autoscaling(
        router,
        case,
        REGION,
        "CompleteLifecycleAction",
        &[
            ("AutoScalingGroupName", group),
            ("LifecycleHookName", hook),
            ("LifecycleActionToken", token),
            ("LifecycleActionResult", result),
        ],
    )
    .await;
}

/// THE RULE over a held LAUNCH: every notification target of the group receives the hold its own
/// hook took, and the token that message carried releases the instance.
#[tokio::test]
async fn a_launch_hold_reaches_the_notification_target_of_every_hook_that_took_it() {
    let rows: &[Row] = &[
        Row {
            case: "a queue target, the hook carrying no metadata",
            hooks: &[Hook {
                name: "to-queue",
                target: Target::Queue,
                metadata: None,
            }],
        },
        Row {
            case: "a queue target, the hook carrying notification metadata",
            hooks: &[Hook {
                name: "to-queue-with-metadata",
                target: Target::Queue,
                metadata: Some("{\"stage\":\"bootstrap\"}"),
            }],
        },
        Row {
            case: "a topic target, fanned out to the queue subscribed to it",
            hooks: &[Hook {
                name: "to-topic",
                target: Target::Topic,
                metadata: Some("drain=true"),
            }],
        },
        Row {
            case: "two hooks of one group, each with its own target",
            hooks: &[
                Hook {
                    name: "to-queue-first",
                    target: Target::Queue,
                    metadata: None,
                },
                Hook {
                    name: "to-topic-second",
                    target: Target::Topic,
                    metadata: Some("second=true"),
                },
            ],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        // A fresh emulator per row, so one row's group, hooks and targets cannot decide another's.
        let router = router();
        given_launch_template(&router, case).await;
        let group = format!("held-launch-{index}");
        given_group(&router, case, &group).await;
        let mut standing: Vec<StandingHook> = Vec::new();
        for hook in row.hooks {
            standing.push(given_standing_hook(&router, case, &group, LAUNCHING, *hook).await);
        }

        set_desired_capacity(&router, case, &group, 1).await;

        // One hold per hook, each delivered to THAT hook's own target.
        let mut held: Vec<(Hook, String, String)> = Vec::new();
        for standing_hook in &standing {
            let (holds, others) = awaited(
                &router,
                case,
                &standing_hook.url,
                "LifecycleTransition",
                LAUNCHING,
                1,
            )
            .await;
            assert!(
                others.is_empty(),
                "case {case:?}: the target of {} is owed the hold and nothing else, got \
                 {others:?}",
                standing_hook.hook.name
            );
            assert_eq!(
                holds.len(),
                1,
                "case {case:?}: the target of {} must receive exactly one hold, got {holds:?}",
                standing_hook.hook.name
            );
            let (instance_id, token) = assert_hold(
                case,
                &holds[0],
                &Hold {
                    group: &group,
                    hook: standing_hook.hook,
                    transition: LAUNCHING,
                    origin: ENDPOINT_EC2,
                    destination: ENDPOINT_GROUP,
                },
            );
            held.push((standing_hook.hook, instance_id, token));
        }
        let instance_id = held[0].1.clone();
        assert!(
            held.iter().all(|(_, id, _)| *id == instance_id),
            "case {case:?}: every hook of one transition holds the SAME instance, got {held:?}"
        );
        let tokens: BTreeSet<&str> = held.iter().map(|(_, _, token)| token.as_str()).collect();
        assert_eq!(
            tokens.len(),
            held.len(),
            "case {case:?}: each hold is reported with its own token, got {held:?}"
        );

        // The instance the holds name is the one the service itself reports waiting.
        settles_at(&router, case, &instance_id, Some(PENDING_WAIT)).await;

        // And the token each message carried is what releases it.
        for (hook, _, token) in &held {
            complete(&router, case, &group, hook.name, token, CONTINUE).await;
        }
        settles_at(&router, case, &instance_id, Some(IN_SERVICE)).await;

        // ONE message per hold and no other: a target that received a second copy of the hold,
        // or anything else for a launch that has now come into service, is a target told twice.
        for standing_hook in &standing {
            let afterwards = drain(&router, case, &standing_hook.url).await;
            assert!(
                afterwards.is_empty(),
                "case {case:?}: the target of {} must receive one message per hold and no \
                 other, got {afterwards:?}",
                standing_hook.hook.name
            );
        }
    }
}

/// THE OTHER HALF of the rule, over both transitions: a hold reaches the target of the hook whose
/// transition is being taken, and the target of the hook for the other transition receives
/// nothing for that move.
#[tokio::test]
async fn a_hold_reaches_only_the_target_of_the_hook_whose_transition_is_taken() {
    let case = "one group holding a launch hook and a termination hook, each with its own queue";
    let router = router();
    given_launch_template(&router, case).await;
    let group = "held-both-transitions";
    given_group(&router, case, group).await;
    let on_launch = Hook {
        name: "on-launch",
        target: Target::Queue,
        metadata: Some("bootstrap"),
    };
    let on_terminate = Hook {
        name: "on-terminate",
        target: Target::Queue,
        metadata: None,
    };
    let launching = given_standing_hook(&router, case, group, LAUNCHING, on_launch).await;
    let terminating = given_standing_hook(&router, case, group, TERMINATING, on_terminate).await;

    // The scale-out is held by the LAUNCH hook alone.
    set_desired_capacity(&router, case, group, 1).await;
    let (launched, besides) = awaited(
        &router,
        case,
        &launching.url,
        "LifecycleTransition",
        LAUNCHING,
        1,
    )
    .await;
    assert!(
        besides.is_empty(),
        "case {case:?}: the launch hook's target is owed the hold and nothing else, got \
         {besides:?}"
    );
    assert_eq!(
        launched.len(),
        1,
        "case {case:?}: the launch hook's target must receive exactly one hold, got {launched:?}"
    );
    let (instance_id, launch_token) = assert_hold(
        case,
        &launched[0],
        &Hold {
            group,
            hook: on_launch,
            transition: LAUNCHING,
            origin: ENDPOINT_EC2,
            destination: ENDPOINT_GROUP,
        },
    );
    let idle = drain(&router, case, &terminating.url).await;
    assert!(
        idle.is_empty(),
        "case {case:?}: the termination hook's target is told nothing about a launch, got {idle:?}"
    );
    settles_at(&router, case, &instance_id, Some(PENDING_WAIT)).await;
    complete(&router, case, group, on_launch.name, &launch_token, CONTINUE).await;
    settles_at(&router, case, &instance_id, Some(IN_SERVICE)).await;

    // And the scale-in is held by the TERMINATION hook alone, which names the move the other way
    // round: the instance is going back to Amazon EC2.
    set_desired_capacity(&router, case, group, 0).await;
    let (terminated, besides) = awaited(
        &router,
        case,
        &terminating.url,
        "LifecycleTransition",
        TERMINATING,
        1,
    )
    .await;
    assert!(
        besides.is_empty(),
        "case {case:?}: the termination hook's target is owed the hold and nothing else, got \
         {besides:?}"
    );
    assert_eq!(
        terminated.len(),
        1,
        "case {case:?}: the termination hook's target must receive exactly one hold, got \
         {terminated:?}"
    );
    let (terminating_instance, terminate_token) = assert_hold(
        case,
        &terminated[0],
        &Hold {
            group,
            hook: on_terminate,
            transition: TERMINATING,
            origin: ENDPOINT_GROUP,
            destination: ENDPOINT_EC2,
        },
    );
    assert_eq!(
        terminating_instance, instance_id,
        "case {case:?}: the scale-in holds the instance the group held, got \
         {terminating_instance} for {instance_id}"
    );
    let quiet = drain(&router, case, &launching.url).await;
    assert!(
        quiet.is_empty(),
        "case {case:?}: the launch hook's target is told nothing about a termination, got {quiet:?}"
    );
    settles_at(&router, case, &instance_id, Some(TERMINATING_WAIT)).await;
    complete(
        &router,
        case,
        group,
        on_terminate.name,
        &terminate_token,
        CONTINUE,
    )
    .await;
    settles_at(&router, case, &instance_id, None).await;
}
