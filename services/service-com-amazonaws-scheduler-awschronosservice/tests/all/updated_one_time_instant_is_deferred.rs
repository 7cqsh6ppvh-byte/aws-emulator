// SPDX-License-Identifier: CC0-1.0

//! WHEN a schedule an `UpdateSchedule` re-expressed reaches its target: end to end over
//! the wire through the real `MultiServiceRouter`, with Amazon SQS and IAM mounted beside
//! EventBridge Scheduler on ONE engine — so each row is judged where a client observes
//! it, in the message the target queue holds and in the `SentTimestamp` that message
//! carries.
//!
//! RULE: a write arms a schedule's series from the definition that write states, and an
//! occurrence of it is invoked AT the instant its `ScheduleExpression` names — read in
//! `ScheduleExpressionTimezone`, UTC when the schedule names none — and never before it,
//! whether the write was the `CreateSchedule` that first stated the expression or the
//! `UpdateSchedule` that restated it. A one-time `at(...)` instant still ahead of the
//! clock therefore has no invocation at all until that instant arrives, so the message
//! such an occurrence puts on its target queue is sent at or after it and never at the
//! instant of the write.
//!
//! The rows span the class rather than one recorded case: they differ along the series the
//! update REPLACES (another one-time instant still ahead, a recurring series already being
//! invoked) and along the zone the restated expression is read in (none at all, UTC, a zone
//! whose offset is not a whole number of hours). The FLEXIBLE window axis of the same floor —
//! the window opens AT the occurrence and extends forward only — is pinned beside the write
//! that CREATES a schedule in `tests/all/occurrence_timing.rs`, over the one computation both
//! writes arm a series through, so it is not waited for a second time here.
//!
//! Every wait here looks again until the condition it waits on holds: the span that ends
//! at the instant is watched by reading the target over and over, and the delivery past it
//! is polled for on a generous deadline. What each read is judged by is the instant the
//! message it finds was SENT at, so the verdict does not depend on when a read landed, and
//! nothing is asserted about how long anything took.

use std::time::{Instant, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The emulator, the SQS/IAM setup and the scheduler call this crate's invocation suites
// share (`tests/all/schedule_invocation.rs`).
use crate::schedule_invocation::{
    at_expression_body, drain, emulator, flexible_time_window, given_execution_role,
    given_queue, given_schedule, schedule_read, scheduler, seconds_from_now, sqs,
    POLL_INTERVAL,
};
// The local-time rendering of an instant and the zone whose offset is not a whole hour,
// shared with the suite that asserts the same rule for the write that CREATES a schedule
// (`tests/all/occurrence_timing.rs`).
use crate::occurrence_timing::{local_expression_body, EASTERN_ZONE};

/// How far ahead of the update the one-time instant a row states falls.
///
/// Long enough that an invocation made at the write is observed — the poll below is nearly two
/// orders of magnitude shorter — and short enough that a row costs seconds.
const LEAD: u64 = 6;

/// How long a row keeps polling for the delivery its instant is due: room for the invocation
/// clock's own tick and for the in-process delivery on a host running every suite at once.
const DELIVERY_PATIENCE: std::time::Duration = std::time::Duration::from_secs(30);

/// The `Input` the schedule is CREATED with, which is what the series in force before the
/// update delivers.
const INPUT_BEFORE: &str = r#"{"marker":"the definition before the update"}"#;

/// The `Input` the update states. See [`INPUT_BEFORE`].
const INPUT_AFTER: &str = r#"{"marker":"the definition after the update"}"#;

/// A one-time expression whose instant is still far ahead when a row ends: the series a
/// row replaces without ever having seen it invoked.
const A_DISTANT_INSTANT: &str = "at(2099-01-01T00:00:00)";

/// The shortest cadence a `rate(...)` expression can state, whose first occurrence is the
/// instant the series opens at — the write that armed it — so the row replacing a
/// recurring series observes that series being invoked without waiting a period for it.
const EVERY_MINUTE: &str = "rate(1 minute)";

/// WHICH zone a row's update states, which decides both how its `at(...)` body is written
/// and what `ScheduleExpressionTimezone` the write carries — one field, so the two cannot
/// name two different places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Zone {
    /// The update names no zone at all, so the expression is read in UTC.
    Unstated,
    /// The update names UTC itself.
    Utc,
    /// The update names [`EASTERN_ZONE`], whose offset is not a whole number of hours, and
    /// writes its body as the local time there.
    Eastern,
}

