// SPDX-License-Identifier: CC0-1.0

//! A schedule whose occurrence the TARGET's own resource-based policy denies: end to end
//! over the wire through the real `MultiServiceRouter`, with Amazon SNS, Amazon SQS and
//! IAM mounted beside EventBridge Scheduler on ONE engine — so the denial is asserted
//! where a client observes it, on the schedule's dead-letter queue and in the state of the
//! destination the occurrence was for.
//!
//! RULE: an occurrence's call is made under `Target.RoleArn`, so it is authorized against
//! the documents in force on the resource it acts on BESIDE the identity-based policies in
//! force on that role: an explicit `Deny` about the call in the resource's own
//! resource-based policy withholds it however freely the role's identity policy grants the
//! action. A withheld occurrence delivers nothing, is dead-lettered to the queue
//! `Target.DeadLetterConfig.Arn` names under the error code the destination's own service
//! answers an unauthorized call with, and carries AWS's authorization sentence for an
//! explicit deny in a resource-based policy — naming the session the execution role was
//! assumed under, the action as that service words it and the resource. A TWIN schedule
//! whose role the same document does not deny delivers.
//!
//! The rows span the class rather than one recorded case: they differ along the KIND of
//! destination whose own document denies the call (an Amazon SNS topic, whose policy is its
//! `Policy` attribute, and an Amazon SQS queue, whose policy is the queue attribute of that
//! name), and so along the action denied and the code the refusal is reported under.
//!
//! Nothing here waits for a fixed span: each wait watches for the CONDITION it expects
//! until a generous deadline, and nothing is asserted about how long anything took.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::dead_letter_delivery::{messages_once, received, QUEUE_ACCESS_DENIED};
use crate::schedule_invocation::{
    at_expression_body, bodies, given_execution_role_granting, given_queue, scheduler, sqs,
    seconds_from_now, POLL_INTERVAL,
};
use crate::sns_target_harness::{
    emulator_with_sns, given_topic, given_topic_subscriber, set_topic_policy,
};
use crate::wire_harness::account_id;

/// How long a wait watches for what it expects. Every schedule below states its one
/// occurrence [`OCCURRENCE_IN`] seconds ahead, so this is room for the clock's tick, the
/// withheld call and the dead-letter delivery rather than a latency expectation.
const PATIENCE: Duration = Duration::from_secs(90);

/// How long a check of an ABSENCE keeps looking, so a delivery this emulator would have
/// made has had its chance. Nothing is asserted about how long anything took.
const QUIET_WINDOW: Duration = Duration::from_secs(10);

/// How far ahead of the clock every schedule below states its one occurrence.
const OCCURRENCE_IN: u64 = 6;

/// The IAM action the delivery of a dead-letter message is authorized by.
const SEND_MESSAGE: &str = "sqs:SendMessage";

/// The action an Amazon SNS topic's invocation is authorized by, and the way that service
/// words it in a refusal of its own: "an SNS action is `SNS:<OperationName>`".
const PUBLISH: &str = "sns:Publish";
/// See [`PUBLISH`].
const REPORTED_PUBLISH: &str = "SNS:Publish";

/// The way Amazon SQS words the action it refused: that service names an action case-folded
/// throughout.
const REPORTED_SEND_MESSAGE: &str = "sqs:sendmessage";

/// The code Amazon SNS answers a call its documents do not permit — its own modelled
/// `AuthorizationErrorException`, whose query code an SDK surfaces.
const TOPIC_AUTHORIZATION_ERROR: &str = "AuthorizationError";

/// The reason clause IAM words a refusal by an explicit deny in a resource-based policy
/// with.
const EXPLICIT_DENY: &str = "with an explicit deny in a resource-based policy";

/// Which kind of destination a row's schedule is pointed at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// An Amazon SNS topic, with a queue subscribed to it: the payload reaches that
    /// subscriber, and the topic's own `Policy` is the document in force on the publish.
    Topic,
    /// An Amazon SQS queue: the payload reaches the queue itself, and the queue's own
    /// `Policy` attribute is the document in force on the send.
    Queue,
}

/// One row of the denial table.
struct Row {
    case: &'static str,
    kind: Kind,
    /// The IAM action the row's invocation is authorized by, which is the action its
    /// destination's document denies.
    action: &'static str,
    /// The action as the refusal names it.
    reported_action: &'static str,
    /// The error code a report of the withheld call carries.
    code: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a topic whose policy denies the barred role the publish",
        kind: Kind::Topic,
        action: PUBLISH,
        reported_action: REPORTED_PUBLISH,
        code: TOPIC_AUTHORIZATION_ERROR,
    },
    Row {
        case: "a queue whose policy denies the barred role the send",
        kind: Kind::Queue,
        action: SEND_MESSAGE,
        reported_action: REPORTED_SEND_MESSAGE,
        code: QUEUE_ACCESS_DENIED,
    },
];

