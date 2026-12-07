// SPDX-License-Identifier: CC0-1.0

//! WHAT the activity log holds for ONE capacity movement an alarm-driven policy delivered.
//!
//! The rule under test: a delivered capacity movement appends exactly ONE scaling activity to
//! the target's history, and that activity NAMES the capacity it set —
//! `ScalingActivity$Description` is "a simple description of what action the scaling activity
//! intends to accomplish", rendered as `Setting <scaling property> to <N>.` from the property
//! phrasing of the scalable dimension and the capacity actually set (the policy's adjustment
//! clamped into the target's registered window) — while the alarm and the policy that caused it
//! are carried by `ScalingActivity$Cause`, "a simple description of what caused the scaling
//! activity to happen". The fixed text that names the trigger instead of a capacity belongs only
//! to an activity that moved NOTHING and carries its `NotScaledReasons`, "only available when
//! IncludeNotScaledActivities is set to true" (`crate::not_scaled_activities` pins that half).
//!
//! The rows differ along what the rule generalises over: the scalable DIMENSION, and so the
//! property phrasing its activities use and whether this emulator owns the service holding the
//! scaled resource; the DIRECTION the movement goes; the magnitude of the step; and whether the
//! capacity the step asked for landed inside the registered window or was held at its ceiling.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use super::emulator::{
    alarm_triggered_cause, is_not_scaled_record, resource_id_for, Emulator, PolicyAlarm,
};

/// How long a row polls for what the clock performs: well past the quarter-second the in-process
/// clock waits between passes and the span a movement takes to be fulfilled.
const POLL_FOR: Duration = Duration::from_secs(25);

/// How long a row keeps WATCHING the log once the movement is there, so a second record written
/// by a later pass of the clock is caught rather than missed by a single look.
const WATCH_FOR: Duration = Duration::from_secs(5);

/// How long a poll or a watch sleeps between reads.
const POLL_EVERY: Duration = Duration::from_millis(200);

/// The metric the rows' alarms watch, and the threshold a step's interval is measured from.
/// Nothing is published for it: each row drives its alarm into `ALARM` directly, which is how a
/// client breaches one without a datapoint.
const METRIC_NAMESPACE: &str = "Emulator/OneActivityPerMovement";
const METRIC_NAME: &str = "Load";
const THRESHOLD: f64 = 50.0;

/// The policy each row puts, and the alarm whose `AlarmActions` name it.
const POLICY: &str = "one-record";
const ALARM: &str = "one-record-alarm";

/// The wait the policy asks for, in seconds ("the amount of time, in seconds, to wait for a
/// previous scaling activity to take effect", `StepScalingPolicyConfiguration$Cooldown`): far
/// longer than a row lives, so the one movement a row drives is the only one its log can hold.
const COOLDOWN: i64 = 900;

/// One delivered movement to pin.
struct Row {
    case: &'static str,
    /// The dimension the target is registered on, which is what decides the property phrasing.
    dimension: &'static str,
    /// The capacity the resource holds going in, inside the registered window.
    starting: i64,
    /// The window the target is registered with.
    window: (i64, i64),
    /// The `ScalingAdjustment` of the policy's single step, read as `ChangeInCapacity`.
    adjustment: i64,
    /// Whether the step covers the interval ABOVE the alarm's threshold, which is also the side
    /// the alarm's comparison breaches on.
    above: bool,
    /// The capacity the movement lands on: the adjustment applied to `starting` and clamped into
    /// `window`.
    scaled: i64,
    /// The scaling property the activity's `Description` names, in the words that namespace's
    /// own activities use.
    ///
    /// Source: the model's `DescribeScalingActivities` example sentence for
    /// `ecs:service:DesiredCount` ("Setting desired count to 1.") and the scaling property each
    /// `ScalableDimension` value names
    /// (`smithy_query(query="shape",shape="com.amazonaws.applicationautoscaling#ScalableDimension")`),
    /// with the owning service's own noun for a namespace that names the resource type too.
    property: &'static str,
}

