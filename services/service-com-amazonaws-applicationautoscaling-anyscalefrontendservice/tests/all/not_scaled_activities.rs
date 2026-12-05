// SPDX-License-Identifier: CC0-1.0

//! WHAT the activity log says when a breaching alarm's scaling decision moves no capacity
//! because the target is already AT the bound the decision asks past.
//!
//! The rules under test:
//!
//! * a decision a registered bound withholds is recorded as a NOT SCALED activity: `StatusCode`
//!   `Failed`, the fixed description of a decision taken on an alarm, and one
//!   `NotScaledReasons` entry whose `Code` is the model's own reason for that bound beside the
//!   bound and the capacity the target was found at;
//! * such an activity is reported ONLY to a caller that asks for it — "specifies whether to
//!   include activities that aren't scaled" — so the default view of the log does not hold it;
//! * a breach that keeps breaching for the same reason adds no further entry; and
//! * widening the bound that withheld the movement delivers it, as a movement of the resource
//!   and a `Successful` activity of its own.
//!
//! The catalog spans both ends of the registered window — the ceiling a scale-out asks past and
//! the floor a scale-in asks past — because the rule is about the bound, not about one
//! direction.
//!
//! A decision a SUSPENDED direction withholds is the other half of the same question, and the
//! answer DIFFERS from the bound's: `SuspendedState` gates the action at the moment the policy is
//! triggered — "set the value to true if you don't want Application Auto Scaling to remove
//! capacity when a scaling policy is triggered" — so while the suspension is in force nothing is
//! recorded for the decision in either view (the model's `NotScaledReason$Code` names no value
//! for a suspended direction), no capacity moves, and the invocation is SPENT by the decline.
//! Clearing the flag is not itself a trigger and drains no queue of withheld actions: capacity
//! moves in the resumed direction only on an invocation a later transition raises, which is then
//! one adjustment from the capacity the target still holds
//! ([`a_decision_a_suspended_direction_withholds_is_dropped_rather_than_replayed`]), and the same
//! holds over the whole sequence a client makes around a load window — suspend a direction and
//! the scheduled dimension, let the other direction move the capacity, breach the suspended one,
//! then resume both flags without touching an alarm
//! ([`resuming_a_scale_in_moved_by_another_direction_replays_no_withheld_breach`] and the rows
//! beside it).

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use super::emulator::{
    alarm_triggered_cause, is_policy_invocation, Emulator, PolicyAlarm,
    POLICY_INVOCATION_DESCRIPTION,
};

/// How long a case polls for what the clock performs: well past the quarter-second the
/// in-process clock waits between passes and the fulfilment span a movement takes.
const POLL_FOR: Duration = Duration::from_secs(25);

/// How long a poll sleeps between reads.
const POLL_EVERY: Duration = Duration::from_millis(200);

/// The metric the suite's alarms watch. Nothing is published for it: the alarm is driven into
/// `ALARM` directly, which is how a client breaches one without a datapoint.
const METRIC_NAMESPACE: &str = "AWS/ECS";
/// See [`METRIC_NAMESPACE`].
const METRIC_NAME: &str = "CPUUtilization";

/// The description every activity that records the INVOCATION an alarm breach raised carries,
/// whether that invocation scaled or a bound withheld the movement
/// ([`POLICY_INVOCATION_DESCRIPTION`]).
const NOT_SCALED_DESCRIPTION: &str = POLICY_INVOCATION_DESCRIPTION;

/// One breach a registered bound withholds.
struct WithheldRow {
    case: &'static str,
    /// The window the target is registered with, one end of which the live capacity sits at.
    registered: (i64, i64),
    /// The capacity the resource holds, which is that end of the window.
    live: i64,
    /// The adjustment the policy's step asks for, which is past that end.
    adjustment: i64,
    /// The comparison that puts the alarm in `ALARM`, which names the direction of the breach.
    comparison_operator: &'static str,
    /// WHICH end of the step's metric interval the bound `0` is: a breach above the threshold
    /// is measured upwards from it, one below it downwards — "if the metric value is above the
    /// breach threshold, the lower bound is inclusive […] otherwise, it's exclusive".
    step_interval_bound: &'static str,
    /// The `NotScaledReason$Code` the decision is recorded with.
    code: &'static str,
    /// The bound the reason reports, as `(MaxCapacity, MinCapacity)` — one of them, since only
    /// the bound that withheld the movement had any part in it.
    reported_bounds: (Option<i64>, Option<i64>),
    /// The window the target is re-registered with afterwards, which widens the bound that
    /// withheld the movement.
    widened: (i64, i64),
    /// The capacity the withheld movement then delivers.
    delivered: i64,
}