impl Zone {
    /// The `ScheduleExpressionTimezone` the write carries, or `None` for a write naming none.
    fn stated(self) -> Option<String> {
        match self {
            Self::Unstated => None,
            Self::Utc => Some(::chrono_tz::Tz::UTC.name().to_string()),
            Self::Eastern => Some(EASTERN_ZONE.name().to_string()),
        }
    }

    /// The one-time expression naming `at`, written as this zone reads it.
    ///
    /// Applied immediately before the update is sent, so the instant it names is still ahead
    /// of the clock however long a case's own setup took; the instant is the test's own and is
    /// never read back off the emulator.
    fn express(self, at: SystemTime) -> String {
        let body = match self {
            Self::Unstated | Self::Utc => at_expression_body(at),
            Self::Eastern => local_expression_body(at, EASTERN_ZONE),
        };
        format!("at({body})")
    }
}

/// One row: the series the schedule is created with, and the zone the one-time expression
/// the update restates it as is read in.
struct Row {
    case: &'static str,
    /// The `ScheduleExpression` the schedule is CREATED with.
    before: &'static str,
    /// Whether that expression's series is invoked before the update is made, which the
    /// row waits for: it is what makes the silence asserted after the update the
    /// deferral's and not a clock that never ran.
    invoked_before_the_update: bool,
    /// The zone the update's own expression is written and read in.
    zone: Zone,
}

/// The rows differ along the series the update replaces and along the zone the restated
/// expression is read in.
const ROWS: &[Row] = &[
    Row {
        case: "one one-time instant restated as another, in UTC",
        before: A_DISTANT_INSTANT,
        invoked_before_the_update: false,
        zone: Zone::Utc,
    },
    Row {
        case: "a recurring series being invoked, restated as a one-time instant",
        before: EVERY_MINUTE,
        invoked_before_the_update: true,
        zone: Zone::Unstated,
    },
    Row {
        case: "a one-time instant restated as a local time in an eastern zone",
        before: A_DISTANT_INSTANT,
        invoked_before_the_update: false,
        zone: Zone::Eastern,
    },
];

/// One case driven end to end: the schedule as it is created, and the one-time definition
/// the update restates it as.
struct Case<'c> {
    case: &'c str,
    /// What this case's own queue, role and schedule are named by, so two cases never
    /// share a resource.
    index: usize,
    /// The `ScheduleExpression` the schedule is CREATED with.
    before: &'c str,
    /// See [`Row::invoked_before_the_update`].
    invoked_before_the_update: bool,
    /// See [`Row::zone`].
    zone: Zone,
}

/// Every row: nothing reaches the target between the update and the instant the updated
/// expression names, and the message that then arrives carries the updated `Input` and a
/// `SentTimestamp` at or after that instant.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_to_a_one_time_instant_invokes_nothing_before_that_instant() {
    for (index, row) in ROWS.iter().enumerate() {
        deferred_until_its_instant(Case {
            case: row.case,
            index,
            before: row.before,
            invoked_before_the_update: row.invoked_before_the_update,
            zone: row.zone,
        })
        .await;
    }
}