/// What one row left behind, read once its occurrence has passed.
struct Prepared<'row> {
    row: &'row Row,
    /// The queue the row's payload reaches when it is delivered: the target itself for a
    /// queue target, the topic's subscriber for a topic target.
    inbox_url: String,
    /// The ARN of the destination the documents are in force on.
    destination: String,
    /// The dead-letter queue of the schedule the document denies, and the schedule the
    /// same document permits.
    barred_dead_letter_url: String,
    permitted_dead_letter_url: String,
    /// The name of the barred schedule's role, which its session is named after.
    barred_role_name: String,
    /// The name of the twin schedule the destination's document permits, which its
    /// payload names.
    permitted_schedule: String,
}

/// The document a row writes on its destination: every principal of this account may take
/// the action, EXCEPT the barred role, which is denied it outright.
fn policy_denying(action: &str, resource: &str, barred_role: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Sid": "AllowThisAccount",
                "Effect": "Allow",
                "Principal": { "AWS": format!("arn:aws:iam::{}:root", account_id()) },
                "Action": action,
                "Resource": resource,
            },
            {
                "Sid": "DenyTheBarredRole",
                "Effect": "Deny",
                "Principal": { "AWS": barred_role },
                "Action": action,
                "Resource": resource,
            },
        ],
    })
    .to_string()
}