/// Both ends of the window a decision can be withheld by. The reason codes are the model's own
/// `NotScaledReason$Code` values for a target already at a bound.
const WITHHELD_ROWS: &[WithheldRow] = &[
    WithheldRow {
        case: "a scale-out against a ceiling the capacity already sits at",
        registered: (1, 5),
        live: 5,
        adjustment: 3,
        comparison_operator: "GreaterThanThreshold",
        step_interval_bound: "MetricIntervalLowerBound",
        code: "AlreadyAtMaxCapacity",
        reported_bounds: (Some(5), None),
        widened: (1, 9),
        delivered: 8,
    },
    WithheldRow {
        case: "a scale-in against a floor the capacity already sits at",
        registered: (4, 20),
        live: 4,
        adjustment: -2,
        comparison_operator: "LessThanThreshold",
        step_interval_bound: "MetricIntervalUpperBound",
        code: "AlreadyAtMinCapacity",
        reported_bounds: (None, Some(4)),
        widened: (1, 20),
        delivered: 2,
    },
];

#[tokio::test]
async fn a_decision_a_bound_withholds_is_recorded_as_a_not_scaled_activity() {
    for row in WITHHELD_ROWS {
        let case = row.case;
        let emulator = Emulator::empty();
        let (cluster, service) = ("scaled", "web");
        let resource_id = emulator.given_ecs_service(cluster, service, row.live).await;
        let target = json!({
            "ServiceNamespace": "ecs",
            "ResourceId": resource_id,
            "ScalableDimension": "ecs:service:DesiredCount",
        });
        register(&emulator, &target, row.registered, case).await;

        let mut policy = target.clone();
        policy["PolicyName"] = json!("the-policy");
        policy["PolicyType"] = json!("StepScaling");
        let mut step = json!({"ScalingAdjustment": row.adjustment});
        step[row.step_interval_bound] = json!(0);
        policy["StepScalingPolicyConfiguration"] = json!({
            "AdjustmentType": "ChangeInCapacity",
            "Cooldown": 0,
            "StepAdjustments": [step],
        });
        let (status, body) = emulator.call("PutScalingPolicy", policy).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected PutScalingPolicy to answer 200, got {status} {body:?}"
        );
        let policy_arn = body["PolicyARN"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a PolicyARN, got {body:?}"))
            .to_string();

        let alarm_name = "the-alarm";
        emulator
            .given_policy_alarm(&PolicyAlarm {
                name: alarm_name,
                policy_arn: &policy_arn,
                metric_namespace: METRIC_NAMESPACE,
                metric_name: METRIC_NAME,
                threshold: 50.0,
                comparison_operator: row.comparison_operator,
            })
            .await;
        emulator.set_alarm_state(alarm_name, "ALARM").await;

        // What the caller that asks for not-scaled activities sees: exactly one, naming the
        // reason the movement was withheld for.
        let withheld = poll_for_not_scaled(&emulator, &target, 1).await;
        assert_eq!(
            withheld.len(),
            1,
            "case {case:?}: expected exactly one not-scaled activity, got {withheld:?}"
        );
        let activity = &withheld[0];
        assert_eq!(
            activity["StatusCode"].as_str().unwrap_or_default(),
            "Failed",
            "case {case:?}: expected the withheld decision to settle Failed, got {activity:?}"
        );
        assert_eq!(
            activity["Description"].as_str().unwrap_or_default(),
            NOT_SCALED_DESCRIPTION,
            "case {case:?}: expected the fixed description of a decision taken on an alarm, got \
             {activity:?}"
        );
        let reason = &activity["NotScaledReasons"][0];
        assert_eq!(
            reason["Code"].as_str().unwrap_or_default(),
            row.code,
            "case {case:?}: expected the reason code {}, got {activity:?}",
            row.code
        );
        assert_eq!(
            (
                reason["MaxCapacity"].as_i64(),
                reason["MinCapacity"].as_i64()
            ),
            row.reported_bounds,
            "case {case:?}: expected the reason to report the bound that withheld the movement \
             as {:?}, got {activity:?}",
            row.reported_bounds
        );
        assert_eq!(
            reason["CurrentCapacity"].as_i64(),
            Some(row.live),
            "case {case:?}: expected the reason to report the live capacity {}, got {activity:?}",
            row.live
        );

        // The default view hides it, and the continuing breach adds nothing to either view.
        let default_view = activities(&emulator, &target, false).await;
        assert!(
            default_view.is_empty(),
            "case {case:?}: expected the default view to hide a not-scaled activity, got \
             {default_view:?}"
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
        let again = activities(&emulator, &target, true).await;
        assert_eq!(
            again.len(),
            1,
            "case {case:?}: expected the continuing breach to add no further entry, got {again:?}"
        );
        let count = emulator.ecs_desired_count(cluster, service).await;
        assert_eq!(
            count, row.live,
            "case {case:?}: expected the withheld decision to move nothing, got {count}"
        );

        // Widening the bound that withheld the movement delivers it.
        register(&emulator, &target, row.widened, case).await;
        let delivered = poll_for_capacity(&emulator, cluster, service, row.delivered).await;
        assert_eq!(
            delivered, row.delivered,
            "case {case:?}: expected the widened window to deliver the withheld movement to {}, \
             got {delivered}",
            row.delivered
        );
        let listed = activities(&emulator, &target, true).await;
        let scaled: Vec<Value> = listed
            .iter()
            .filter(|activity| activity["NotScaledReasons"].is_null())
            .filter(|activity| !is_policy_invocation(activity))
            .cloned()
            .collect();
        assert_eq!(
            scaled.len(),
            1,
            "case {case:?}: expected the delivered movement to be recorded once, got {scaled:?}"
        );
        // And the INVOCATION that delivered it is recorded beside it, settled: what that record
        // reports is that the policy acted, which this service decided by itself.
        let invocations: Vec<&Value> = listed
            .iter()
            .filter(|activity| {
                is_policy_invocation(activity) && activity["NotScaledReasons"].is_null()
            })
            .collect();
        assert_eq!(
            invocations.len(),
            1,
            "case {case:?}: expected the invocation that issued the delivered movement to be \
             recorded once, got {listed:?}"
        );
        assert_eq!(
            invocations[0]["StatusCode"],
            json!("Successful"),
            "case {case:?}: expected that invocation to be settled, got {invocations:?}"
        );
    }
}

/// Register `target` with the window `bounds`.
async fn register(emulator: &Emulator, target: &Value, bounds: (i64, i64), case: &str) {
    let mut request = target.clone();
    request["MinCapacity"] = json!(bounds.0);
    request["MaxCapacity"] = json!(bounds.1);
    let (status, body) = emulator.call("RegisterScalableTarget", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected RegisterScalableTarget to answer 200, got {status} {body:?}"
    );
}

/// Poll until the log holds at least `wanted` not-scaled activities for `target`, and answer
/// the ones it holds.
async fn poll_for_not_scaled(emulator: &Emulator, target: &Value, wanted: usize) -> Vec<Value> {
    let deadline = SystemTime::now() + POLL_FOR;
    let mut last = not_scaled(emulator, target).await;
    while last.len() < wanted && SystemTime::now() < deadline {
        tokio::time::sleep(POLL_EVERY).await;
        last = not_scaled(emulator, target).await;
    }
    last
}

/// The not-scaled activities of `target`, out of the view that holds them.
async fn not_scaled(emulator: &Emulator, target: &Value) -> Vec<Value> {
    activities(emulator, target, true)
        .await
        .into_iter()
        .filter(|activity| !activity["NotScaledReasons"].is_null())
        .collect()
}

/// The activities of `target`, with or without the ones that were not scaled.
async fn activities(emulator: &Emulator, target: &Value, include_not_scaled: bool) -> Vec<Value> {
    let mut request = target.clone();
    request["IncludeNotScaledActivities"] = json!(include_not_scaled);
    let (status, body) = emulator.call("DescribeScalingActivities", request).await;
    assert_eq!(
        status, 200,
        "case \"the activity log\": expected 200, got {status} {body:?}"
    );
    body["ScalingActivities"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Poll the ECS service's `desiredCount` until it reaches `wanted`, answering what it last read.
async fn poll_for_capacity(
    emulator: &Emulator,
    cluster: &str,
    service: &str,
    wanted: i64,
) -> i64 {
    let deadline = SystemTime::now() + POLL_FOR;
    let mut last = emulator.ecs_desired_count(cluster, service).await;
    while last != wanted && SystemTime::now() < deadline {
        tokio::time::sleep(POLL_EVERY).await;
        last = emulator.ecs_desired_count(cluster, service).await;
    }
    last
}

// ---------------------------------------------------------------------------
// A decision a SUSPENDED direction withholds
// ---------------------------------------------------------------------------
//
// A suspension gates the action at the moment the policy is triggered, and nothing else.
// Suspending a direction neither deletes the scaling policies of the target nor the CloudWatch
// alarms they are wired to, and both go on being evaluated — so while the suspension is in force
// the target keeps the capacity it holds and nothing is recorded for the declined decision in
// either view of the log. That decline SPENDS the invocation: lifting the suspension while the
// alarm is still standing in the state it already held performs nothing at all — no movement and
// no activity — because there is no queue of withheld actions to drain. The alarm's next
// TRANSITION is an invocation of its own, and that one is decided against the capacity in force
// then, so the first movement after a resume is one adjustment from the capacity the suspension
// left standing.

/// How long a suspended target is WATCHED for a movement that must never arrive, and a resumed
/// one for the replay of the breach the suspension declined.
///
/// Generous: the in-process scaling clock wakes up several times a second, so this covers many
/// passes over the breach the suspension declined, and nothing in the emulator sleeps for it.
const SUSPENDED_WATCH: Duration = Duration::from_secs(6);

/// One decision a suspended direction withholds: which direction the policy's one step moves
/// in, which `SuspendedState` members the registration suspends, and the capacity the alarm's
/// next FRESH transition — the first invocation raised after the resume — lands on.
struct SuspendedRow {
    case: &'static str,
    /// The capacity the ECS service holds, well inside the registered window, so no bound has
    /// any part in what the rows assert.
    live: i64,
    /// The adjustment the policy's one step states, interpreted as a `ChangeInCapacity`.
    adjustment: i64,
    /// The comparison that puts the alarm in `ALARM`, which names the side of the threshold the
    /// breach is on.
    comparison_operator: &'static str,
    /// WHICH end of the step's metric interval the bound `0` is, for that side.
    step_interval_bound: &'static str,
    /// The `SuspendedState` members the registration sets to `true`, and that the resume sets
    /// back to `false`.
    suspended: &'static [&'static str],
    /// The capacity the action the alarm's next fresh transition raises lands on: one adjustment
    /// from the capacity the target still holds, since neither the suspension nor the resume
    /// moved anything.
    transitioned: i64,
}

/// The window every row registers, wide enough that no bound withholds anything.
const SUSPENDED_WINDOW: (i64, i64) = (1, 30);

/// The rows differ in the direction the withheld movement is in, in the size of the adjustment
/// and in whether the registration suspends that one direction or every dynamic one — the two
/// members are independent flags ("whether scale in […] is suspended", "whether scale out […]
/// is suspended"), so a row that suspends both withholds the same single decision.
const SUSPENDED_ROWS: &[SuspendedRow] = &[
    SuspendedRow {
        case: "a scale-in under DynamicScalingInSuspended",
        live: 10,
        adjustment: -3,
        comparison_operator: "LessThanThreshold",
        step_interval_bound: "MetricIntervalUpperBound",
        suspended: &["DynamicScalingInSuspended"],
        transitioned: 7,
    },
    SuspendedRow {
        case: "a scale-out under DynamicScalingOutSuspended",
        live: 10,
        adjustment: 4,
        comparison_operator: "GreaterThanThreshold",
        step_interval_bound: "MetricIntervalLowerBound",
        suspended: &["DynamicScalingOutSuspended"],
        transitioned: 14,
    },
    SuspendedRow {
        case: "a scale-in under both dynamic directions suspended",
        live: 12,
        adjustment: -2,
        comparison_operator: "LessThanThreshold",
        step_interval_bound: "MetricIntervalUpperBound",
        suspended: &["DynamicScalingInSuspended", "DynamicScalingOutSuspended"],
        transitioned: 10,
    },
    SuspendedRow {
        case: "a scale-out under both dynamic directions suspended",
        live: 8,
        adjustment: 5,
        comparison_operator: "GreaterThanThreshold",
        step_interval_bound: "MetricIntervalLowerBound",
        suspended: &["DynamicScalingInSuspended", "DynamicScalingOutSuspended"],
        transitioned: 13,
    },
];

#[tokio::test]
async fn a_decision_a_suspended_direction_withholds_is_dropped_rather_than_replayed() {
    for row in SUSPENDED_ROWS {
        let case = row.case;
        let emulator = Emulator::empty();
        let (cluster, service) = ("suspended", "web");
        let resource_id = emulator.given_ecs_service(cluster, service, row.live).await;
        let target = json!({
            "ServiceNamespace": "ecs",
            "ResourceId": resource_id,
            "ScalableDimension": "ecs:service:DesiredCount",
        });
        register(&emulator, &target, SUSPENDED_WINDOW, case).await;
        suspend(&emulator, &target, row.suspended, true, case).await;

        let mut policy = target.clone();
        policy["PolicyName"] = json!("the-policy");
        policy["PolicyType"] = json!("StepScaling");
        let mut step = json!({"ScalingAdjustment": row.adjustment});
        step[row.step_interval_bound] = json!(0);
        policy["StepScalingPolicyConfiguration"] = json!({
            "AdjustmentType": "ChangeInCapacity",
            // No wait of its own comes into any row: each row's policy acts once.
            "Cooldown": 0,
            "StepAdjustments": [step],
        });
        let (status, body) = emulator.call("PutScalingPolicy", policy).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected PutScalingPolicy to answer 200, got {status} {body:?}"
        );
        let policy_arn = body["PolicyARN"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a PolicyARN, got {body:?}"))
            .to_string();

        let alarm_name = "the-alarm";
        emulator
            .given_policy_alarm(&PolicyAlarm {
                name: alarm_name,
                policy_arn: &policy_arn,
                metric_namespace: METRIC_NAMESPACE,
                metric_name: METRIC_NAME,
                threshold: 50.0,
                comparison_operator: row.comparison_operator,
            })
            .await;
        emulator.set_alarm_state(alarm_name, "ALARM").await;

        // The suspension withholds the movement, for the whole watch, and records nothing for
        // the decision in either view of the log.
        let watched = readings_while(&emulator, cluster, service, SUSPENDED_WATCH).await;
        assert_eq!(
            watched,
            vec![row.live],
            "case {case:?}: expected the suspended direction to leave the desiredCount at {}, \
             got {watched:?}",
            row.live
        );
        for include_not_scaled in [false, true] {
            let listed = activities(&emulator, &target, include_not_scaled).await;
            assert!(
                listed.is_empty(),
                "case {case:?}: expected no activity with IncludeNotScaledActivities \
                 {include_not_scaled}, got {listed:?}"
            );
        }

        // The resume, with the alarm left standing in the SAME state it held throughout: the
        // invocation the suspension declined is gone, so the resume is not a trigger and nothing
        // moves and nothing is recorded for the whole watch after it.
        suspend(&emulator, &target, row.suspended, false, case).await;
        let state = alarm_state(&emulator, alarm_name, case).await;
        assert_eq!(
            state, "ALARM",
            "case {case:?}: expected the alarm to be standing in the state it already held, \
             got {state:?}"
        );
        let watched = readings_while(&emulator, cluster, service, SUSPENDED_WATCH).await;
        assert_eq!(
            watched,
            vec![row.live],
            "case {case:?}: expected the resume to replay nothing, so a desiredCount still at \
             {}, got {watched:?}",
            row.live
        );
        let state = alarm_state(&emulator, alarm_name, case).await;
        assert_eq!(
            state, "ALARM",
            "case {case:?}: expected the alarm to have stood in ALARM across the resume, got \
             {state:?}"
        );
        for include_not_scaled in [false, true] {
            let listed = activities(&emulator, &target, include_not_scaled).await;
            assert!(
                listed.is_empty(),
                "case {case:?}: expected the resume to record no activity with \
                 IncludeNotScaledActivities {include_not_scaled}, got {listed:?}"
            );
        }

        // And the next TRANSITION of that alarm is an invocation of its own: it applies the one
        // adjustment to the capacity the target still holds, as the first movement of the target.
        emulator.set_alarm_state(alarm_name, "OK").await;
        emulator.set_alarm_state(alarm_name, "ALARM").await;
        let moved = poll_for_capacity(&emulator, cluster, service, row.transitioned).await;
        assert_eq!(
            moved, row.transitioned,
            "case {case:?}: expected the fresh transition to move the desiredCount from {} to \
             {}, got {moved}",
            row.live, row.transitioned
        );
        let listed = activities(&emulator, &target, true).await;
        let descriptions: Vec<String> = listed
            .iter()
            .map(|activity| {
                activity["Description"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        assert_eq!(
            descriptions,
            vec![
                format!("Setting desired count to {}.", row.transitioned),
                NOT_SCALED_DESCRIPTION.to_string(),
            ],
            "case {case:?}: expected the fresh transition's movement, beside the invocation that \
             issued it, to be the activities of the target, got {listed:?}"
        );
        let cause = listed[0]["Cause"].as_str().unwrap_or_default().to_string();
        let expected_cause = alarm_triggered_cause(alarm_name, "the-policy");
        assert_eq!(
            cause, expected_cause,
            "case {case:?}: expected that activity to name the alarm and the policy as \
             {expected_cause:?}, got {cause:?}"
        );
    }
}

/// Set every `members` flag of `target`'s `SuspendedState` to `suspended`.
async fn suspend(
    emulator: &Emulator,
    target: &Value,
    members: &[&str],
    suspended: bool,
    case: &str,
) {
    let mut state = json!({});
    for member in members {
        state[*member] = json!(suspended);
    }
    let mut request = target.clone();
    request["SuspendedState"] = state;
    let (status, body) = emulator.call("RegisterScalableTarget", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the SuspendedState upsert ({members:?} = {suspended}) to \
         answer 200, got {status} {body:?}"
    );
}

/// Read the ECS service's `desiredCount` for the whole of `watch`, answering every DISTINCT
/// capacity it was reported at in the order they were read.
///
/// The loop is what a case expecting NO movement fails on: a movement arriving on any of the
/// scaling clock's wake-ups inside the watch is one of the readings.
async fn readings_while(
    emulator: &Emulator,
    cluster: &str,
    service: &str,
    watch: Duration,
) -> Vec<i64> {
    let deadline = SystemTime::now() + watch;
    let mut readings: Vec<i64> = Vec::new();
    loop {
        let count = emulator.ecs_desired_count(cluster, service).await;
        if readings.last() != Some(&count) {
            readings.push(count);
        }
        if SystemTime::now() >= deadline {
            return readings;
        }
        tokio::time::sleep(POLL_EVERY).await;
    }
}

/// The `StateValue` CloudWatch reports for one alarm.
async fn alarm_state(emulator: &Emulator, alarm_name: &str, case: &str) -> String {
    let (status, body) = emulator
        .call_cloudwatch("DescribeAlarms", json!({"AlarmNames": [alarm_name]}))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeAlarms to answer 200, got {status} {body:?}"
    );
    body["MetricAlarms"][0]["StateValue"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

// ---------------------------------------------------------------------------
// The MAINTENANCE WINDOW a client suspends a direction for
// ---------------------------------------------------------------------------
//
// The sequence a client that suspends scale-in for a load window actually makes: suspend the
// direction it does not want together with the scheduled dimension, let the OTHER direction move
// the capacity, breach the suspended direction and leave its alarm breaching, then resume both
// flags without touching any alarm. Resuming is not a trigger and drains no queue, so the dead
// window after it must show the capacity the suspension left standing and an activity log that
// gained nothing — and the ONE adjustment the suspended policy states arrives on the alarm's
// next transition, computed from that standing capacity.

/// The `SuspendedState` member the scheduled dimension is suspended and resumed through, named
/// in the same call as the dynamic one: "Whether scheduled scaling is suspended"
/// (`SuspendedState$ScheduledScalingSuspended`).
const SCHEDULED_MEMBER: &str = "ScheduledScalingSuspended";

/// The policy of the direction the registration suspends, and the one in the other direction.
const HELD_POLICY: &str = "held-policy";
/// See [`HELD_POLICY`].
const OTHER_POLICY: &str = "other-policy";
/// The alarm wired to each of them.
const HELD_ALARM: &str = "held-alarm";
/// See [`HELD_ALARM`].
const OTHER_ALARM: &str = "other-alarm";

/// The threshold both alarms of a row compare against; the rows drive the alarm states directly,
/// so the value only has to be one both comparisons can be stated against.
const MAINTENANCE_THRESHOLD: f64 = 50.0;

/// One maintenance window: the registered capacity window, the capacity the ECS service starts
/// at, which direction is suspended, the one step that direction's policy states, what the other
/// direction moves the capacity to first, and the capacity the first transition after the resume
/// lands on.
struct MaintenanceRow {
    case: &'static str,
    registered: (i64, i64),
    live: i64,
    /// Whether SCALE IN is the suspended direction; otherwise scale out is.
    suspend_scale_in: bool,
    /// How the suspended policy's one step is interpreted (`AdjustmentType`), and the adjustment
    /// it states.
    held_adjustment_type: &'static str,
    held_adjustment: i64,
    /// The `ChangeInCapacity` adjustment of the policy in the OTHER direction, which moves the
    /// capacity before the suspended direction breaches — or `None` for a row where the capacity
    /// the suspension holds is the one the target was registered at.
    other_adjustment: Option<i64>,
    /// The capacity the target holds while the suspended direction's breach is withheld, and
    /// across the resume.
    held_capacity: i64,
    /// The capacity the alarm's first transition AFTER the resume lands on: one adjustment from
    /// [`Self::held_capacity`], clamped into the registered window.
    after_transition: i64,
}

impl MaintenanceRow {
    /// The `SuspendedState` member of the direction this row suspends.
    fn suspended_member(&self) -> &'static str {
        if self.suspend_scale_in {
            // "DynamicScalingInSuspended — Whether scale in by a target tracking scaling policy
            // or a step scaling policy is suspended."
            "DynamicScalingInSuspended"
        } else {
            // "DynamicScalingOutSuspended — Whether scale out by a target tracking scaling
            // policy or a step scaling policy is suspended."
            "DynamicScalingOutSuspended"
        }
    }

    /// The `ComparisonOperator` of the suspended direction's alarm: the side of the threshold a
    /// breach of that direction is on.
    fn held_comparison(&self) -> &'static str {
        if self.suspend_scale_in {
            "LessThanThreshold"
        } else {
            "GreaterThanThreshold"
        }
    }

    /// WHICH end of the suspended step's metric interval the bound `0` is, for that side.
    fn held_interval_bound(&self) -> &'static str {
        if self.suspend_scale_in {
            "MetricIntervalUpperBound"
        } else {
            "MetricIntervalLowerBound"
        }
    }

    /// The same two, for the direction that is not suspended.
    fn other_comparison(&self) -> &'static str {
        if self.suspend_scale_in {
            "GreaterThanThreshold"
        } else {
            "LessThanThreshold"
        }
    }

    /// See [`Self::other_comparison`].
    fn other_interval_bound(&self) -> &'static str {
        if self.suspend_scale_in {
            "MetricIntervalLowerBound"
        } else {
            "MetricIntervalUpperBound"
        }
    }

    /// The `SuspendedState` members a row suspends and resumes TOGETHER.
    fn members(&self) -> [&'static str; 2] {
        [self.suspended_member(), SCHEDULED_MEMBER]
    }
}

/// The rows differ in the suspended direction, in whether another direction moved the capacity
/// the suspension then holds, in how the suspended step is interpreted, and in whether the
/// adjustment the resumed direction eventually applies lands inside the registered window or past
/// its floor.
const MAINTENANCE_ROWS: &[MaintenanceRow] = &[
    MaintenanceRow {
        case: "a scale-in suspended after a scale-out moved the capacity",
        registered: (1, 40),
        live: 8,
        suspend_scale_in: true,
        held_adjustment_type: "ChangeInCapacity",
        held_adjustment: -3,
        other_adjustment: Some(3),
        held_capacity: 11,
        after_transition: 8,
    },
    MaintenanceRow {
        case: "a scale-out suspended after a scale-in moved the capacity",
        registered: (1, 40),
        live: 10,
        suspend_scale_in: false,
        held_adjustment_type: "ChangeInCapacity",
        held_adjustment: 4,
        other_adjustment: Some(-2),
        held_capacity: 8,
        after_transition: 12,
    },
    MaintenanceRow {
        case: "a percentage scale-in suspended with nothing else moving the capacity",
        registered: (2, 20),
        live: 8,
        suspend_scale_in: true,
        held_adjustment_type: "PercentChangeInCapacity",
        // A quarter of the capacity in force: 25% of 8 is 2 units, taken toward zero.
        held_adjustment: -25,
        other_adjustment: None,
        held_capacity: 8,
        after_transition: 6,
    },
    MaintenanceRow {
        case: "a suspended scale-in whose step undershoots the registered floor",
        registered: (5, 20),
        live: 6,
        suspend_scale_in: true,
        held_adjustment_type: "ChangeInCapacity",
        // 6 - 4 is below the floor, and an adjustment that undershoots a bound is performed AT
        // the bound.
        held_adjustment: -4,
        other_adjustment: None,
        held_capacity: 6,
        after_transition: 5,
    },
];

/// Put one step scaling policy carrying a single step, and answer its `PolicyARN`.
async fn put_one_step_policy(
    emulator: &Emulator,
    target: &Value,
    policy_name: &str,
    adjustment_type: &str,
    adjustment: i64,
    interval_bound: &str,
    case: &str,
) -> String {
    let mut step = json!({"ScalingAdjustment": adjustment});
    step[interval_bound] = json!(0);
    let mut request = target.clone();
    request["PolicyName"] = json!(policy_name);
    request["PolicyType"] = json!("StepScaling");
    request["StepScalingPolicyConfiguration"] = json!({
        "AdjustmentType": adjustment_type,
        // No wait of either policy's own comes into any row: each acts once.
        "Cooldown": 0,
        "StepAdjustments": [step],
    });
    let (status, body) = emulator.call("PutScalingPolicy", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected PutScalingPolicy to answer 200 for {policy_name}, got {status} \
         {body:?}"
    );
    body["PolicyARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a PolicyARN, got {body:?}"))
        .to_string()
}

