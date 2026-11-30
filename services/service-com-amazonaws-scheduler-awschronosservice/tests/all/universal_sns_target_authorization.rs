// SPDX-License-Identifier: CC0-1.0

//! A UNIVERSAL target naming an Amazon SNS operation: the call is made UNDER the
//! schedule's execution role, so the role's own permissions decide it. End to end over the
//! wire through the real `MultiServiceRouter`, with Amazon SNS, Amazon SQS and IAM mounted
//! beside EventBridge Scheduler on ONE engine — so each outcome is asserted where a client
//! observes it: in the state of the topic the call acts on, and on the schedule's
//! dead-letter queue.
//!
//! RULE: a universal target names the CALL itself
//! (`arn:<partition>:scheduler:::aws-sdk:<service>:<operation>`), and at each occurrence
//! that call is made under `Target.RoleArn` with `Target.Input` as the operation's own
//! request. It is therefore subject to the IAM action that operation publishes, over the
//! resource its REQUEST names — for Amazon SNS, the topic its `TopicArn` or its
//! `ResourceArn` names — so a role that holds another action of the same service, but not
//! this one, has the call withheld: nothing of it reaches the topic, and the occurrence is
//! dead-lettered.
//!
//! RULE: the `ERROR_CODE` a withheld call is reported under is the code the service that
//! would have answered it names such a refusal by. EVERY Amazon SNS operation models
//! `AuthorizationErrorException` — "indicates that the user has been denied access to the
//! requested resource", HTTP 403 under the query code `AuthorizationError` — so that is
//! the code, never a service fault, and the `ERROR_MESSAGE` is AWS's authorization
//! sentence naming the session the role was assumed under, the action as Amazon SNS words
//! it (`SNS:<OperationName>`) and the topic.
//!
//! The rows span the class rather than one recorded case: they differ along the OPERATION
//! the universal target names, along the member its request names the topic by
//! (`ResourceArn` and `TopicArn`), along the shape of its request (a list of structures
//! beside scalars, and scalars alone), and along what the execution role holds instead of
//! the call. The last two cases are the other half of the rule: a role that DOES hold the
//! action has its call made, which is read where Amazon SNS holds the effect.
//!
//! Nothing here waits for a fixed span: each wait watches for the CONDITION it expects
//! until a generous deadline, and nothing is asserted about how long anything took.

use std::time::{Duration, Instant};

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::dead_letter_delivery::{body_document, messages_once, received};
use crate::schedule_invocation::{
    at_expression_body, given_execution_role_granting, given_queue, scheduler, seconds_from_now,
    POLL_INTERVAL,
};
use crate::sns_target_harness::{emulator_with_sns, given_topic, topic_attribute, topic_tags};
use crate::wire_harness::account_id;

/// How long a wait watches for what it expects. Every schedule below states its one
/// occurrence [`OCCURRENCE_IN`] seconds ahead, so this is room for the clock's tick, the
/// withheld call and the dead-letter delivery rather than a latency expectation.
const PATIENCE: Duration = Duration::from_secs(90);

/// How long a check of an ABSENCE keeps looking, so anything this emulator would have done
/// has had its chance. Nothing is asserted about how long anything took.
const QUIET_WINDOW: Duration = Duration::from_secs(10);

/// How far ahead of the clock every schedule below states its one occurrence.
const OCCURRENCE_IN: u64 = 6;

/// The IAM action the delivery of a dead-letter message is authorized by.
const SEND_MESSAGE: &str = "sqs:SendMessage";

/// The action the rows' roles hold INSTEAD of the call: a role that may publish to the
/// topic and do nothing else to it.
const PUBLISH: &str = "sns:Publish";

/// The code every Amazon SNS operation answers a call its caller is not authorized to
/// make with — its own modelled `AuthorizationErrorException`, whose query code an SDK
/// surfaces.
const AUTHORIZATION_ERROR: &str = "AuthorizationError";

/// The tag a `tagResource` row writes.
const TAG_KEY: &str = "owner";
/// See [`TAG_KEY`].
const TAG_VALUE: &str = "nightly";

/// The attribute a `setTopicAttributes` row writes, and the value it writes.
const DISPLAY_NAME_ATTRIBUTE: &str = "DisplayName";
/// See [`DISPLAY_NAME_ATTRIBUTE`].
const DISPLAY_NAME: &str = "set-by-the-schedule";

