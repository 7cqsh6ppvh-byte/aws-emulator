// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for HOW MANY scaling activities one scaling decision leaves, and what each
//! of them is described as.
//!
//! The RULE under test: one scaling decision an alarm breach raises leaves exactly ONE entry in
//! the activity log `DescribeScalingActivities` reports — the capacity movement it issued,
//! described by the capacity it set ("Setting desired count to 5.") — and the fixed description
//! that names the trigger rather than a capacity belongs ONLY to a decision that moved nothing,
//! which is the not-scaled activity carrying `StatusCode` `Failed` and a `NotScaledReasons`
//! entry. So the count of entries a client reads is the count of actions taken, and the
//! `Description` of each names the capacity that action set.
//!
//! The rows span the class the rule generalises over rather than one recorded call: the resource
//! kind and so the capacity NOUN the movement is described by, the DIRECTION the capacity moves
//! in, and the magnitude it moves by — plus the row the registered window withholds, which is
//! the one case the trigger wording answers. Every row drives the real wire path: a step scaling
//! policy wired to a CloudWatch alarm, breached through `SetAlarmState`, with the capacity read
//! back from the service that OWNS the scaled resource.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::emulator::{
    alarm_triggered_cause, is_not_scaled_record, Emulator, PolicyAlarm, NOT_SCALED_DESCRIPTION,
};

/// How long a case polls for what the clock performs: well past the quarter-second the
/// in-process clock waits between passes and the span a movement takes to be fulfilled.
const CLOCK_WAIT: Duration = Duration::from_secs(30);

/// How long a poll sleeps between reads.
const CLOCK_POLL: Duration = Duration::from_millis(100);

/// The metric the suite's alarms watch. Nothing is published for it: the alarm is driven into
/// `ALARM` directly, which is how a client breaches one without a datapoint.
const METRIC_NAMESPACE: &str = "AWS/ApplicationAutoScalingSuite";
/// See [`METRIC_NAMESPACE`].
const METRIC_NAME: &str = "Utilization";
/// The threshold a step adjustment's interval is measured from.
const THRESHOLD: f64 = 50.0;
/// The name every row's policy is put under.
const POLICY_NAME: &str = "one-activity";

/// Which resource a row's scalable target scales, and so where its capacity is read back from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scaled {
    /// An `ecs:service:DesiredCount` target: the capacity is the service's `desiredCount`.
    EcsDesiredCount,
    /// A `dynamodb:table:ReadCapacityUnits` target.
    DynamodbRead,
    /// A `dynamodb:table:WriteCapacityUnits` target.
    DynamodbWrite,
}

/// The cluster every `ecs` row's service runs in.
const CLUSTER: &str = "scaled";
/// The service every `ecs` row scales.
const SERVICE: &str = "web";
/// The table every `dynamodb` row scales.
const TABLE: &str = "orders";

impl Scaled {
    /// The namespace the target is registered in.
    fn namespace(self) -> &'static str {
        match self {
            Self::EcsDesiredCount => "ecs",
            Self::DynamodbRead | Self::DynamodbWrite => "dynamodb",
        }
    }

    /// The `ScalableDimension` the row scales.
    fn dimension(self) -> &'static str {
        match self {
            Self::EcsDesiredCount => "ecs:service:DesiredCount",
            Self::DynamodbRead => "dynamodb:table:ReadCapacityUnits",
            Self::DynamodbWrite => "dynamodb:table:WriteCapacityUnits",
        }
    }

    /// The capacity NOUN a movement of this dimension is described by, as
    /// `ScalingActivity$Description` states it ("Setting desired count to 1." in the
    /// `DescribeScalingActivities` documentation), one noun per
    /// `ScalableDimension` value — source:
    /// `smithy_query(query="shape",shape="ScalableDimension")`.
    fn noun(self) -> &'static str {
        match self {
            Self::EcsDesiredCount => "desired count",
            Self::DynamodbRead => "read capacity units",
            Self::DynamodbWrite => "write capacity units",
        }
    }
}

