// SPDX-License-Identifier: CC0-1.0

//! The activity a group records for a scheduled action's occurrence it did NOT perform
//! because its `ScheduledActions` process is suspended, over the awsQuery wire.
//!
//! The rule under test: performing a due occurrence is the group's own `ScheduledActions`
//! process, so a group that has suspended it records exactly one activity for that
//! occurrence — the group's sizes do not move — and that activity's `Description` is the
//! fixed sentence naming the action that was passed over and the reason it was:
//! `Skipping scheduled action <ScheduledActionName> since scheduled actions are suspended
//! for the group.` A group running the process records `Executing scheduled action
//! <ScheduledActionName>` for the same occurrence instead, which is the pair a client reads
//! the history to tell apart.
//!
//! `Activity$Description` is "a friendly, more verbose description of the activity"
//! (`smithy_query(query="shape",shape="Activity")`): the model fixes no text, so the sentence
//! is the one AWS records and the action's name is its only variable part.
//!
//! The table spans what the rule generalises over — the FORM of the name interpolated into
//! the sentence (a plain word, a generated name of dashes and hex, one single character, a
//! name carrying separators and digits, a long one) and how the occurrence is TIMED (by
//! `StartTime`, by the legacy `Time`, and by a `Recurrence` beside the instant it starts at)
//! — rather than one recorded row. Every wait is for the CONDITION, under a generous
//! deadline that only turns a condition which never holds into a failed assertion.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{borrowed, list_members, new_engine, p, query, router_with, tag_value,
    xml_unescape};

/// The launch source every group here is created from — a launch TEMPLATE the harness seeds,
/// because no account can create a launch configuration.
const LAUNCH_SOURCE: (&str, &str) = ("LaunchTemplate.LaunchTemplateName", "lt-1");

/// Where every group here would place an instance an occurrence had it launch.
const ZONE: (&str, &str) = ("AvailabilityZones.member.1", "us-west-2a");

/// The maximum size every group here is created with, which the rows' capacities sit inside.
const GROUP_MAX_SIZE: i32 = 2;

/// The process whose suspension has a group skip a due occurrence.
const SCHEDULED_ACTIONS: &str = "ScheduledActions";

/// How far ahead of the call a row times the occurrence it wants to see come due.
///
/// Generous rather than tight: the instant has to still be ahead of the clock when the
/// service reads the request, so a loaded machine cannot turn an accepted schedule into a
/// refused one, and it is not what any case here measures.
const FIRES_IN: Duration = Duration::from_secs(3);

/// How long a case keeps looking for the activity before it calls the wait a failure: far
/// above [`FIRES_IN`], because what is waited for is the CONDITION.
const DEADLINE: Duration = Duration::from_secs(90);

/// How long such a case waits between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The whole sentence the activity of a SKIPPED occurrence carries, with the name of the
/// action that was skipped as its only variable part.
fn skip_description(action_name: &str) -> String {
    format!(
        "Skipping scheduled action {action_name} since scheduled actions are suspended for \
         the group."
    )
}

/// And the whole sentence the activity of a PERFORMED occurrence carries.
fn execution_description(action_name: &str) -> String {
    format!("Executing scheduled action {action_name}")
}

/// `at` as the RFC 3339 instant a request states a timestamp in, to the second.
fn rfc3339(at: SystemTime) -> String {
    let seconds = at.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    ::aws_smithy_types::DateTime::from_secs(i64::try_from(seconds).unwrap_or_default())
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .expect("the instant renders")
}

/// How one row times the occurrence it schedules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Timing {
    /// By `StartTime`, the member a client states an instant in today.
    StartTime,
    /// By the legacy `Time`, which times the same one occurrence.
    LegacyTime,
    /// By a `Recurrence` beside the instant it starts at: "if you specify Recurrence and
    /// StartTime, Amazon EC2 Auto Scaling performs the action at this time, and then performs
    /// the action based on the specified recurrence"
    /// (`smithy_query(query="doc",shape="PutScheduledUpdateGroupActionType",member="StartTime")`).
    /// The recurrence names an occurrence far beyond this test, so the one it performs here
    /// is the one its start time times.
    Recurring,
}