/// Drive one case: create the schedule, update it to the one-time expression the case
/// states, and assert that the target is reached no earlier than the instant that
/// expression names, with the updated definition's own payload.
async fn deferred_until_its_instant(
    Case {
        case,
        index,
        before,
        invoked_before_the_update,
        zone,
    }: Case<'_>,
) {
    let timezone = zone.stated();
    let timezone = timezone.as_deref();
    let emulator = emulator();
    let (url, queue_arn) = given_queue(&emulator, case, &format!("deferred-{index}")).await;
    let role =
        given_execution_role(&emulator, case, &format!("deferred-role-{index}"), &queue_arn).await;
    let name = format!("deferred-{index}");

    given_schedule(
        &emulator,
        case,
        &name,
        json!({
            "ScheduleExpression": before,
            "FlexibleTimeWindow": flexible_time_window(None),
            "State": "ENABLED",
            "Target": { "Arn": queue_arn, "RoleArn": role, "Input": INPUT_BEFORE },
        }),
    )
    .await;

    if invoked_before_the_update {
        // The series the update replaces IS being invoked, and everything it delivered is
        // taken off the queue — so what the queue holds afterwards is the updated
        // definition's alone.
        let deadline = Instant::now() + DELIVERY_PATIENCE;
        loop {
            let held = held(&emulator, case, &url).await;
            if held.iter().any(|message| message["Body"] == INPUT_BEFORE) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the series the update replaces was never invoked, so nothing \
                 was running to be deferred: the queue holds {held:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
        drain(&emulator, &url).await;
    }

    // The instant the update names is pinned HERE, once the setup above is done and
    // immediately before the write that arms it: the lead is then the whole span this case
    // watches, however long the fixtures took on a loaded host.
    let nominal = seconds_from_now(LEAD);
    let expression = zone.express(nominal);
    let expression = expression.as_str();
    let mut body = json!({
        "ScheduleExpression": expression,
        "FlexibleTimeWindow": flexible_time_window(None),
        "State": "ENABLED",
        "Target": { "Arn": queue_arn, "RoleArn": role, "Input": INPUT_AFTER },
    });
    if let Some(timezone) = timezone {
        body["ScheduleExpressionTimezone"] = json!(timezone);
    }
    let (status, updated) =
        scheduler(&emulator, "PUT", &format!("/schedules/{name}"), Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateSchedule answered {status} {updated}"
    );
    // The record a client READS is the updated one, so the timing below is judged against
    // the definition the service reports for itself. A write stating no zone of its own is
    // stored — and read back — at this service's own default.
    let (status, read) = schedule_read(&emulator, "default", &name).await;
    assert_eq!(
        (
            status,
            read["ScheduleExpression"].as_str(),
            read["ScheduleExpressionTimezone"].as_str(),
            read["Target"]["Input"].as_str()
        ),
        (
            200,
            Some(expression),
            // A write stating no zone is stored at this service's own default, which is the
            // zone such an expression is read in.
            Some(timezone.unwrap_or(::chrono_tz::Tz::UTC.name())),
            Some(INPUT_AFTER)
        ),
        "case {case:?}: expected GetSchedule to report the updated definition, got {status} \
         {read}"
    );

    // Nothing is invoked BEFORE the instant the updated expression names: the queue is
    // looked at again and again across the span that ends at that instant, and every
    // message it holds is read for the instant it was sent at — which is what "not
    // invoked before the instant" is observable as, whenever the read lands.
    let instant = epoch_millis(nominal);
    loop {
        for message in held(&emulator, case, &url).await {
            let sent = sent_timestamp(case, &message);
            assert!(
                sent >= instant,
                "case {case:?}: an occurrence was invoked at {sent}, before {instant}, the \
                 instant the updated expression {expression:?} names: {message}"
            );
        }
        if SystemTime::now() >= nominal {
            break;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // ...and the occurrence the instant is due IS invoked.
    let deadline = Instant::now() + DELIVERY_PATIENCE;
    let delivered = loop {
        if let Some(message) = held(&emulator, case, &url).await.first().cloned() {
            break message;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the occurrence the updated expression {expression:?} named at {} \
             was never invoked",
            epoch_millis(nominal)
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };

    assert_eq!(
        delivered["Body"].as_str(),
        Some(INPUT_AFTER),
        "case {case:?}: expected the updated definition's own Input, got {delivered}"
    );
    let sent = sent_timestamp(case, &delivered);
    assert!(
        sent >= instant,
        "case {case:?}: the message the occurrence sent carries SentTimestamp {sent}, before \
         {instant}, the instant the updated expression {expression:?} names"
    );
}

/// The messages the queue at `url` holds, left on it, each carrying the one system
/// attribute this suite reads: "SentTimestamp – Returns the time the message was sent to
/// the queue (epoch time in milliseconds)", selected on the member that carries message
/// system attribute names.
async fn held(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let (status, received) = sqs(
        router,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "VisibilityTimeout": 0,
            "MessageSystemAttributeNames": ["SentTimestamp"],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ReceiveMessage answered {status} {received}"
    );
    received["Messages"].as_array().cloned().unwrap_or_default()
}

/// The `SentTimestamp` one received message carries, in the epoch milliseconds that
/// attribute is reported in.
fn sent_timestamp(case: &str, message: &Value) -> u128 {
    let reported = message["Attributes"]["SentTimestamp"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no SentTimestamp on the message {message}"));
    reported
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: SentTimestamp {reported:?} is not a number"))
}

/// One instant as whole milliseconds since the Unix epoch, which is what `SentTimestamp`
/// is compared against.
///
/// An instant before the epoch would make the floor zero and every comparison against it
/// vacuous, so it fails loudly instead.
fn epoch_millis(at: SystemTime) -> u128 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .expect("every instant this suite states is after the Unix epoch")
        .as_millis()
}