/// One decision a breach raises: where the capacity starts, the window it is registered under,
/// the single step the policy carries, and where the capacity lands.
struct DecisionRow {
    case: &'static str,
    scaled: Scaled,
    /// The capacity the resource is created at, inside the registered window.
    starting: i64,
    /// The window registered for the target.
    window: (i64, i64),
    /// The step adjustment the breach applies, in capacity units.
    adjustment: i64,
    /// Where the capacity lands once that adjustment is clamped into the window — equal to
    /// `starting` for a row the window WITHHOLDS the movement of.
    landed: i64,
}

impl DecisionRow {
    /// Whether the registered window withholds this row's movement, which is what makes its one
    /// activity a not-scaled one: the capacity asked for is past a bound the target already
    /// sits at, so nothing moved.
    fn withheld(&self) -> bool {
        self.landed == self.starting
    }

    /// Whether the breach is in the scale-OUT direction, which names the side of the threshold
    /// the step's interval is on.
    fn scales_out(&self) -> bool {
        self.adjustment > 0
    }
}

/// The rows differ in the resource kind (and so in the capacity noun), in the direction the
/// capacity moves, in the magnitude it moves by, and in whether a registered bound withholds
/// the movement at all.
const DECISION_CATALOG: &[DecisionRow] = &[
    // A scale out of a task count, inside the window.
    DecisionRow {
        case: "a scale out of an ECS desired count",
        scaled: Scaled::EcsDesiredCount,
        starting: 2,
        window: (1, 10),
        adjustment: 3,
        landed: 5,
    },
    // Another noun, another magnitude: the same rule with a DynamoDB read capacity.
    DecisionRow {
        case: "a scale out of a DynamoDB read capacity",
        scaled: Scaled::DynamodbRead,
        starting: 4,
        window: (1, 20),
        adjustment: 6,
        landed: 10,
    },
    // The other direction, on the third noun.
    DecisionRow {
        case: "a scale in of a DynamoDB write capacity",
        scaled: Scaled::DynamodbWrite,
        starting: 8,
        window: (2, 20),
        adjustment: -5,
        landed: 3,
    },
    // The one case the trigger wording answers: the target already sits at the ceiling, so the
    // decision moves nothing and the activity it leaves is the not-scaled one.
    DecisionRow {
        case: "a scale out already at the ceiling",
        scaled: Scaled::DynamodbRead,
        starting: 10,
        window: (1, 10),
        adjustment: 5,
        landed: 10,
    },
];

/// The three identity members of the row's scalable target.
fn target(row: &DecisionRow, resource_id: &str) -> Value {
    json!({
        "ServiceNamespace": row.scaled.namespace(),
        "ResourceId": resource_id,
        "ScalableDimension": row.scaled.dimension(),
    })
}

/// Create the resource the row scales and answer its `ResourceId`.
async fn given_resource(emulator: &Emulator, row: &DecisionRow) -> String {
    match row.scaled {
        Scaled::EcsDesiredCount => emulator
            .given_ecs_service(CLUSTER, SERVICE, row.starting)
            .await,
        Scaled::DynamodbRead => {
            emulator
                .create_provisioned_table(TABLE, row.starting, 1)
                .await;
            format!("table/{TABLE}")
        }
        Scaled::DynamodbWrite => {
            emulator
                .create_provisioned_table(TABLE, 1, row.starting)
                .await;
            format!("table/{TABLE}")
        }
    }
}

/// The capacity the service that OWNS the scaled resource reports for it.
async fn owned_capacity(emulator: &Emulator, row: &DecisionRow, resource_id: &str) -> i64 {
    match row.scaled {
        Scaled::EcsDesiredCount => emulator.ecs_desired_count(CLUSTER, SERVICE).await,
        Scaled::DynamodbRead => emulator.provisioned_capacity(resource_id, true).await,
        Scaled::DynamodbWrite => emulator.provisioned_capacity(resource_id, false).await,
    }
}

