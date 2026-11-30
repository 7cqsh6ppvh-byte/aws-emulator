// SPDX-License-Identifier: CC0-1.0

//! A schedule whose `Target` states NO `Input` hands its target EventBridge Scheduler's
//! own default event: end to end over the wire through the real `MultiServiceRouter`, with
//! Amazon SQS, Amazon SNS and IAM mounted beside EventBridge Scheduler on ONE engine — so
//! the payload is asserted where a client reads it, in the message the target holds.
//!
//! RULE: when `Target.Input` is absent, each occurrence hands the target this service's
//! default event — a JSON object with exactly the members `version`, `id`, `detail-type`,
//! `source`, `account`, `time`, `region`, `resources` and `detail`. `version` is `"0"`,
//! `detail-type` is `"Scheduled Event"`, `source` is `"aws.scheduler"` and `detail` is the
//! empty document; `account` and `region` are the schedule's own, `resources` names the
//! schedule's own ARN, `time` is the occurrence's nominal instant in the form the
//! scheduled-time context attribute carries, and `id` names the OCCURRENCE — a fresh
//! identifier per occurrence. A schedule that DOES state an `Input` hands that text
//! instead, and `GetSchedule` reports no `Input` for a schedule that stated none either
//! way.
//!
//! The rows span the class rather than one recorded case: they differ along the KIND of
//! target the no-`Input` schedule names (a queue, which takes the payload as its message
//! body, and a topic, which publishes it to its subscriber), along the schedule's own
//! GROUP and name — so the ARN the event names its resource by differs — and along the
//! occurrence's own instant, so the `time` the event states is the occurrence's rather
//! than a reading of the clock.
//!
//! Nothing here waits for a fixed span: each wait watches for the CONDITION it expects
//! until a generous deadline, and nothing is asserted about how long anything took.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_scheduler_awschronosservice::state::invocation;
use smithy_server_runtime::MultiServiceRouter;

use crate::schedule_invocation::{
    at_expression_body, bodies, given_execution_role_granting, given_queue, scheduler,
    seconds_from_now, POLL_INTERVAL, REGION,
};
use crate::sns_target_harness::{
    emulator_with_sns, given_topic, given_topic_subscriber,
};
use crate::wire_harness::{account_id, encode_label};

/// How long a wait watches for the delivery it expects. Every schedule below states its
/// one occurrence seconds ahead, so this is room for the clock's tick and the delivery
/// rather than a latency expectation.
const PATIENCE: Duration = Duration::from_secs(90);

/// The IAM actions a row's execution role is granted: the one API each kind of target is
/// invoked by.
const SEND_MESSAGE: &str = "sqs:SendMessage";
/// See [`SEND_MESSAGE`].
const PUBLISH: &str = "sns:Publish";

/// Which kind of target a row's no-`Input` schedule names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// An Amazon SQS queue: the payload is the message body the queue holds.
    Queue,
    /// An Amazon SNS topic, with a queue subscribed to it for raw delivery: the payload is
    /// the message that subscriber holds.
    Topic,
}

/// One row of the default-event table.
struct Row {
    case: &'static str,
    kind: Kind,
    /// The schedule group the row's schedule is written in — `None` for the group every
    /// schedule naming none lands in.
    group: Option<&'static str>,
    /// How far ahead of the clock the row's one occurrence falls.
    occurrence_in: u64,
}

const ROWS: &[Row] = &[
    Row {
        case: "a queue target in the default group",
        kind: Kind::Queue,
        group: None,
        occurrence_in: 5,
    },
    Row {
        case: "a topic target, delivered to its subscriber",
        kind: Kind::Topic,
        group: None,
        occurrence_in: 6,
    },
    Row {
        case: "a queue target of a group of its own, one occurrence later",
        kind: Kind::Queue,
        group: Some("payload-group"),
        occurrence_in: 8,
    },
];

/// What one row left behind, read once its occurrence has passed.
struct Prepared<'row> {
    row: &'row Row,
    /// The queue the row's payload lands on: the target itself for a queue target, and the
    /// topic's subscriber for a topic target.
    inbox_url: String,
    schedule_arn: String,
    group: String,
    name: String,
    /// The occurrence's own instant, in the form the event's `time` carries.
    scheduled_time: String,
}