impl Timing {
    /// Whether a schedule timed this way has the ONE occurrence this test sees come due.
    fn is_single_occurrence(self) -> bool {
        self != Self::Recurring
    }
}

/// The recurrence a [`Timing::Recurring`] row carries: midnight on the first of January, so
/// the occurrence that follows the one it starts at falls outside any run of this test.
const DISTANT_RECURRENCE: &str = "0 0 1 1 *";

/// One row: the form of the action's name, and how its occurrence is timed.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    action_name: &'static str,
    timing: Timing,
}

/// Create one group with nothing running and room to grow to [`GROUP_MAX_SIZE`].
async fn create_group(router: &MultiServiceRouter, name: &str) {
    let params = vec![
        p("AutoScalingGroupName", name),
        p(LAUNCH_SOURCE.0, LAUNCH_SOURCE.1),
        p("MinSize", "0"),
        p("MaxSize", GROUP_MAX_SIZE.to_string()),
        p("DesiredCapacity", "0"),
        p(ZONE.0, ZONE.1),
    ];
    let (status, body) = query(router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "creating {name:?}: expected 200, got {status} with {body}"
    );
}

/// Suspend `SCHEDULED_ACTIONS` on `group`.
async fn suspend_scheduled_actions(router: &MultiServiceRouter, group: &str) {
    let (status, body) = query(
        router,
        "SuspendProcesses",
        &[
            ("AutoScalingGroupName", group),
            ("ScalingProcesses.member.1", SCHEDULED_ACTIONS),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "suspending {SCHEDULED_ACTIONS} on {group:?}: expected 200, got {status} with {body}"
    );
}

/// Store the row's action on `group`, timed to come due [`FIRES_IN`] from now, asking for a
/// capacity the group does not already hold.
async fn put_action(router: &MultiServiceRouter, row: &Row, group: &str) {
    let at = rfc3339(SystemTime::now() + FIRES_IN);
    let mut params = vec![
        p("AutoScalingGroupName", group),
        p("ScheduledActionName", row.action_name),
        p("DesiredCapacity", "1"),
    ];
    match row.timing {
        Timing::StartTime => params.push(p("StartTime", at.clone())),
        Timing::LegacyTime => params.push(p("Time", at.clone())),
        Timing::Recurring => {
            params.push(p("StartTime", at.clone()));
            params.push(p("Recurrence", DISTANT_RECURRENCE));
        }
    }
    let (status, body) =
        query(router, "PutScheduledUpdateGroupAction", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {:?}: storing {:?} on {group:?} expected 200, got {status} with {body}",
        row.case, row.action_name
    );
}

/// Every activity `group`'s history holds, as `(Description, StatusCode)`, newest first.
async fn recorded_activities(case: &str, router: &MultiServiceRouter, group: &str) -> Vec<(String, String)> {
    let (status, body) = query(
        router,
        "DescribeScalingActivities",
        &[("AutoScalingGroupName", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: reading the activities of {group:?} expected 200, got {status} with \
         {body}"
    );
    list_members(&body, "Activities")
        .into_iter()
        .map(|activity| {
            (
                xml_unescape(&tag_value(activity, "Description")),
                tag_value(activity, "StatusCode"),
            )
        })
        .collect()
}

/// Read `group`'s history until it holds at least one activity, or a generous deadline
/// passes — the CONDITION, never a fixed wait.
async fn activities_once_recorded(
    case: &str,
    router: &MultiServiceRouter,
    group: &str,
) -> Vec<(String, String)> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let recorded = recorded_activities(case, router, group).await;
        if !recorded.is_empty() || Instant::now() >= deadline {
            return recorded;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `DesiredCapacity` `group` reports.
async fn reported_capacity(case: &str, router: &MultiServiceRouter, group: &str) -> i32 {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: reading {group:?} back expected 200, got {status} with {body}"
    );
    let reported = list_members(&body, "AutoScalingGroups");
    let block = reported
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: the read reports no group {group:?}: {body}"));
    tag_value(block, "DesiredCapacity")
        .parse::<i32>()
        .unwrap_or(i32::MIN)
}

/// Read `group` until it reports `wanted` as its desired capacity, or a generous deadline
/// passes. Answers the capacity it last read.
async fn capacity_settling_on(
    case: &str,
    router: &MultiServiceRouter,
    group: &str,
    wanted: i32,
) -> i32 {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let reported = reported_capacity(case, router, group).await;
        if reported == wanted || Instant::now() >= deadline {
            return reported;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every form of name and every way of timing an occurrence, on a group that has suspended
/// the process that would perform it: one activity, the skip sentence, and no movement.
#[tokio::test]
async fn a_suspended_group_records_the_skip_sentence_for_every_occurrence_it_passes_over() {
    let rows = [
        Row {
            case: "a plain word, timed by StartTime",
            action_name: "nightly",
            timing: Timing::StartTime,
        },
        Row {
            case: "a generated name of dashes and hex, timed by StartTime",
            action_name: "sim2real-behav-as-sched-0f1e2d3c4b5a",
            timing: Timing::StartTime,
        },
        Row {
            case: "one single character, timed by the legacy Time",
            action_name: "a",
            timing: Timing::LegacyTime,
        },
        Row {
            case: "a name carrying separators and digits, timed by the legacy Time",
            action_name: "Scale_In.0900:weekday-7",
            timing: Timing::LegacyTime,
        },
        Row {
            case: "a long name, timed by a recurrence beside its start time",
            action_name: "a-scheduled-action-whose-name-is-far-longer-than-any-recorded-one-0123456789",
            timing: Timing::Recurring,
        },
    ];

    let router = router_with(new_engine());
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let group = format!("skip-{index}");
        create_group(&router, &group).await;
        // Suspended BEFORE the action is stored, so no occurrence can slip through ahead of
        // the suspension however slowly the machine runs.
        suspend_scheduled_actions(&router, &group).await;
        put_action(&router, row, &group).await;

        let recorded = activities_once_recorded(case, &router, &group).await;
        let expected = skip_description(row.action_name);
        assert!(
            !recorded.is_empty(),
            "case {case:?}: expected the skipped occurrence to record an activity, got \
             {recorded:?}"
        );
        assert!(
            recorded
                .iter()
                .all(|(description, _)| *description == expected),
            "case {case:?}: expected every activity to be described {expected:?}, got \
             {recorded:?}"
        );
        if row.timing.is_single_occurrence() {
            assert_eq!(
                recorded.len(),
                1,
                "case {case:?}: expected exactly one activity for the one occurrence, got \
                 {recorded:?}"
            );
        }
        // Nothing was performed: the capacity the action states never reached the group.
        let reported = reported_capacity(case, &router, &group).await;
        assert_eq!(
            reported, 0,
            "case {case:?}: expected the skipped occurrence to leave the capacity alone, got \
             {reported}"
        );
    }
}

/// The other half of the pair a client reads the history to tell apart: the SAME occurrence
/// on a group running the process is performed, and its activity says so.
#[tokio::test]
async fn a_group_running_the_process_records_the_execution_sentence_instead() {
    let rows = [
        Row {
            case: "a plain word, timed by StartTime",
            action_name: "nightly",
            timing: Timing::StartTime,
        },
        Row {
            case: "a generated name of dashes and hex, timed by the legacy Time",
            action_name: "sim2real-behav-as-sched-0f1e2d3c4b5a",
            timing: Timing::LegacyTime,
        },
    ];

    let router = router_with(new_engine());
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let group = format!("run-{index}");
        create_group(&router, &group).await;
        put_action(&router, row, &group).await;

        let reported = capacity_settling_on(case, &router, &group, 1).await;
        assert_eq!(
            reported, 1,
            "case {case:?}: expected the occurrence to be performed, got {reported}"
        );
        let recorded = recorded_activities(case, &router, &group).await;
        let expected = execution_description(row.action_name);
        assert!(
            recorded
                .iter()
                .any(|(description, _)| *description == expected),
            "case {case:?}: expected the performed occurrence to be described {expected:?}, \
             got {recorded:?}"
        );
        let skipped = skip_description(row.action_name);
        assert!(
            recorded
                .iter()
                .all(|(description, _)| *description != skipped),
            "case {case:?}: expected no skip of an occurrence the group performed, got \
             {recorded:?}"
        );
    }
}