/// Every row: the occurrence of the schedule the destination's own document denies is
/// withheld and dead-lettered, nothing of it reaches the destination, and the twin
/// schedule the same document permits delivers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resource_policy_deny_withholds_a_permitted_roles_occurrence() {
    let emulator = emulator_with_sns();
    let mut prepared: Vec<Prepared<'_>> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let (inbox_url, inbox_arn) =
            given_queue(&emulator, case, &format!("policy-inbox-{index}")).await;
        let destination = match row.kind {
            Kind::Queue => inbox_arn.clone(),
            Kind::Topic => {
                let topic = given_topic(&emulator, case, &format!("policy-topic-{index}")).await;
                given_topic_subscriber(&emulator, case, &topic, &inbox_url, &inbox_arn).await;
                topic
            }
        };
        let (barred_dead_letter_url, barred_dead_letter_arn) =
            given_queue(&emulator, case, &format!("policy-barred-dlq-{index}")).await;
        let (permitted_dead_letter_url, permitted_dead_letter_arn) =
            given_queue(&emulator, case, &format!("policy-permitted-dlq-{index}")).await;
        // TWO roles, each granted exactly the same two things: the action on the
        // destination and the write to its own dead-letter queue. Only the destination's
        // own document tells them apart.
        let barred_role_name = format!("policy-barred-role-{index}");
        let barred_role = given_execution_role_granting(
            &emulator,
            case,
            &barred_role_name,
            &[
                (row.action, destination.as_str()),
                (SEND_MESSAGE, barred_dead_letter_arn.as_str()),
            ],
        )
        .await;
        let permitted_role = given_execution_role_granting(
            &emulator,
            case,
            &format!("policy-permitted-role-{index}"),
            &[
                (row.action, destination.as_str()),
                (SEND_MESSAGE, permitted_dead_letter_arn.as_str()),
            ],
        )
        .await;
        let policy = policy_denying(row.action, &destination, &barred_role);
        match row.kind {
            Kind::Topic => set_topic_policy(&emulator, case, &destination, &policy).await,
            Kind::Queue => {
                let (status, written) = sqs(
                    &emulator,
                    "SetQueueAttributes",
                    &json!({ "QueueUrl": inbox_url, "Attributes": { "Policy": policy } }),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: SetQueueAttributes answered {status} {written}"
                );
            }
        }
        let occurrence = seconds_from_now(OCCURRENCE_IN);
        let permitted_schedule = format!("policy-permitted-{index}");
        for (name, role, dead_letter) in [
            (
                format!("policy-barred-{index}"),
                &barred_role,
                &barred_dead_letter_arn,
            ),
            (
                permitted_schedule.clone(),
                &permitted_role,
                &permitted_dead_letter_arn,
            ),
        ] {
            let (status, created) = scheduler(
                &emulator,
                "POST",
                &format!("/schedules/{name}"),
                Some(json!({
                    "ScheduleExpression": format!("at({})", at_expression_body(occurrence)),
                    "ScheduleExpressionTimezone": "UTC",
                    "FlexibleTimeWindow": { "Mode": "OFF" },
                    "State": "ENABLED",
                    "Target": {
                        "Arn": destination,
                        "RoleArn": role,
                        "Input": json!({ "schedule": name }).to_string(),
                        // A refusal of the call is the invocation's last attempt whatever
                        // the policy admits; it is stated all the same, so the report is
                        // of an invocation that retried nothing.
                        "RetryPolicy": { "MaximumRetryAttempts": 0 },
                        "DeadLetterConfig": { "Arn": dead_letter },
                    },
                })),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: CreateSchedule answered {status} {created}"
            );
        }
        prepared.push(Prepared {
            row,
            inbox_url,
            destination,
            barred_dead_letter_url,
            permitted_dead_letter_url,
            barred_role_name,
            permitted_schedule,
        });
    }

    for entry in &prepared {
        let case = entry.row.case;
        // The twin the document permits delivered: its payload is on the destination's
        // inbox, and it is the ONLY payload there.
        let delivered = delivered_once(&emulator, case, &entry.inbox_url).await;
        assert_eq!(
            delivered.len(),
            1,
            "case {case:?}: expected only the permitted schedule's payload, got {delivered:?}"
        );
        let body: Value =
            serde_json::from_str(&delivered[0]).unwrap_or(Value::String(delivered[0].clone()));
        assert_eq!(
            body["schedule"],
            json!(entry.permitted_schedule),
            "case {case:?}: expected the permitted schedule's own payload, got {body}"
        );
        // The barred schedule's occurrence was withheld and reported: ONE event, under the
        // code the destination's own service answers an unauthorized call with.
        let reported = messages_once(&emulator, &entry.barred_dead_letter_url, 1, PATIENCE).await;
        let message = reported.first().unwrap_or_else(|| {
            panic!("case {case:?}: nothing reached the barred schedule's dead-letter queue")
        });
        let attribute = |name: &str| {
            message["MessageAttributes"][name]["StringValue"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
        assert_eq!(
            attribute("ERROR_CODE"),
            entry.row.code,
            "case {case:?}: expected the destination's own refusal code, got {message}"
        );
        assert_eq!(
            attribute("TARGET_ARN"),
            entry.destination,
            "case {case:?}: expected the target to be reported, got {message}"
        );
        assert_eq!(
            attribute("RETRY_ATTEMPTS"),
            "0",
            "case {case:?}: expected no retry to be reported, got {message}"
        );
        // AWS's authorization sentence for an explicit deny in a resource-based policy:
        // the session the execution role was assumed under, the action as the destination's
        // own service words it, the resource, and the clause naming that document.
        let detail = attribute("ERROR_MESSAGE");
        let session = attribute("EXECUTION_ID").replace('-', "");
        let expected = format!(
            "User: arn:aws:sts::{account}:assumed-role/{role}/{session} is not authorized to \
             perform: {action} on resource: {resource} {EXPLICIT_DENY}",
            account = account_id(),
            role = entry.barred_role_name,
            action = entry.row.reported_action,
            resource = entry.destination,
        );
        assert_eq!(
            detail, expected,
            "case {case:?}: expected the refusal {expected:?}, got {detail:?}"
        );
        // Nothing else happened: the permitted schedule dead-lettered nothing, the barred
        // one delivered nothing, and neither queue grows while the window is watched.
        let deadline = Instant::now() + QUIET_WINDOW;
        while Instant::now() < deadline {
            let held = received(&emulator, &entry.permitted_dead_letter_url).await;
            assert!(
                held.is_empty(),
                "case {case:?}: expected the permitted schedule to dead-letter nothing, got \
                 {held:?}"
            );
            let delivered = bodies(&emulator, &entry.inbox_url).await;
            assert_eq!(
                delivered.len(),
                1,
                "case {case:?}: expected the barred schedule's payload never to arrive, got \
                 {delivered:?}"
            );
            let reported = received(&emulator, &entry.barred_dead_letter_url).await;
            assert_eq!(
                reported.len(),
                1,
                "case {case:?}: expected exactly one report of the withheld occurrence, got \
                 {reported:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// The bodies the queue at `url` holds once it holds at least one, or whatever it holds at
/// the deadline — left on the queue, so a later look still sees them.
async fn delivered_once(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<String> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let held = bodies(router, url).await;
        if !held.is_empty() {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the permitted schedule's payload to reach {url}, got nothing"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