/// What the row expects of its occurrence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The role does not hold the call's own action: it is withheld and dead-lettered, and
    /// the topic is left as it was.
    Withheld,
    /// The role holds it: the call is made, and the topic carries its effect.
    Performed,
}

/// One row of the table.
struct Row {
    case: &'static str,
    /// The operation field of the target's ARN, in the lowerCamelCase the AWS SDK family
    /// names an operation in.
    operation: &'static str,
    /// The IAM action that operation publishes, as Amazon SNS words it in a refusal.
    action: &'static str,
    /// The action the role holds, beside the write to its dead-letter queue.
    holds: &'static str,
    expected: Expected,
}

const ROWS: &[Row] = &[
    Row {
        case: "a tag write whose role may only publish",
        operation: "tagResource",
        action: "SNS:TagResource",
        holds: PUBLISH,
        expected: Expected::Withheld,
    },
    Row {
        case: "an attribute write whose role may only publish",
        operation: "setTopicAttributes",
        action: "SNS:SetTopicAttributes",
        holds: PUBLISH,
        expected: Expected::Withheld,
    },
    Row {
        case: "an attribute write whose role holds that very action",
        operation: "setTopicAttributes",
        action: "SNS:SetTopicAttributes",
        holds: "sns:SetTopicAttributes",
        expected: Expected::Performed,
    },
    Row {
        case: "a tag write whose role holds that very action",
        operation: "tagResource",
        action: "SNS:TagResource",
        holds: "sns:TagResource",
        expected: Expected::Performed,
    },
];

impl Row {
    /// The request `Target.Input` carries: the operation's own request, naming the topic by
    /// the member that operation takes it under.
    fn input(&self, topic_arn: &str) -> String {
        match self.operation {
            "tagResource" => json!({
                "ResourceArn": topic_arn,
                "Tags": [{ "Key": TAG_KEY, "Value": TAG_VALUE }],
            }),
            _ => json!({
                "TopicArn": topic_arn,
                "AttributeName": DISPLAY_NAME_ATTRIBUTE,
                "AttributeValue": DISPLAY_NAME,
            }),
        }
        .to_string()
    }
}

/// What one row left behind, read once its occurrence has passed.
struct Prepared<'row> {
    row: &'row Row,
    topic_arn: String,
    dead_letter_url: String,
    input: String,
    target: String,
    role_name: String,
}

