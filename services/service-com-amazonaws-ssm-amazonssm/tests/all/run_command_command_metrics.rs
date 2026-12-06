// SPDX-License-Identifier: CC0-1.0

//! The `AWS/SSM-RunCommand` METRICS Run Command publishes about the commands it ran, driven end
//! to end with Systems Manager, Amazon EC2, IAM and Amazon CloudWatch on one engine.
//!
//! RULE under test: A COMMAND THAT REACHES A TERMINAL STATUS CONTRIBUTES ONE OBSERVATION OF 1 TO
//! THE `AWS/SSM-RunCommand` SERIES THAT NAMES THE OUTCOME IT REACHED — `CommandsSucceeded` for a
//! command that succeeded, `CommandsFailed` for one that failed and `CommandsDeliveryTimedOut`
//! for one its nodes never took (the Run Command metrics of the Systems Manager User Guide) — so
//! a `Sum` over a window is how many commands of that outcome the window held, each observation
//! is counted in `Count`, and a command whose outcome none of the three names counts towards
//! none of them. Every series is read back through CloudWatch's OWN front door, which is where a
//! client watching a fleet of nodes reads them.
//!
//! The rows span what the rule generalises over: the outcome a command reaches (succeeded,
//! failed, never delivered, cancelled, cancelled after part of its work had already failed), how
//! it reached it (a script the guest performs, a utility that ends on a non-zero status, a script
//! choosing its own exit status, a script the guest has no program for, a node whose guest never
//! came up, a cancel), and how many commands of one outcome a window holds — so a counter that
//! moved for the wrong outcome, or moved twice, fails a row.
//!
//! The second rule under test is WHO materialises the datapoints: the terminal status is owed to
//! the CLOCK, and a client watching these series calls CloudWatch and nothing of Systems Manager,
//! so the last case sends and then makes no Systems Manager call at all.
//!
//! Nothing here sleeps for a span: the instant an invocation's move off `Pending` is owed at is
//! moved through the store (`run_command_in_the_guest::finish_due`, the way every clock-owed
//! suite of this crate moves one), the node whose guest never comes up is held down with a STORED
//! instant, and every case LOOKS AGAIN until its condition holds instead of waiting a fixed time.

use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use super::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, Grant, AL2023_NAME_PATTERN, REGION, SSM_CORE_POLICY_ARN,
};
use super::run_command_in_the_guest::{finish_due, hold_pending, send};

/// The namespace Run Command publishes its own metrics to (Systems Manager User Guide, the Run
/// Command metrics). Written out here, rather than read off the crate, so a changed namespace in
/// `src/` fails this suite.
const NAMESPACE: &str = "AWS/SSM-RunCommand";

/// The series counting the commands that succeeded (same source).
const SUCCEEDED: &str = "CommandsSucceeded";

/// The series counting the commands that failed (same source).
const FAILED: &str = "CommandsFailed";

/// The series counting the commands that were never delivered (same source).
const DELIVERY_TIMED_OUT: &str = "CommandsDeliveryTimedOut";

/// Every series the rule covers, so each row is held to what the other two did as well as to its
/// own.
const METRICS: [&str; 3] = [SUCCEEDED, FAILED, DELIVERY_TIMED_OUT];

/// The `StandardUnit` a tally of commands is counted in.
const COUNT: &str = "Count";

/// How long a case looks for a condition to hold. Generous on purpose: nothing asserts on elapsed
/// time, and all this bound is for is that a datapoint that never arrives fails instead of
/// hanging.
const DEADLINE: Duration = Duration::from_secs(60);

/// How often it looks again. Not a bound on anything.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How long the one case about a node whose guest never comes up holds that guest down: a STORED
/// instant of the service that owns the guest, far past anything this suite waits for, so the
/// node takes nothing however fast or slow the host runs.
const GUEST_STAYS_DOWN: Duration = Duration::from_secs(3_600);

/// The span either side of the clock a statistics read asks about, so a datapoint stamped with
/// the instant a command's work ended is inside the window whichever minute that fell in.
const READ_WINDOW: f64 = 600.0;