/// The dimensions span the phrasings the rule renders from: a property the dimension names
/// outright, the other capacity of the same resource type, a namespace whose activities name the
/// resource type before the property, and the one dimension whose own resource type and property
/// are placeholders. The directions and magnitudes span what the adjustment can do, including a
/// step that asks past the registered ceiling and is held there.
const CATALOG: &[Row] = &[
    Row {
        case: "a DynamoDB table's read capacity scaled out",
        dimension: "dynamodb:table:ReadCapacityUnits",
        starting: 2,
        window: (1, 20),
        adjustment: 4,
        above: true,
        scaled: 6,
        property: "read capacity units",
    },
    Row {
        case: "a DynamoDB table's write capacity scaled in",
        dimension: "dynamodb:table:WriteCapacityUnits",
        starting: 8,
        window: (1, 20),
        adjustment: -5,
        above: false,
        scaled: 3,
        property: "write capacity units",
    },
    Row {
        case: "an ECS service's task count held at the registered ceiling",
        dimension: "ecs:service:DesiredCount",
        starting: 1,
        window: (1, 3),
        adjustment: 5,
        above: true,
        scaled: 3,
        property: "desired count",
    },
    Row {
        case: "an Amazon Keyspaces table, whose activities name the resource type too",
        dimension: "cassandra:table:ReadCapacityUnits",
        starting: 1,
        window: (1, 10),
        adjustment: 3,
        above: true,
        scaled: 4,
        property: "table read capacity units",
    },
];

#[tokio::test]
async fn a_delivered_movement_records_one_activity_naming_the_capacity_it_set() {
    for row in CATALOG {
        a_delivered_movement_records_one_activity(row).await;
    }
}

/// Drive ONE row end to end and assert the rule on it.
async fn a_delivered_movement_records_one_activity(row: &Row) {
    let case = row.case;
    let emulator = Emulator::empty();
    let target = given_target(&emulator, row).await;
    given_breaching_policy(&emulator, row, &target).await;

    // The movement the breach asked for, as the log reports it once the clock has performed it.
    let expected_description = format!("Setting {} to {}.", row.property, row.scaled);
    let listed = poll_for_activities(&emulator, &target, 1).await;
    assert_eq!(
        listed.len(),
        1,
        "case {case:?}: expected the one activity the delivered movement records, got {listed:?}"
    );
    let activity = &listed[0];
    assert_eq!(
        activity["Description"],
        json!(expected_description),
        "case {case:?}: expected Description {expected_description:?}, got {activity:?}"
    );
    assert!(
        !is_not_scaled_record(activity),
        "case {case:?}: expected the delivered movement to name the capacity it set rather than \
         carry the wording of a decision that moved nothing, got {activity:?}"
    );
    let expected_cause = alarm_triggered_cause(ALARM, POLICY);
    assert_eq!(
        activity["Cause"],
        json!(expected_cause),
        "case {case:?}: expected the alarm and the policy to be named by Cause as \
         {expected_cause:?}, got {activity:?}"
    );
    assert_eq!(
        activity["NotScaledReasons"],
        Value::Null,
        "case {case:?}: expected a delivered movement to carry no NotScaledReasons, got \
         {activity:?}"
    );

    // And it stays the ONE activity while the alarm goes on standing in `ALARM`: a client
    // counting scaling events counts one per movement, in either view of the log.
    let deadline = SystemTime::now() + WATCH_FOR;
    loop {
        for include_not_scaled in [false, true] {
            let held = activities(&emulator, &target, include_not_scaled).await;
            assert_eq!(
                held.len(),
                1,
                "case {case:?}: expected the one movement to stay the only activity with \
                 IncludeNotScaledActivities {include_not_scaled}, got {held:?}"
            );
            assert_eq!(
                held[0]["Description"],
                json!(expected_description),
                "case {case:?}: expected the log to go on reporting {expected_description:?}, \
                 got {held:?}"
            );
        }
        if SystemTime::now() >= deadline {
            break;
        }
        tokio::time::sleep(POLL_EVERY).await;
    }
}