/// Every activity recorded for the row's target, newest first, not-scaled ones included.
async fn activities(emulator: &Emulator, row: &DecisionRow, resource_id: &str) -> Vec<Value> {
    let case = row.case;
    let mut request = target(row, resource_id);
    request["IncludeNotScaledActivities"] = json!(true);
    let (status, body) = emulator.call("DescribeScalingActivities", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeScalingActivities to answer 200, got {status} {body:?}"
    );
    body["ScalingActivities"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a ScalingActivities list, got {body:?}"))
        .clone()
}

/// Register the target with the row's window.
async fn register(emulator: &Emulator, row: &DecisionRow, resource_id: &str) {
    let case = row.case;
    let mut request = target(row, resource_id);
    request["MinCapacity"] = json!(row.window.0);
    request["MaxCapacity"] = json!(row.window.1);
    let (status, body) = emulator.call("RegisterScalableTarget", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected RegisterScalableTarget to answer 200, got {status} {body:?}"
    );
}

/// Put the row's step scaling policy and answer the `PolicyARN` an alarm executes.
async fn put_policy(emulator: &Emulator, row: &DecisionRow, resource_id: &str) -> String {
    let case = row.case;
    let step = if row.scales_out() {
        json!({"MetricIntervalLowerBound": 0, "ScalingAdjustment": row.adjustment})
    } else {
        json!({"MetricIntervalUpperBound": 0, "ScalingAdjustment": row.adjustment})
    };
    let mut request = target(row, resource_id);
    request["PolicyName"] = json!(POLICY_NAME);
    request["PolicyType"] = json!("StepScaling");
    request["StepScalingPolicyConfiguration"] = json!({
        "AdjustmentType": "ChangeInCapacity",
        "StepAdjustments": [step],
        // No row breaches twice, so the wait a previous activity is given does not come into
        // it; it is named rather than defaulted so the row states it.
        "Cooldown": 0,
    });
    let (status, body) = emulator.call("PutScalingPolicy", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected PutScalingPolicy to answer 200, got {status} {body:?}"
    );
    body["PolicyARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a PolicyARN, got {body:?}"))
        .to_string()
}

/// Breach the row's policy through an alarm of its own and answer that alarm's name.
async fn breach(emulator: &Emulator, row: &DecisionRow, policy_arn: &str) -> String {
    let alarm_name = format!("{}-alarm", row.case.replace(' ', "-"));
    emulator
        .given_policy_alarm(&PolicyAlarm {
            name: &alarm_name,
            policy_arn,
            metric_namespace: METRIC_NAMESPACE,
            metric_name: METRIC_NAME,
            threshold: THRESHOLD,
            comparison_operator: if row.scales_out() {
                "GreaterThanThreshold"
            } else {
                "LessThanThreshold"
            },
        })
        .await;
    emulator.set_alarm_state(&alarm_name, "ALARM").await;
    alarm_name
}

/// Poll until the row's target holds at least one activity, answering them newest first.
///
/// The poll is the TEST waiting for the clock that performs a breach — nothing in the emulator
/// sleeps for one — so a row whose decision is never taken fails on the empty log it last read.
async fn awaited_activities(
    emulator: &Emulator,
    row: &DecisionRow,
    resource_id: &str,
) -> Vec<Value> {
    let deadline = Instant::now() + CLOCK_WAIT;
    let mut listed = activities(emulator, row, resource_id).await;
    while listed.is_empty() && Instant::now() < deadline {
        tokio::time::sleep(CLOCK_POLL).await;
        listed = activities(emulator, row, resource_id).await;
    }
    listed
}

/// Poll until the capacity the owning service reports reaches `expected`, answering what it
/// last read.
async fn awaited_capacity(
    emulator: &Emulator,
    row: &DecisionRow,
    resource_id: &str,
    expected: i64,
) -> i64 {
    let deadline = Instant::now() + CLOCK_WAIT;
    let mut last = owned_capacity(emulator, row, resource_id).await;
    while last != expected && Instant::now() < deadline {
        tokio::time::sleep(CLOCK_POLL).await;
        last = owned_capacity(emulator, row, resource_id).await;
    }
    last
}