/// Wire one alarm to `policy_arn`, breaching on the side of the threshold `comparison_operator`
/// names.
async fn given_alarm(
    emulator: &Emulator,
    alarm_name: &str,
    policy_arn: &str,
    comparison_operator: &str,
) {
    emulator
        .given_policy_alarm(&PolicyAlarm {
            name: alarm_name,
            policy_arn,
            metric_namespace: METRIC_NAMESPACE,
            metric_name: METRIC_NAME,
            threshold: MAINTENANCE_THRESHOLD,
            comparison_operator,
        })
        .await;
}

/// Drive one row's maintenance window end to end.
async fn drive_maintenance_window(row: &MaintenanceRow) {
    let case = row.case;
    let emulator = Emulator::empty();
    let (cluster, service) = ("maintenance", "web");
    let resource_id = emulator.given_ecs_service(cluster, service, row.live).await;
    let target = json!({
        "ServiceNamespace": "ecs",
        "ResourceId": resource_id,
        "ScalableDimension": "ecs:service:DesiredCount",
    });
    register(&emulator, &target, row.registered, case).await;
    suspend(&emulator, &target, &row.members(), true, case).await;

    let held_arn = put_one_step_policy(
        &emulator,
        &target,
        HELD_POLICY,
        row.held_adjustment_type,
        row.held_adjustment,
        row.held_interval_bound(),
        case,
    )
    .await;
    given_alarm(&emulator, HELD_ALARM, &held_arn, row.held_comparison()).await;

    // The other direction moves the capacity the suspension then holds, where the row has one.
    // Its alarm leaves `ALARM` afterwards: the series the two watch cannot be on both sides of
    // the threshold at once.
    if let Some(adjustment) = row.other_adjustment {
        let other_arn = put_one_step_policy(
            &emulator,
            &target,
            OTHER_POLICY,
            "ChangeInCapacity",
            adjustment,
            row.other_interval_bound(),
            case,
        )
        .await;
        given_alarm(&emulator, OTHER_ALARM, &other_arn, row.other_comparison()).await;
        emulator.set_alarm_state(OTHER_ALARM, "ALARM").await;
        let moved = poll_for_capacity(&emulator, cluster, service, row.held_capacity).await;
        assert_eq!(
            moved, row.held_capacity,
            "case {case:?}: expected the unsuspended direction to move the desiredCount from {} \
             to {}, got {moved}",
            row.live, row.held_capacity
        );
        emulator.set_alarm_state(OTHER_ALARM, "OK").await;
    }

    // The suspended direction breaches, and its alarm stays in `ALARM`: nothing moves for the
    // whole watch.
    emulator.set_alarm_state(HELD_ALARM, "ALARM").await;
    let watched = readings_while(&emulator, cluster, service, SUSPENDED_WATCH).await;
    assert_eq!(
        watched,
        vec![row.held_capacity],
        "case {case:?}: expected the suspended direction to leave the desiredCount at {}, got \
         {watched:?}",
        row.held_capacity
    );
    let before = activities(&emulator, &target, true).await.len();

    // The resume clears both flags and touches no alarm. The invocation the suspension declined
    // is spent, so the dead window after it holds the same capacity and the same log.
    suspend(&emulator, &target, &row.members(), false, case).await;
    let state = alarm_state(&emulator, HELD_ALARM, case).await;
    assert_eq!(
        state, "ALARM",
        "case {case:?}: expected the suspended direction's alarm to be standing in the state it \
         already held, got {state:?}"
    );
    let watched = readings_while(&emulator, cluster, service, SUSPENDED_WATCH).await;
    assert_eq!(
        watched,
        vec![row.held_capacity],
        "case {case:?}: expected the resume to replay nothing, so a desiredCount still at {}, \
         got {watched:?}",
        row.held_capacity
    );
    let after = activities(&emulator, &target, true).await;
    assert_eq!(
        after.len(),
        before,
        "case {case:?}: expected the resume to record no activity of its own, got {after:?}"
    );
    let state = alarm_state(&emulator, HELD_ALARM, case).await;
    assert_eq!(
        state, "ALARM",
        "case {case:?}: expected the alarm to have stood in ALARM across the resume, got \
         {state:?}"
    );

    // The alarm's first TRANSITION after the resume is an invocation of its own: it applies the
    // row's one adjustment to the capacity the suspension left standing.
    emulator.set_alarm_state(HELD_ALARM, "OK").await;
    emulator.set_alarm_state(HELD_ALARM, "ALARM").await;
    let moved = poll_for_capacity(&emulator, cluster, service, row.after_transition).await;
    assert_eq!(
        moved, row.after_transition,
        "case {case:?}: expected the first transition after the resume to move the desiredCount \
         from {} to {}, got {moved}",
        row.held_capacity, row.after_transition
    );
    let listed = activities(&emulator, &target, true).await;
    assert_eq!(
        listed.len(),
        before + 2,
        "case {case:?}: expected that transition to add its movement and the invocation that \
         issued it, got {listed:?}"
    );
    let newest = &listed[0];
    assert_eq!(
        newest["Description"],
        json!(format!(
            "Setting desired count to {}.",
            row.after_transition
        )),
        "case {case:?}: expected the newest activity to be the movement that transition raised, \
         got {newest:?}"
    );
    assert_eq!(
        listed[1]["Description"],
        json!(NOT_SCALED_DESCRIPTION),
        "case {case:?}: expected the invocation record beside that movement, got {listed:?}"
    );
    assert_eq!(
        newest["Cause"],
        json!(alarm_triggered_cause(HELD_ALARM, HELD_POLICY)),
        "case {case:?}: expected that activity to name the alarm and the policy, got {newest:?}"
    );
}

#[tokio::test]
async fn resuming_a_scale_in_moved_by_another_direction_replays_no_withheld_breach() {
    drive_maintenance_window(&MAINTENANCE_ROWS[0]).await;
}

#[tokio::test]
async fn resuming_a_scale_out_moved_by_another_direction_replays_no_withheld_breach() {
    drive_maintenance_window(&MAINTENANCE_ROWS[1]).await;
}

#[tokio::test]
async fn resuming_a_percentage_scale_in_replays_no_withheld_breach() {
    drive_maintenance_window(&MAINTENANCE_ROWS[2]).await;
}

#[tokio::test]
async fn resuming_a_scale_in_that_undershoots_the_floor_replays_no_withheld_breach() {
    drive_maintenance_window(&MAINTENANCE_ROWS[3]).await;
}