/// The period a read asks for, in seconds: the one-minute resolution these series are published
/// at.
const PERIOD_SECONDS: i64 = 60;

/// How a row's command is driven to its outcome.
enum Drive {
    /// A script performed in the node's guest, whose exit code decides the outcome.
    Script(&'static [&'static str]),
    /// A send to two nodes, one of whose guests never comes up, so that node never takes the
    /// command — the invocation `Command$DeliveryTimedOutCount` counts.
    NeverDelivered,
    /// A command the caller cancels while its invocation is still running.
    Cancelled,
    /// A command sent to two nodes and cancelled once ONE of its invocations had already failed,
    /// so the command's own outcome is the cancel rather than that failure.
    CancelledAfterAFailure,
}

/// One row: the command driven, and the series it has to count one of — `None` for an outcome
/// none of the three series names.
struct OutcomeCase {
    case: &'static str,
    drive: Drive,
    counted: Option<&'static str>,
}

/// Epoch seconds, for the window a statistics read asks about.
fn epoch_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// Launch an instance that becomes a managed node and answer its id.
async fn node(emulator: &Emulator, case: &str, role: &str) -> String {
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile = emulator
        .profile(case, role, &Grant::Attached(SSM_CORE_POLICY_ARN))
        .await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    let reported = emulator.nodes(case, REGION).await;
    assert!(
        reported.contains_key(&instance),
        "case {case:?}: the launched instance must become a managed node first, got {:?}",
        reported.keys().collect::<Vec<_>>()
    );
    instance
}

/// Launch an instance that becomes a managed node whose GUEST never comes up, so a command sent
/// to it is never taken.
async fn node_with_no_guest(emulator: &Emulator, case: &str, role: &str) -> String {
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile = emulator
        .profile(case, role, &Grant::Attached(SSM_CORE_POLICY_ARN))
        .await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    emulator.guest_not_up_for(&instance, GUEST_STAYS_DOWN);
    let reported = emulator.nodes(case, REGION).await;
    assert!(
        reported.contains_key(&instance),
        "case {case:?}: a launched instance is a managed node from its launch, got {:?}",
        reported.keys().collect::<Vec<_>>()
    );
    instance
}

/// The published document every send of this suite runs, the one a Linux node runs a shell
/// script with.
const RUN_SHELL_SCRIPT: &str = "AWS-RunShellScript";

/// Send one script to SEVERAL nodes at once and answer the command id — the shape of send the
/// one case about a node that took nothing needs, since a command only one node was sent to is
/// one nothing took at all.
async fn send_to(
    emulator: &Emulator,
    case: &str,
    instances: &[&str],
    commands: &[&str],
) -> String {
    let (status, answered) = emulator
        .ssm(
            REGION,
            "SendCommand",
            &json!({
                "DocumentName": RUN_SHELL_SCRIPT,
                "InstanceIds": instances,
                "Parameters": {"commands": commands},
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the send must be served, got {status}: {answered}"
    );
    answered["Command"]["CommandId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the send must mint a command id: {answered}"))
        .to_string()
}

/// `Command$DeliveryTimedOutCount` as the command history reports it: "the number of targets for
/// which the status is Delivery Timed Out".
async fn delivery_timed_out_count(
    emulator: &Emulator,
    case: &str,
    command_id: &str,
) -> Option<i64> {
    let (status, answered) = emulator
        .ssm(REGION, "ListCommands", &json!({"CommandId": command_id}))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the command history must be served, got {status}: {answered}"
    );
    answered["Commands"]
        .as_array()
        .and_then(|commands| commands.first())
        .and_then(|command| command["DeliveryTimedOutCount"].as_i64())
}