/// Create the resource the row's dimension names where this emulator owns the service it lives
/// in, register the scalable target on it, and answer the three identity members of that target.
async fn given_target(emulator: &Emulator, row: &Row) -> Value {
    let case = row.case;
    let namespace = row.dimension.split(':').next().unwrap_or_default();
    let resource_id = resource_id_for(row.dimension);
    emulator
        .given_resource(namespace, &resource_id, row.starting)
        .await;
    let target = json!({
        "ServiceNamespace": namespace,
        "ResourceId": resource_id,
        "ScalableDimension": row.dimension,
    });
    let mut registration = target.clone();
    registration["MinCapacity"] = json!(row.window.0);
    registration["MaxCapacity"] = json!(row.window.1);
    let (status, body) = emulator.call("RegisterScalableTarget", registration).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected RegisterScalableTarget to answer 200, got {status} {body:?}"
    );
    let listed = activities(emulator, &target, true).await;
    assert!(
        listed.is_empty(),
        "case {case:?}: expected a registration inside the window to record nothing, got \
         {listed:?}"
    );
    target
}

/// Put the row's step scaling policy and breach the alarm whose actions name it.
async fn given_breaching_policy(emulator: &Emulator, row: &Row, target: &Value) {
    let case = row.case;
    let mut policy = target.clone();
    policy["PolicyName"] = json!(POLICY);
    policy["PolicyType"] = json!("StepScaling");
    // "If the metric value is above the breach threshold, the lower bound is inclusive […]
    // Otherwise, it's exclusive" (`StepAdjustment$MetricIntervalLowerBound`), so the step of a
    // breach above the threshold is the interval that opens at it and the step of one below is
    // the interval that closes there.
    let mut step = json!({"ScalingAdjustment": row.adjustment});
    if row.above {
        step["MetricIntervalLowerBound"] = json!(0);
    } else {
        step["MetricIntervalUpperBound"] = json!(0);
    }
    policy["StepScalingPolicyConfiguration"] = json!({
        "AdjustmentType": "ChangeInCapacity",
        "Cooldown": COOLDOWN,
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
    emulator
        .given_policy_alarm(&PolicyAlarm {
            name: ALARM,
            policy_arn: &policy_arn,
            metric_namespace: METRIC_NAMESPACE,
            metric_name: METRIC_NAME,
            threshold: THRESHOLD,
            comparison_operator: if row.above {
                "GreaterThanThreshold"
            } else {
                "LessThanThreshold"
            },
        })
        .await;
    emulator.set_alarm_state(ALARM, "ALARM").await;
}

/// Poll until the log holds at least `wanted` activities for `target`, and answer what it holds.
///
/// The wait is on that CONDITION — the clock performs the breach at an instant of its own and
/// nothing in the emulator sleeps for it — bounded by [`POLL_FOR`] so a failure is a failure
/// rather than a hang.
async fn poll_for_activities(emulator: &Emulator, target: &Value, wanted: usize) -> Vec<Value> {
    let deadline = SystemTime::now() + POLL_FOR;
    let mut listed = activities(emulator, target, true).await;
    while listed.len() < wanted && SystemTime::now() < deadline {
        tokio::time::sleep(POLL_EVERY).await;
        listed = activities(emulator, target, true).await;
    }
    listed
}

/// The scaling activities of `target`, newest first, in the view `include_not_scaled` asks for.
async fn activities(emulator: &Emulator, target: &Value, include_not_scaled: bool) -> Vec<Value> {
    let mut request = target.clone();
    request["IncludeNotScaledActivities"] = json!(include_not_scaled);
    let (status, body) = emulator.call("DescribeScalingActivities", request).await;
    assert_eq!(
        status, 200,
        "expected DescribeScalingActivities to answer 200, got {status} {body:?}"
    );
    body["ScalingActivities"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}