/// Every row: a universal Amazon SNS call its role does not hold the action for is
/// withheld, reported under that service's own authorization code, and leaves the topic
/// untouched — while the row whose role holds the action has its call made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_universal_sns_call_is_decided_by_the_execution_roles_permissions() {
    let emulator = emulator_with_sns();
    let mut prepared: Vec<Prepared<'_>> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let topic_arn = given_topic(&emulator, case, &format!("universal-topic-{index}")).await;
        let (dead_letter_url, dead_letter_arn) =
            given_queue(&emulator, case, &format!("universal-sns-dlq-{index}")).await;
        let role_name = format!("universal-sns-role-{index}");
        let role = given_execution_role_granting(
            &emulator,
            case,
            &role_name,
            &[
                (row.holds, topic_arn.as_str()),
                (SEND_MESSAGE, dead_letter_arn.as_str()),
            ],
        )
        .await;
        let input = row.input(&topic_arn);
        let target = format!("arn:aws:scheduler:::aws-sdk:sns:{}", row.operation);
        let (status, created) = scheduler(
            &emulator,
            "POST",
            &format!("/schedules/universal-sns-{index}"),
            Some(json!({
                "ScheduleExpression": format!("at({})", at_expression_body(seconds_from_now(OCCURRENCE_IN))),
                "ScheduleExpressionTimezone": "UTC",
                "FlexibleTimeWindow": { "Mode": "OFF" },
                "State": "ENABLED",
                "Target": {
                    "Arn": target,
                    "RoleArn": role,
                    "Input": input,
                    // A refusal of the call is the invocation's last attempt whatever the
                    // policy admits; it is stated all the same, so the report is of an
                    // invocation that retried nothing.
                    "RetryPolicy": { "MaximumRetryAttempts": 0 },
                    "DeadLetterConfig": { "Arn": dead_letter_arn },
                },
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateSchedule answered {status} {created}"
        );
        prepared.push(Prepared {
            row,
            topic_arn,
            dead_letter_url,
            input,
            target,
            role_name,
        });
    }

    for entry in &prepared {
        let case = entry.row.case;
        match entry.row.expected {
            Expected::Withheld => {
                let reported =
                    messages_once(&emulator, &entry.dead_letter_url, 1, PATIENCE).await;
                let message = reported.first().unwrap_or_else(|| {
                    panic!("case {case:?}: nothing reached the dead-letter queue of {:?}", entry.target)
                });
                // The body is the request the attempt would have made, which for a
                // universal target IS `Target.Input`.
                let expected: serde_json::Value =
                    serde_json::from_str(&entry.input).expect("the row's Input is JSON");
                assert_eq!(
                    body_document(message),
                    expected,
                    "case {case:?}: expected the dead-lettered request {expected}, got {message}"
                );
                let attribute = |name: &str| {
                    message["MessageAttributes"][name]["StringValue"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                };
                assert_eq!(
                    attribute("ERROR_CODE"),
                    AUTHORIZATION_ERROR,
                    "case {case:?}: expected Amazon SNS's own refusal code, got {message}"
                );
                assert_eq!(
                    attribute("TARGET_ARN"),
                    entry.target,
                    "case {case:?}: expected the universal target to be reported, got {message}"
                );
                assert_eq!(
                    attribute("RETRY_ATTEMPTS"),
                    "0",
                    "case {case:?}: expected no retry to be reported, got {message}"
                );
                // AWS's authorization sentence: the session the execution role was assumed
                // under, the action as Amazon SNS words it, and the topic the request
                // named.
                let detail = attribute("ERROR_MESSAGE");
                let session = attribute("EXECUTION_ID").replace('-', "");
                let expected = format!(
                    "User: arn:aws:sts::{account}:assumed-role/{role}/{session} is not authorized \
                     to perform: {action} on resource: {topic} because no identity-based policy \
                     allows the {action} action",
                    account = account_id(),
                    role = entry.role_name,
                    action = entry.row.action,
                    topic = entry.topic_arn,
                );
                assert_eq!(
                    detail, expected,
                    "case {case:?}: expected the refusal {expected:?}, got {detail:?}"
                );
                // Nothing the call would have done happened: the topic carries neither the
                // tag nor the attribute.
                let held = topic_tags(&emulator, case, &entry.topic_arn).await;
                assert!(
                    !held.contains_key(TAG_KEY),
                    "case {case:?}: expected the withheld call to leave the topic's tags alone, \
                     got {held:?}"
                );
                assert_ne!(
                    display_name(&emulator, case, &entry.topic_arn).await,
                    DISPLAY_NAME,
                    "case {case:?}: expected the withheld call to leave the topic's attributes \
                     alone"
                );
            }
            Expected::Performed => {
                // The call the occurrence made is the one Amazon SNS performed, read
                // through that service's own reader.
                let deadline = Instant::now() + PATIENCE;
                loop {
                    if performed(&emulator, case, entry.row, &entry.topic_arn).await {
                        break;
                    }
                    if Instant::now() >= deadline {
                        let reported = received(&emulator, &entry.dead_letter_url).await;
                        panic!(
                            "case {case:?}: expected the universal call to reach the topic {:?}; \
                             the dead-letter queue holds {reported:?}",
                            entry.topic_arn
                        );
                    }
                    tokio::time::sleep(POLL_INTERVAL).await;
                }
                // A call that was made is not reported: nothing reaches the dead-letter
                // queue inside the window.
                let deadline = Instant::now() + QUIET_WINDOW;
                while Instant::now() < deadline {
                    let held = received(&emulator, &entry.dead_letter_url).await;
                    assert!(
                        held.is_empty(),
                        "case {case:?}: expected nothing on the dead-letter queue, got {held:?}"
                    );
                    tokio::time::sleep(POLL_INTERVAL).await;
                }
            }
        }
    }
}

/// Whether the effect the row's own call has is there, read through Amazon SNS's own
/// reader: the tag the tag write adds, or the attribute the attribute write sets.
async fn performed(
    router: &MultiServiceRouter,
    case: &str,
    row: &Row,
    topic_arn: &str,
) -> bool {
    match row.operation {
        "tagResource" => {
            topic_tags(router, case, topic_arn).await.get(TAG_KEY)
                == Some(&TAG_VALUE.to_string())
        }
        _ => display_name(router, case, topic_arn).await == DISPLAY_NAME,
    }
}

/// The `DisplayName` the topic `topic_arn` carries, as `GetTopicAttributes` reports it.
async fn display_name(router: &MultiServiceRouter, case: &str, topic_arn: &str) -> String {
    topic_attribute(router, case, topic_arn, DISPLAY_NAME_ATTRIBUTE).await
}