#[tokio::test]
async fn one_decision_leaves_one_activity_named_by_the_capacity_it_set() {
    for row in DECISION_CATALOG {
        let case = row.case;
        let emulator = Emulator::empty();
        let resource_id = given_resource(&emulator, row).await;
        register(&emulator, row, &resource_id).await;
        let policy_arn = put_policy(&emulator, row, &resource_id).await;

        // Putting the policy takes no decision: the log is empty until the alarm breaches.
        let before = activities(&emulator, row, &resource_id).await;
        assert!(
            before.is_empty(),
            "case {case:?}: expected putting the policy to record no activity, got {before:?}"
        );

        let alarm_name = breach(&emulator, row, &policy_arn).await;

        let moved = awaited_capacity(&emulator, row, &resource_id, row.landed).await;
        assert_eq!(
            moved, row.landed,
            "case {case:?}: expected the capacity the owning service reports to be {}, got {moved}",
            row.landed
        );

        // ONE activity for the one decision, whichever way it went.
        let listed = awaited_activities(&emulator, row, &resource_id).await;
        assert_eq!(
            listed.len(),
            1,
            "case {case:?}: expected the one decision to leave one activity, got {listed:?}"
        );
        let activity = &listed[0];
        let expected_cause = alarm_triggered_cause(&alarm_name, POLICY_NAME);
        assert_eq!(
            activity["Cause"],
            json!(expected_cause),
            "case {case:?}: expected Cause {expected_cause:?}, got {activity:?}"
        );

        if row.withheld() {
            // The one case the trigger wording answers: nothing moved, so there is no capacity
            // to name and the entry is the not-scaled one.
            assert_eq!(
                activity["Description"],
                json!(NOT_SCALED_DESCRIPTION),
                "case {case:?}: expected a decision that moved nothing to be described by the \
                 trigger, got {activity:?}"
            );
            assert_eq!(
                activity["StatusCode"],
                json!("Failed"),
                "case {case:?}: expected a decision that moved nothing to report Failed, \
                 got {activity:?}"
            );
            assert!(
                activity["NotScaledReasons"]
                    .as_array()
                    .is_some_and(|reasons| !reasons.is_empty()),
                "case {case:?}: expected a decision that moved nothing to carry a \
                 NotScaledReasons entry, got {activity:?}"
            );
            continue;
        }

        let expected_description =
            format!("Setting {} to {}.", row.scaled.noun(), row.landed);
        assert_eq!(
            activity["Description"],
            json!(expected_description),
            "case {case:?}: expected Description {expected_description:?}, got {activity:?}"
        );
        assert!(
            !is_not_scaled_record(activity),
            "case {case:?}: expected the movement to be described by the capacity it set rather \
             than by the trigger, got {activity:?}"
        );
        assert_eq!(
            activity["NotScaledReasons"],
            Value::Null,
            "case {case:?}: expected a movement to carry no NotScaledReasons, got {activity:?}"
        );
    }
}

#[tokio::test]
async fn the_default_view_of_a_performed_decision_holds_that_one_movement() {
    // The rows that MOVED capacity, read the way a client reads the log by default — without
    // asking for not-scaled activities — which is what pins the count to the actions taken.
    for row in DECISION_CATALOG.iter().filter(|row| !row.withheld()) {
        let case = row.case;
        let emulator = Emulator::empty();
        let resource_id = given_resource(&emulator, row).await;
        register(&emulator, row, &resource_id).await;
        let policy_arn = put_policy(&emulator, row, &resource_id).await;
        breach(&emulator, row, &policy_arn).await;

        let moved = awaited_capacity(&emulator, row, &resource_id, row.landed).await;
        assert_eq!(
            moved, row.landed,
            "case {case:?}: expected the capacity the owning service reports to be {}, got {moved}",
            row.landed
        );

        let (status, body) = emulator
            .call("DescribeScalingActivities", target(row, &resource_id))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeScalingActivities to answer 200, got {status} \
             {body:?}"
        );
        let listed = body["ScalingActivities"]
            .as_array()
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a ScalingActivities list, got {body:?}")
            })
            .clone();
        assert_eq!(
            listed.len(),
            1,
            "case {case:?}: expected the default view to hold the one movement, got {listed:?}"
        );
        let expected_description =
            format!("Setting {} to {}.", row.scaled.noun(), row.landed);
        assert_eq!(
            listed[0]["Description"],
            json!(expected_description),
            "case {case:?}: expected Description {expected_description:?}, got {:?}",
            listed[0]
        );
    }
}