/// Every row: the payload the target holds is the default event of that schedule's own
/// occurrence, and the ids of the three occurrences differ from one another.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_schedule_with_no_input_hands_its_target_the_default_event() {
    let emulator = emulator_with_sns();
    let mut prepared: Vec<Prepared<'_>> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let (inbox_url, inbox_arn) =
            given_queue(&emulator, case, &format!("default-event-inbox-{index}")).await;
        let (target_arn, granted) = match row.kind {
            Kind::Queue => (inbox_arn.clone(), SEND_MESSAGE),
            Kind::Topic => {
                let topic =
                    given_topic(&emulator, case, &format!("default-event-topic-{index}")).await;
                given_topic_subscriber(&emulator, case, &topic, &inbox_url, &inbox_arn).await;
                (topic, PUBLISH)
            }
        };
        let role = given_execution_role_granting(
            &emulator,
            case,
            &format!("default-event-role-{index}"),
            &[(granted, target_arn.as_str())],
        )
        .await;
        let occurrence = seconds_from_now(row.occurrence_in);
        let name = format!("default-event-{index}");
        let group = row.group.unwrap_or("default").to_string();
        if let Some(group) = row.group {
            let (status, created) = scheduler(
                &emulator,
                "POST",
                &format!("/schedule-groups/{group}"),
                Some(json!({})),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: CreateScheduleGroup answered {status} {created}"
            );
        }
        let mut body = json!({
            "ScheduleExpression": format!("at({})", at_expression_body(occurrence)),
            "ScheduleExpressionTimezone": "UTC",
            "FlexibleTimeWindow": { "Mode": "OFF" },
            "State": "ENABLED",
            // No `Input` at all: what the occurrence hands the target is this service's
            // own event for it.
            "Target": { "Arn": target_arn, "RoleArn": role },
        });
        if let Some(group) = row.group {
            body["GroupName"] = json!(group);
        }
        let (status, created) = scheduler(
            &emulator,
            "POST",
            &format!("/schedules/{name}"),
            Some(body),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateSchedule answered {status} {created}"
        );
        let schedule_arn = created["ScheduleArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no ScheduleArn in {created}"))
            .to_string();
        prepared.push(Prepared {
            row,
            inbox_url,
            schedule_arn,
            group,
            name,
            scheduled_time: invocation::scheduled_time_text(occurrence),
        });
    }

    let mut ids: BTreeSet<String> = BTreeSet::new();
    for entry in &prepared {
        let case = entry.row.case;
        let delivered = body_once(&emulator, case, &entry.inbox_url).await;
        let event = assert_default_event(
            case,
            &delivered,
            &entry.schedule_arn,
            REGION,
            &entry.scheduled_time,
        );
        let id = event["id"].as_str().unwrap_or_default().to_string();
        assert!(
            ids.insert(id.clone()),
            "case {case:?}: expected this occurrence's own id, got {id:?} again"
        );
        // The schedule still states no `Input` of its own: the default event is what the
        // delivery carries, not something the write left on the schedule.
        let (status, read) = scheduler(
            &emulator,
            "GET",
            &format!(
                "/schedules/{}?groupName={}",
                encode_label(&entry.name),
                encode_label(&entry.group)
            ),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetSchedule answered {status} {read}"
        );
        assert_eq!(
            read["Target"].get("Input"),
            None,
            "case {case:?}: expected GetSchedule to report no Input, got {read}"
        );
    }
}

/// The first body the queue at `url` holds, waited out to the deadline.
async fn body_once(router: &MultiServiceRouter, case: &str, url: &str) -> String {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let held = bodies(router, url).await;
        if let Some(body) = held.first() {
            return body.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the occurrence's payload to reach {url}, got nothing"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Assert `body` is the default event of one occurrence of `schedule_arn` in `region` at
/// `scheduled_time`, and answer it as the document it is.
///
/// The ONE reading of that event this test crate keeps: a dead-letter report of an
/// undelivered occurrence carries the same event under the member the target's own API
/// takes it as, so the suites that assert such a report read it through this.
pub(crate) fn assert_default_event(
    case: &str,
    body: &str,
    schedule_arn: &str,
    region: &str,
    scheduled_time: &str,
) -> Value {
    let event: Value = serde_json::from_str(body)
        .unwrap_or_else(|_| panic!("case {case:?}: expected a JSON event, got {body:?}"));
    let members: Vec<&str> = event
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: expected a JSON object, got {body:?}"))
        .keys()
        .map(String::as_str)
        .collect();
    let mut held = members.clone();
    held.sort_unstable();
    assert_eq!(
        held,
        vec![
            "account",
            "detail",
            "detail-type",
            "id",
            "region",
            "resources",
            "source",
            "time",
            "version",
        ],
        "case {case:?}: expected the default event's nine members, got {members:?}"
    );
    // (the member, what the event states for it)
    let stated: [(&str, Value); 8] = [
        ("version", json!("0")),
        ("detail-type", json!("Scheduled Event")),
        ("source", json!("aws.scheduler")),
        ("detail", json!("{}")),
        ("account", json!(account_id())),
        ("region", json!(region)),
        ("resources", json!([schedule_arn])),
        ("time", json!(scheduled_time)),
    ];
    for (member, expected) in stated {
        assert_eq!(
            event[member], expected,
            "case {case:?}: expected {member} to be {expected}, got {event}"
        );
    }
    // The id names the occurrence: an identifier in the hyphenated 8-4-4-4-12 form, which
    // is the form AWS event ids carry.
    let id = event["id"].as_str().unwrap_or_default();
    let fields: Vec<usize> = id.split('-').map(str::len).collect();
    let hexadecimal = id
        .chars()
        .all(|character| character.is_ascii_hexdigit() || character == '-');
    assert!(
        fields == vec![8, 4, 4, 4, 12] && hexadecimal,
        "case {case:?}: expected the event's id to be a UUID, got {id:?}"
    );
    event
}