/// Move the instant the clock owes ONE node's invocation its move off `Pending` to now, leaving
/// every other invocation of the command where it was.
///
/// What `run_command_in_the_guest::finish_due` does for every invocation at once, for the row that
/// needs a command PART of whose work has finished: a store write of an owed instant, the way
/// every clock-owed suite of this crate moves one.
fn finish_one_invocation_due(emulator: &Emulator, command_id: &str, instance: &str) {
    let state = emulator.ssm_state();
    let mut store = state.lock();
    let command = store
        .commands
        .get_mut(&(REGION.to_string(), command_id.to_string()))
        .unwrap_or_else(|| panic!("the store must hold the command {command_id}"));
    let invocation = command
        .invocations
        .get_mut(instance)
        .unwrap_or_else(|| panic!("the command must hold an invocation for {instance}"));
    if let Some(outcome) = invocation.outcome.as_mut() {
        outcome.due_at = SystemTime::now();
    }
}

/// The `Status` the command history reports for `command_id`, or `None` while this endpoint holds
/// no such command.
async fn command_status(emulator: &Emulator, case: &str, command_id: &str) -> Option<String> {
    let (status, answered) = emulator
        .ssm(REGION, "ListCommands", &json!({"CommandId": command_id}))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the command history must be served, got {status}: {answered}"
    );
    answered["Commands"]
        .as_array()
        .and_then(|commands| commands.first())
        .and_then(|command| command["Status"].as_str())
        .map(str::to_string)
}

