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
//! answer is the same in substance: `SuspendedState` withholds the ACTION without stopping the
//! policy or the alarm that invokes it — "set the value to true if you don't want Application
//! Auto Scaling to remove capacity when a scaling policy is triggered" — so while the suspension
//! is in force nothing is recorded for the decision in either view (the model's
//! `NotScaledReason$Code` names no value for a suspended direction) and no capacity moves, and
//! the invocation is left unspent. Lifting the suspension while the alarm is still reporting that
//! breach therefore DELIVERS the movement it withheld, exactly as widening a bound delivers the
//! movement that bound withheld
//! ([`a_decision_a_suspended_direction_withholds_is_delivered_when_the_suspension_is_lifted`]).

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
// A suspension withholds the action and nothing else. Suspending a direction neither deletes the
// scaling policies of the target nor the CloudWatch alarms they are wired to, and both go on
// being evaluated — so while the suspension is in force the target keeps the capacity it holds
// and nothing is recorded for the withheld decision in either view of the log, and the
// invocation the alarm raised is left UNSPENT. Lifting the suspension while that alarm is still
// reporting the breach delivers the movement it asks for on the next evaluation, with no fresh
// transition of the alarm needed: the breach that happened under the suspension does not repeat
// itself. Once delivered, that invocation is spent — the alarm standing on in `ALARM` moves
// nothing further — and the alarm's NEXT transition is an invocation of its own, decided against
// the capacity in force then.

/// How long a suspended target is WATCHED for a movement that must never arrive, and a resumed
/// one for a SECOND movement of the same breach.
///
/// Generous: the in-process scaling clock wakes up several times a second, so this covers many
/// passes over the breach the suspension withheld, and nothing in the emulator sleeps for it.
const SUSPENDED_WATCH: Duration = Duration::from_secs(6);

/// One decision a suspended direction withholds: which direction the policy's one step moves
/// in, which `SuspendedState` members the registration suspends, the capacity lifting the
/// suspension delivers, and the capacity the alarm's next FRESH transition lands on.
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
    /// The capacity lifting the suspension delivers: one adjustment from the capacity the target
    /// still holds, since the suspension moved nothing.
    resumed: i64,
    /// The capacity the action the alarm's next fresh transition raises lands on: one adjustment
    /// from the capacity the resumed movement left the target at.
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
        resumed: 7,
        transitioned: 4,
    },
    SuspendedRow {
        case: "a scale-out under DynamicScalingOutSuspended",
        live: 10,
        adjustment: 4,
        comparison_operator: "GreaterThanThreshold",
        step_interval_bound: "MetricIntervalLowerBound",
        suspended: &["DynamicScalingOutSuspended"],
        resumed: 14,
        transitioned: 18,
    },
    SuspendedRow {
        case: "a scale-in under both dynamic directions suspended",
        live: 12,
        adjustment: -2,
        comparison_operator: "LessThanThreshold",
        step_interval_bound: "MetricIntervalUpperBound",
        suspended: &["DynamicScalingInSuspended", "DynamicScalingOutSuspended"],
        resumed: 10,
        transitioned: 8,
    },
    SuspendedRow {
        case: "a scale-out under both dynamic directions suspended",
        live: 8,
        adjustment: 5,
        comparison_operator: "GreaterThanThreshold",
        step_interval_bound: "MetricIntervalLowerBound",
        suspended: &["DynamicScalingInSuspended", "DynamicScalingOutSuspended"],
        resumed: 13,
        transitioned: 18,
    },
];

#[tokio::test]
async fn a_decision_a_suspended_direction_withholds_is_delivered_when_the_suspension_is_lifted() {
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

        // The resume, with the alarm left standing in the SAME state it held throughout: no
        // transition is needed, because the breach it is still reporting is the one the
        // suspension withheld — so the movement it asks for is delivered.
        suspend(&emulator, &target, row.suspended, false, case).await;
        let state = alarm_state(&emulator, alarm_name, case).await;
        assert_eq!(
            state, "ALARM",
            "case {case:?}: expected the alarm to be standing in the state it already held, \
             got {state:?}"
        );
        let delivered = poll_for_capacity(&emulator, cluster, service, row.resumed).await;
        assert_eq!(
            delivered, row.resumed,
            "case {case:?}: expected lifting the suspension to deliver the withheld movement, \
             taking the desiredCount from {} to {}, got {delivered}",
            row.live, row.resumed
        );
        let state = alarm_state(&emulator, alarm_name, case).await;
        assert_eq!(
            state, "ALARM",
            "case {case:?}: expected the delivery to need no transition of the alarm, which \
             stood in ALARM throughout, got {state:?}"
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
                format!("Setting desired count to {}.", row.resumed),
                NOT_SCALED_DESCRIPTION.to_string(),
            ],
            "case {case:?}: expected the delivered movement and the invocation that issued it to \
             be the activities of the withheld decision, got {listed:?}"
        );
        let cause = listed[0]["Cause"].as_str().unwrap_or_default().to_string();
        let expected_cause = alarm_triggered_cause(alarm_name, "the-policy");
        assert_eq!(
            cause, expected_cause,
            "case {case:?}: expected the delivered activity to name the alarm and the policy \
             as {expected_cause:?}, got {cause:?}"
        );

        // The delivery SPENDS that invocation: the alarm standing on in `ALARM` asks for nothing
        // further, for the whole watch.
        let watched = readings_while(&emulator, cluster, service, SUSPENDED_WATCH).await;
        assert_eq!(
            watched,
            vec![row.resumed],
            "case {case:?}: expected the delivered movement to be performed once, so a \
             desiredCount still at {}, got {watched:?}",
            row.resumed
        );

        // And the next TRANSITION of that alarm is an invocation of its own: it applies the one
        // adjustment to the capacity the target holds now, as a second movement.
        emulator.set_alarm_state(alarm_name, "OK").await;
        emulator.set_alarm_state(alarm_name, "ALARM").await;
        let moved = poll_for_capacity(&emulator, cluster, service, row.transitioned).await;
        assert_eq!(
            moved, row.transitioned,
            "case {case:?}: expected the fresh transition to move the desiredCount from {} to \
             {}, got {moved}",
            row.resumed, row.transitioned
        );
        let descriptions: Vec<String> = activities(&emulator, &target, true)
            .await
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
                format!("Setting desired count to {}.", row.resumed),
                NOT_SCALED_DESCRIPTION.to_string(),
            ],
            "case {case:?}: expected the delivered movement and the fresh transition's own, each \
             beside the invocation that issued it, got {descriptions:?}"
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