/// Look at the command until it reports `expected`, which is the condition a client polling it
/// waits for.
async fn settles_at(emulator: &Emulator, case: &str, command_id: &str, expected: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let reached = command_status(emulator, case, command_id).await;
        if reached.as_deref() == Some(expected) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the command to reach {expected:?}, it reports {reached:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look at ONE node's invocation until it reports `expected`, which is how a row that drives part
/// of a command's work to an end waits for that part.
async fn invocation_settles_at(
    emulator: &Emulator,
    case: &str,
    command_id: &str,
    instance: &str,
    expected: &str,
) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, answered) = emulator
            .ssm(
                REGION,
                "GetCommandInvocation",
                &json!({"CommandId": command_id, "InstanceId": instance}),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the invocation read must be served, got {status}: {answered}"
        );
        let reached = answered["Status"].as_str().unwrap_or_default().to_string();
        if reached == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {instance}'s invocation to reach {expected:?}, it reports \
             {reached:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The datapoints CloudWatch holds for `metric` of this namespace, read with no dimension — the
/// identity these series are published under.
async fn datapoints(emulator: &Emulator, case: &str, metric: &str) -> Vec<Value> {
    let now = epoch_seconds();
    let (status, answered) = emulator
        .cloudwatch(
            "GetMetricStatistics",
            &json!({
                "Namespace": NAMESPACE,
                "MetricName": metric,
                "StartTime": now - READ_WINDOW,
                "EndTime": now + READ_WINDOW,
                "Period": PERIOD_SECONDS,
                "Statistics": ["Sum", "SampleCount"],
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetMetricStatistics for {metric:?} must be served, got {status}: \
         {answered}"
    );
    answered["Datapoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The `Sum` over every datapoint of each series, which is how many commands of that outcome the
/// window held.
async fn counted(emulator: &Emulator, case: &str) -> BTreeMap<&'static str, f64> {
    let mut held = BTreeMap::new();
    for metric in METRICS {
        let sum = datapoints(emulator, case, metric)
            .await
            .iter()
            .filter_map(|point| point["Sum"].as_f64())
            .sum::<f64>();
        held.insert(metric, sum);
    }
    held
}

/// Look again until every series reports exactly `expected`.
///
/// A poll rather than one read because the datapoint is owed to the clock: the series is answered
/// from what the clock had already made due at the instant of the read.
async fn counted_when_published(
    emulator: &Emulator,
    case: &str,
    expected: &BTreeMap<&'static str, f64>,
) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = counted(emulator, case).await;
        if &held == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the series to report {expected:?}, they report {held:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: a command that reaches a terminal status counts ONE towards the series that names the
/// outcome it reached, and towards no other.
#[tokio::test]
async fn a_settled_command_is_counted_in_the_series_its_outcome_names() {
    let emulator = Emulator::new();
    let running = node(&emulator, "the command metric table", "metrics-role").await;
    let unreachable =
        node_with_no_guest(&emulator, "the command metric table", "metrics-down-role").await;

    // Nothing has run, so every series is empty: a Run Command endpoint that has settled no
    // command has published no datapoint, which is not the same as a zero.
    let mut expected: BTreeMap<&'static str, f64> =
        METRICS.into_iter().map(|metric| (metric, 0.0)).collect();
    counted_when_published(&emulator, "no command settled yet", &expected).await;

    let rows = [
        OutcomeCase {
            case: "a script the guest performs",
            drive: Drive::Script(&["echo counted"]),
            counted: Some(SUCCEEDED),
        },
        OutcomeCase {
            case: "a second command the guest performs",
            drive: Drive::Script(&["echo counted again", "echo and again"]),
            counted: Some(SUCCEEDED),
        },
        OutcomeCase {
            case: "a utility that ends on a non-zero status",
            drive: Drive::Script(&["false"]),
            counted: Some(FAILED),
        },
        OutcomeCase {
            case: "a script choosing its own exit status",
            drive: Drive::Script(&["exit 7"]),
            counted: Some(FAILED),
        },
        OutcomeCase {
            case: "a script the guest has no program for",
            drive: Drive::Script(&["definitely-not-a-program"]),
            counted: Some(FAILED),
        },
        OutcomeCase {
            case: "a command one of whose nodes never took it",
            drive: Drive::NeverDelivered,
            counted: Some(DELIVERY_TIMED_OUT),
        },
        OutcomeCase {
            case: "a command the caller cancelled",
            drive: Drive::Cancelled,
            counted: None,
        },
        OutcomeCase {
            case: "a command cancelled once one of its invocations had already failed",
            drive: Drive::CancelledAfterAFailure,
            counted: None,
        },
    ];

    for row in rows {
        match row.drive {
            Drive::Script(commands) => {
                let command_id = send(&emulator, row.case, &running, commands).await;
                // The move off `Pending` is owed at an instant the send fixed; this case is about
                // what the outcome COUNTS, so the owed instant is moved rather than waited out.
                finish_due(&emulator, &command_id);
                let expects_success = row.counted == Some(SUCCEEDED);
                settles_at(
                    &emulator,
                    row.case,
                    &command_id,
                    if expects_success { "Success" } else { "Failed" },
                )
                .await;
            }
            Drive::NeverDelivered => {
                let command_id = send_to(
                    &emulator,
                    row.case,
                    &[running.as_str(), unreachable.as_str()],
                    &["echo undelivered"],
                )
                .await;
                // The invocation of the node that took nothing times out at the command's own
                // delivery timeout, an instant the send fixed an hour out: moved to now, because
                // this case is about what that outcome counts and not about the timeout's length.
                finish_due(&emulator, &command_id);
                settles_at(&emulator, row.case, &command_id, "Failed").await;
                let timed_out = delivery_timed_out_count(&emulator, row.case, &command_id).await;
                assert_eq!(
                    timed_out,
                    Some(1),
                    "case {:?}: expected the command to report one node it was not delivered to, \
                     got {timed_out:?}",
                    row.case
                );
            }
            Drive::Cancelled => {
                let command_id = send(&emulator, row.case, &running, &["echo cancelled"]).await;
                // Held BEFORE its move off `Pending`, so there is work in flight for the cancel to
                // stop however long the host takes to get from the send to the cancel.
                hold_pending(&emulator, &command_id);
                let (status, answered) = emulator
                    .ssm(REGION, "CancelCommand", &json!({"CommandId": command_id}))
                    .await;
                assert_eq!(
                    status, 200,
                    "case {:?}: the cancel must be served, got {status}: {answered}",
                    row.case
                );
                settles_at(&emulator, row.case, &command_id, "Cancelled").await;
            }
            Drive::CancelledAfterAFailure => {
                let command_id = send_to(
                    &emulator,
                    row.case,
                    &[running.as_str(), unreachable.as_str()],
                    &["false"],
                )
                .await;
                // PART of the command's work has finished and failed: the node that took the
                // script is moved to the instant its run was owed to finish at, while the node
                // whose guest never came up is still to pick anything up — so the cancel below
                // reaches a command one invocation of has already failed.
                finish_one_invocation_due(&emulator, &command_id, &running);
                invocation_settles_at(&emulator, row.case, &command_id, &running, "Failed").await;
                let (status, answered) = emulator
                    .ssm(REGION, "CancelCommand", &json!({"CommandId": command_id}))
                    .await;
                assert_eq!(
                    status, 200,
                    "case {:?}: the cancel must be served, got {status}: {answered}",
                    row.case
                );
                settles_at(&emulator, row.case, &command_id, "Cancelled").await;
            }
        }
        if let Some(metric) = row.counted {
            *expected.entry(metric).or_default() += 1.0;
        }
        counted_when_published(&emulator, row.case, &expected).await;
    }

    // Every observation is one command, counted in `Count`: the series' own sample count is the
    // number of commands it holds, and no datapoint carries another unit.
    for metric in METRICS {
        let points = datapoints(&emulator, "the published datapoints", metric).await;
        let samples = points
            .iter()
            .filter_map(|point| point["SampleCount"].as_f64())
            .sum::<f64>();
        assert_eq!(
            samples,
            expected[metric],
            "case {metric:?}: expected {} observations, got {samples} from {points:?}",
            expected[metric]
        );
        for point in &points {
            assert_eq!(
                point["Unit"].as_str(),
                Some(COUNT),
                "case {metric:?}: expected every datapoint counted in {COUNT:?}, got {point:?}"
            );
        }
    }
}

/// RULE: the datapoint is owed to the CLOCK, so a client that sends a command and then watches
/// the series — calling nothing of Systems Manager in between — still reads it.
///
/// Nothing is moved through the store here: the send is the last Systems Manager call this case
/// makes, and the invocation's move off `Pending` is owed a span after it
/// (`state::commands::INVOCATION_COMPLETES_AFTER`), so the series is read again until the
/// datapoint the clock owes is in it.
#[tokio::test]
async fn a_command_is_counted_without_another_call_of_systems_manager() {
    let case = "a client that watches the series and calls nothing else";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "metrics-clock-role").await;

    let before = counted(&emulator, case).await;
    assert_eq!(
        before[SUCCEEDED], 0.0,
        "case {case:?}: expected no command counted before the send, got {before:?}"
    );

    let _command_id = send(&emulator, case, &instance, &["echo on the clock"]).await;

    let mut expected = before.clone();
    *expected.entry(SUCCEEDED).or_default() += 1.0;
    counted_when_published(&emulator, case, &expected).await;
}

/// RULE: the series a command's outcome lands in is one CloudWatch holds, so metric discovery
/// reports it under this namespace with no dimension — the identity a reader selects it by.
#[tokio::test]
async fn the_series_a_settled_command_opens_is_discoverable() {
    let case = "the discovered series";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "metrics-listed-role").await;
    let command_id = send(&emulator, case, &instance, &["echo listed"]).await;
    finish_due(&emulator, &command_id);
    settles_at(&emulator, case, &command_id, "Success").await;

    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, answered) = emulator
            .cloudwatch("ListMetrics", &json!({"Namespace": NAMESPACE}))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListMetrics must be served, got {status}: {answered}"
        );
        let listed: Vec<Value> = answered["Metrics"].as_array().cloned().unwrap_or_default();
        let opened = listed.iter().find(|metric| {
            metric["MetricName"].as_str() == Some(SUCCEEDED)
                && metric["Namespace"].as_str() == Some(NAMESPACE)
        });
        if let Some(opened) = opened {
            assert_eq!(
                opened["Dimensions"]
                    .as_array()
                    .map(Vec::len)
                    .unwrap_or_default(),
                0,
                "case {case:?}: expected the series to carry no dimension, got {opened:?}"
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {SUCCEEDED:?} of {NAMESPACE:?} to be listed, got {listed:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
