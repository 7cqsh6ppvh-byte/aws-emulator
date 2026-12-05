// SPDX-License-Identifier: CC0-1.0

//! A breach that DOES NOT LET UP: what a step scaling policy does while the CloudWatch alarm
//! wired to it goes on reporting `ALARM` without ever leaving it.
//!
//! The rule under test. An alarm invokes the actions its state names when it moves into that
//! state — "The actions to execute when this alarm transitions to the ALARM state from any other
//! state" (`PutMetricAlarmInput$AlarmActions`) — and a breach that keeps being MEASURED goes on
//! invoking them: while the alarm reports `ALARM`, its own evaluations go on finding that state
//! to hold of datapoints it has not decided on yet, and each such decision is another invocation
//! of the policy, about one a minute. What those invocations do to the capacity is the policy's
//! `Cooldown` — "The amount of time, in seconds, to wait for a previous scaling activity to take
//! effect" (`StepScalingPolicyConfiguration$Cooldown`): one raised while the previous activity's
//! wait is still running adds nothing, and the FIRST one raised after that wait has elapsed
//! applies the policy's step adjustment afresh to the capacity the target then holds, clamped
//! into the registered `MinCapacity`/`MaxCapacity` window. So a load that does not let up keeps
//! being answered — one step per wait, up to the bound the registration states — and the ledger
//! gains one activity per step, each naming the capacity it set and the alarm and policy that
//! caused it ([`a_standing_alarm_keeps_adding_steps_once_each_cooldown_has_elapsed`]).
//!
//! The other half of the same rule: what raises an invocation is a DECISION OVER DATA, not the
//! clock. An alarm that stands in `ALARM` while nothing further is published for the series it
//! watches has decided nothing new, so it invokes nothing however long it stands there, and the
//! capacity its one invocation moved holds — with no wait of the policy's own to explain it
//! ([`an_alarm_standing_in_alarm_over_no_new_measurement_adds_nothing`]).
//!
//! Every case goes through the front door a client uses: the target, the policy, the alarm, the
//! published datapoints and the read-back of the ECS service are all requests.

use std::time::Duration;

use serde_json::{json, Value};

use crate::emulator::{alarm_triggered_cause, is_policy_invocation, Emulator};

/// The namespace an `ecs:service:DesiredCount` target is registered in.
const NAMESPACE: &str = "ecs";

/// The dimension every row scales.
const DIMENSION: &str = "ecs:service:DesiredCount";

/// The metric namespace the suite's alarms watch: a customer namespace, so its datapoints are
/// published over the wire the way a client publishes them.
const METRIC_NAMESPACE: &str = "Emulator/StandingAlarm";

/// The metric those alarms watch inside it.
const METRIC_NAME: &str = "Load";

/// The threshold every alarm in the suite compares against, so a step's interval is a
/// difference from this value.
const THRESHOLD: f64 = 50.0;

/// The `Period` the suite's alarms are evaluated on, in seconds: "Valid values are 10, 20, 30,
/// and any multiple of 60" (`PutMetricAlarmInput$Period`), of which this is the shortest — so a
/// datapoint published for one of them is graded that often.
const ALARM_PERIOD_SECS: i64 = 10;

/// The policy name every row puts.
const POLICY_NAME: &str = "step-policy";

/// How often a row publishes the datapoint that keeps its breach alive, and looks again at what
/// the capacity has reached.
const POLL: Duration = Duration::from_millis(500);

/// How long a row waits for the step its FIRST invocation applies.
///
/// Generous: the alarm's evaluation, the policy execution and the ECS service's own fulfilment
/// each happen on a clock of their own, and nothing in the emulator sleeps for them, so a row
/// fails on a capacity that never moved rather than on a host that was busy.
const FIRST_STEP_WAIT: Duration = Duration::from_secs(30);

/// How long a row waits for the step the NEXT invocation of the standing alarm applies.
///
/// Longer than the first by the interval at which an alarm standing in a state invokes the
/// actions that state names, and then generous again on top of it.
const NEXT_STEP_WAIT: Duration = Duration::from_secs(100);

/// How long the row that expects NO further movement keeps watching: comfortably past the
/// interval a standing alarm would have re-invoked its actions at, so what it pins is the
/// absence of an invocation rather than a window too short for one.
const QUIET_WATCH: Duration = Duration::from_secs(75);

/// One step adjustment of a row's policy: the bounds of the metric-to-threshold difference it
/// covers, and the adjustment it asks for.
struct Step {
    lower: Option<f64>,
    upper: Option<f64>,
    adjustment: i64,
}

/// One standing breach to pin: the window the target is registered with, the capacity the ECS
/// service starts at, the policy the alarm invokes, and the capacities the successive
/// invocations of that one alarm have to drive it through.
struct StandingRow {
    case: &'static str,
    /// The cluster and service the row's own ECS service is created under, so two rows driven
    /// together cannot read each other's capacity.
    cluster: &'static str,
    /// The `desiredCount` the ECS service is created with.
    starting: i64,
    min: i64,
    max: i64,
    adjustment_type: &'static str,
    steps: &'static [Step],
    /// The policy's `Cooldown`, in seconds: the wait an invocation raised inside adds nothing
    /// against, and which the next step's activity has to start after.
    cooldown: i64,
    /// The alarm's `ComparisonOperator`, which names the side of the threshold it breaches on.
    comparison_operator: &'static str,
    /// How far past the threshold each published datapoint is, signed in the direction of the
    /// breach.
    breach: f64,
    /// The capacity each successive invocation lands the target on, in order: the step the
    /// first one applies, and the step the next one adds once the wait has elapsed — the last of
    /// them being the bound of the registered window where the climb reaches it.
    capacities: &'static [i64; 2],
}

/// The rows differ along what the rule generalises over: how the adjustment is interpreted, its
/// magnitude and DIRECTION, the length of the wait an invocation is measured against (including
/// none at all), and which bound of the registered window the second step lands against.
const STANDING_CATALOG: &[StandingRow] = &[
    // One task per invocation, half a minute of wait apart, up to the ceiling.
    StandingRow {
        case: "one task per invocation up to the ceiling",
        cluster: "standing-one",
        starting: 1,
        min: 1,
        max: 3,
        adjustment_type: "ChangeInCapacity",
        steps: &[Step { lower: Some(0.0), upper: None, adjustment: 1 }],
        cooldown: 30,
        comparison_operator: "GreaterThanThreshold",
        breach: 25.0,
        capacities: &[2, 3],
    },
    // Two tasks per invocation with no wait at all, landing inside the window both times.
    StandingRow {
        case: "two tasks per invocation with no wait",
        cluster: "standing-two",
        starting: 1,
        min: 1,
        max: 9,
        adjustment_type: "ChangeInCapacity",
        steps: &[Step { lower: Some(0.0), upper: None, adjustment: 2 }],
        cooldown: 0,
        comparison_operator: "GreaterThanThreshold",
        breach: 25.0,
        capacities: &[3, 5],
    },
    // The mirror of the first row: a breach BELOW the threshold removes tasks, down to the
    // floor the registration states.
    StandingRow {
        case: "three tasks removed per invocation down to the floor",
        cluster: "standing-in",
        starting: 8,
        min: 2,
        max: 20,
        adjustment_type: "ChangeInCapacity",
        steps: &[Step { lower: None, upper: Some(0.0), adjustment: -3 }],
        cooldown: 20,
        comparison_operator: "LessThanThreshold",
        breach: -25.0,
        capacities: &[5, 2],
    },
    // A percentage is a percentage of the capacity the invocation FINDS, so the steps grow: 50%
    // of 4 is 2, and 50% of the 6 the next invocation finds is 3.
    StandingRow {
        case: "a percentage of the capacity each invocation finds",
        cluster: "standing-percent",
        starting: 4,
        min: 1,
        max: 9,
        adjustment_type: "PercentChangeInCapacity",
        steps: &[Step { lower: Some(0.0), upper: None, adjustment: 50 }],
        cooldown: 0,
        comparison_operator: "GreaterThanThreshold",
        breach: 25.0,
        capacities: &[6, 9],
    },
];

/// The three identity members of an `ecs` scalable target on `resource_id`.
fn target(resource_id: &str) -> Value {
    json!({
        "ServiceNamespace": NAMESPACE,
        "ResourceId": resource_id,
        "ScalableDimension": DIMENSION,
    })
}

/// The `StepAdjustments` list a row's steps are sent as.
fn step_adjustments(steps: &[Step]) -> Value {
    Value::Array(
        steps
            .iter()
            .map(|step| {
                let mut adjustment = json!({"ScalingAdjustment": step.adjustment});
                if let Some(lower) = step.lower {
                    adjustment["MetricIntervalLowerBound"] = json!(lower);
                }
                if let Some(upper) = step.upper {
                    adjustment["MetricIntervalUpperBound"] = json!(upper);
                }
                adjustment
            })
            .collect(),
    )
}

/// Register the target `resource_id` names with the window `min`..`max`.
async fn register(emulator: &Emulator, resource_id: &str, min: i64, max: i64, case: &str) {
    let mut request = target(resource_id);
    request["MinCapacity"] = json!(min);
    request["MaxCapacity"] = json!(max);
    let (status, body) = emulator.call("RegisterScalableTarget", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected RegisterScalableTarget to answer 200, got {status} {body:?}"
    );
}

/// Put a step scaling policy with `configuration` and answer the `PolicyARN` it reports, which
/// is the action an alarm executes to invoke it.
async fn put_step_policy(
    emulator: &Emulator,
    resource_id: &str,
    configuration: Value,
    case: &str,
) -> String {
    let mut request = target(resource_id);
    request["PolicyName"] = json!(POLICY_NAME);
    request["PolicyType"] = json!("StepScaling");
    request["StepScalingPolicyConfiguration"] = configuration;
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

/// Create the alarm whose `ALARM` state invokes `policy_arn`, evaluated on
/// [`ALARM_PERIOD_SECS`] and treating a period its series holds nothing for as `treat_missing`.
async fn given_alarm(
    emulator: &Emulator,
    alarm_name: &str,
    policy_arn: &str,
    comparison_operator: &str,
    treat_missing: &str,
    case: &str,
) {
    let (status, body) = emulator
        .call_cloudwatch(
            "PutMetricAlarm",
            json!({
                "AlarmName": alarm_name,
                "Namespace": METRIC_NAMESPACE,
                "MetricName": METRIC_NAME,
                "Statistic": "Average",
                "Period": ALARM_PERIOD_SECS,
                "EvaluationPeriods": 1,
                "DatapointsToAlarm": 1,
                "Threshold": THRESHOLD,
                "ComparisonOperator": comparison_operator,
                "TreatMissingData": treat_missing,
                "AlarmActions": [policy_arn],
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected PutMetricAlarm for {alarm_name:?} to answer 200, \
         got {status} {body:?}"
    );
}

/// The middle of the newest `ALARM_PERIOD_SECS`-second window that has already CLOSED.
///
/// A metric is aggregated into periods anchored at multiples of the period and an alarm grades
/// the periods that are complete, so a datapoint meant to decide an alarm now is stamped here
/// rather than in the period the clock is still in. The stamp MOVES with the clock, one period at
/// a time, which is what makes each publish a measurement the alarm has not graded yet.
fn graded_window_stamp() -> f64 {
    let period = ALARM_PERIOD_SECS as f64;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    ((now / period).floor() - 1.0) * period + period / 2.0
}

/// Publish one datapoint `offset` past the threshold, the way a client under a load that does
/// not let up keeps publishing the series its alarm grades.
///
/// High resolution, so the datapoint stands for the second it was taken at rather than for the
/// whole minute — which is what a sub-minute period grades.
async fn publish_breach(emulator: &Emulator, offset: f64, case: &str) {
    let (status, body) = emulator
        .call_cloudwatch(
            "PutMetricData",
            json!({
                "Namespace": METRIC_NAMESPACE,
                "MetricData": [{
                    "MetricName": METRIC_NAME,
                    "Value": THRESHOLD + offset,
                    "Timestamp": graded_window_stamp(),
                    "StorageResolution": 1,
                }],
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected PutMetricData to answer 200, got {status} {body:?}"
    );
}

/// One alarm as `DescribeAlarms` reports it.
async fn alarm(emulator: &Emulator, alarm_name: &str, case: &str) -> Value {
    let (status, body) = emulator
        .call_cloudwatch("DescribeAlarms", json!({"AlarmNames": [alarm_name]}))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeAlarms to answer 200, got {status} {body:?}"
    );
    body["MetricAlarms"][0].clone()
}

/// The state one alarm reports now, and the instant its `StateValue` last CHANGED — the pair
/// that says whether a further step came from a fresh transition or from the alarm standing
/// where it was ("The time stamp of the last change to the alarm's StateValue",
/// `MetricAlarm$StateTransitionedTimestamp`).
async fn alarm_state(emulator: &Emulator, alarm_name: &str, case: &str) -> (String, Value) {
    let reported = alarm(emulator, alarm_name, case).await;
    (
        reported["StateValue"].as_str().unwrap_or_default().to_string(),
        reported["StateTransitionedTimestamp"].clone(),
    )
}

/// The scaling activities recorded for one target, newest first.
async fn activities(emulator: &Emulator, resource_id: &str, case: &str) -> Vec<Value> {
    let (status, body) = emulator
        .call("DescribeScalingActivities", target(resource_id))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeScalingActivities to answer 200, got {status} {body:?}"
    );
    body["ScalingActivities"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Every activity that MOVED capacity, oldest first.
///
/// Two kinds of activity are not such a movement: the record of the INVOCATION an alarm breach
/// raised ([`crate::emulator::POLICY_INVOCATION_DESCRIPTION`]), which names the trigger rather
/// than a capacity, and a decision that moved nothing, which carries the reason it was withheld
/// (`ScalingActivity$NotScaledReasons`).
async fn movements(emulator: &Emulator, resource_id: &str, case: &str) -> Vec<Value> {
    let mut listed = activities(emulator, resource_id, case).await;
    listed.reverse();
    listed
        .into_iter()
        .filter(|activity| !is_policy_invocation(activity))
        .filter(|activity| activity["NotScaledReasons"] == Value::Null)
        .collect()
}

/// Keep the breach alive and wait for the ECS service's `desiredCount` to reach `expected`,
/// answering what it last read.
///
/// The poll is the TEST waiting for the clocks that grade the alarm and execute its invocation —
/// nothing in the emulator sleeps for either — and every look publishes the datapoint that keeps
/// the alarm breaching, so what the row waits on is the next invocation of a standing alarm.
async fn await_while_breaching(
    emulator: &Emulator,
    row: &StandingRow,
    expected: i64,
    wait: Duration,
) -> i64 {
    let deadline = std::time::Instant::now() + wait;
    loop {
        publish_breach(emulator, row.breach, row.case).await;
        let last = emulator.ecs_desired_count(row.cluster, "web").await;
        if last == expected || std::time::Instant::now() >= deadline {
            return last;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Wait for the newest movement of `resource_id` to report an `EndTime`, answering it.
///
/// The wait a policy asks for is a wait for its previous activity to TAKE EFFECT, so the instant
/// that activity ended is what the next step's own start is measured against. `None` is what a
/// row whose movement never ended answers, which fails it on that.
async fn await_movement_end(
    emulator: &Emulator,
    resource_id: &str,
    row: &StandingRow,
) -> Option<f64> {
    let deadline = std::time::Instant::now() + FIRST_STEP_WAIT;
    loop {
        publish_breach(emulator, row.breach, row.case).await;
        let ended = movements(emulator, resource_id, row.case)
            .await
            .last()
            .and_then(|activity| activity["EndTime"].as_f64());
        if ended.is_some() || std::time::Instant::now() >= deadline {
            return ended;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Drive one row of [`STANDING_CATALOG`] end to end.
async fn drive_standing_row(row: &StandingRow) {
    let case = row.case;
    let emulator = Emulator::empty();
    let service = "web";
    let resource_id = emulator
        .given_ecs_service(row.cluster, service, row.starting)
        .await;
    register(&emulator, &resource_id, row.min, row.max, case).await;
    let policy_arn = put_step_policy(
        &emulator,
        &resource_id,
        json!({
            "AdjustmentType": row.adjustment_type,
            "StepAdjustments": step_adjustments(row.steps),
            "MetricAggregationType": "Maximum",
            "Cooldown": row.cooldown,
        }),
        case,
    )
    .await;
    // The stored policy echoes the wait it was given, which is the wait the second step below
    // has to start after.
    let (status, body) = emulator
        .call("DescribeScalingPolicies", target(&resource_id))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeScalingPolicies to answer 200, got {status} {body:?}"
    );
    assert_eq!(
        body["ScalingPolicies"][0]["StepScalingPolicyConfiguration"]["Cooldown"],
        json!(row.cooldown),
        "case {case:?}: expected the stored policy to echo Cooldown {}, got {body:?}",
        row.cooldown
    );
    let alarm_name = format!("{}-alarm", row.cluster);
    given_alarm(
        &emulator,
        &alarm_name,
        &policy_arn,
        row.comparison_operator,
        // The series is published into throughout, so no period of it is missing; the arm is
        // named rather than defaulted so the row states what it asked for.
        "notBreaching",
        case,
    )
    .await;

    // The alarm's move into `ALARM` invokes the policy, so the capacity moves by the step whose
    // interval the breach falls in.
    let first = row.capacities[0];
    let reached = await_while_breaching(&emulator, row, first, FIRST_STEP_WAIT).await;
    assert_eq!(
        reached, first,
        "case {case:?}: expected the alarm's first invocation to drive the ECS desiredCount to \
         {first}, got {reached:?}"
    );
    let first_end = await_movement_end(&emulator, &resource_id, row).await;
    let first_end = first_end.unwrap_or_else(|| {
        panic!("case {case:?}: expected the first movement to report an EndTime")
    });
    // The transition the first invocation was raised by: what the alarm must NOT do again for
    // the second step to be the work of a standing alarm.
    let (state, transitioned) = alarm_state(&emulator, &alarm_name, case).await;
    assert_eq!(
        state, "ALARM",
        "case {case:?}: expected the alarm to report ALARM after the first step, got {state:?}"
    );

    // And the breach does not let up: the alarm goes on reporting `ALARM` over the datapoints
    // the poll keeps publishing, so it invokes the policy again — and the first invocation after
    // the wait has elapsed applies the next step, clamped into the registered window.
    let next = row.capacities[1];
    let climbed = await_while_breaching(&emulator, row, next, NEXT_STEP_WAIT).await;
    assert_eq!(
        climbed, next,
        "case {case:?}: expected the standing alarm's next invocation to add the next step and \
         drive the ECS desiredCount to {next}, got {climbed:?}"
    );

    // With no transition of the alarm anywhere in it: the same state, reached at the same
    // instant as before the second step.
    let (state, still_transitioned) = alarm_state(&emulator, &alarm_name, case).await;
    assert_eq!(
        state, "ALARM",
        "case {case:?}: expected the alarm never to have left ALARM, got {state:?}"
    );
    assert_eq!(
        still_transitioned, transitioned,
        "case {case:?}: expected the second step to come with NO fresh transition of the alarm, \
         but its StateTransitionedTimestamp moved from {transitioned:?} to \
         {still_transitioned:?}"
    );

    // The ledger says what the capacity says: one activity per step, each naming the capacity it
    // set and the alarm and policy that caused it, and the second one STARTING no earlier than
    // the wait the policy asked for after the first one took effect.
    let moved = movements(&emulator, &resource_id, case).await;
    let described: Vec<&str> = moved
        .iter()
        .map(|activity| activity["Description"].as_str().unwrap_or_default())
        .collect();
    let expected: Vec<String> = row
        .capacities
        .iter()
        .map(|capacity| format!("Setting desired count to {capacity}."))
        .collect();
    assert_eq!(
        described, expected,
        "case {case:?}: expected one movement per step, got {moved:?}"
    );
    let second = moved
        .last()
        .unwrap_or_else(|| panic!("case {case:?}: expected a second movement, got {moved:?}"));
    let expected_cause = alarm_triggered_cause(&alarm_name, POLICY_NAME);
    assert_eq!(
        second["Cause"],
        json!(expected_cause),
        "case {case:?}: expected the second movement's Cause to name the alarm and the policy as \
         {expected_cause:?}, got {second:?}"
    );
    let started = second["StartTime"].as_f64().unwrap_or_else(|| {
        panic!("case {case:?}: expected the second movement to report a StartTime, got {second:?}")
    });
    let due = first_end + row.cooldown as f64;
    assert!(
        started >= due,
        "case {case:?}: expected the second movement to start at or after the first one's \
         EndTime plus the {}s cooldown ({due}), got {started}",
        row.cooldown
    );
}

#[tokio::test]
async fn a_standing_alarm_keeps_adding_steps_once_each_cooldown_has_elapsed() {
    // The rows are driven TOGETHER, each on an emulator of its own: every row waits for clocks
    // rather than for work, so overlapping them is what keeps the suite's own wall time to one
    // row's.
    let (one, two, three, four) = (
        &STANDING_CATALOG[0],
        &STANDING_CATALOG[1],
        &STANDING_CATALOG[2],
        &STANDING_CATALOG[3],
    );
    tokio::join!(
        drive_standing_row(one),
        drive_standing_row(two),
        drive_standing_row(three),
        drive_standing_row(four),
    );
}

#[tokio::test]
async fn an_alarm_standing_in_alarm_over_no_new_measurement_adds_nothing() {
    let case = "a standing alarm nothing further is published for";
    let emulator = Emulator::empty();
    let cluster = "standing-quiet";
    let service = "web";
    let resource_id = emulator.given_ecs_service(cluster, service, 1).await;
    register(&emulator, &resource_id, 1, 9, case).await;
    let policy_arn = put_step_policy(
        &emulator,
        &resource_id,
        json!({
            "AdjustmentType": "ChangeInCapacity",
            "StepAdjustments": step_adjustments(&[Step {
                lower: Some(0.0),
                upper: None,
                adjustment: 1,
            }]),
            "MetricAggregationType": "Maximum",
            // No wait at all, so nothing the policy asks for is held back by one: what the row
            // pins is that no further invocation is raised, not that one was suppressed.
            "Cooldown": 0,
        }),
        case,
    )
    .await;
    let alarm_name = "quiet-alarm";
    given_alarm(
        &emulator,
        alarm_name,
        &policy_arn,
        "GreaterThanThreshold",
        // "ignore — the current alarm state is maintained": the one breach is published and then
        // the series falls silent, and the alarm goes on reporting the state that breach put it
        // in rather than leaving `ALARM` for want of data.
        "ignore",
        case,
    )
    .await;

    // ONE breaching datapoint, which is one measurement: the alarm moves into `ALARM` and its
    // invocation applies the policy's step.
    publish_breach(&emulator, 25.0, case).await;
    let deadline = std::time::Instant::now() + FIRST_STEP_WAIT;
    let mut reached = emulator.ecs_desired_count(cluster, service).await;
    while reached != 2 && std::time::Instant::now() < deadline {
        tokio::time::sleep(POLL).await;
        reached = emulator.ecs_desired_count(cluster, service).await;
    }
    assert_eq!(
        reached, 2,
        "case {case:?}: expected the one breach to drive the ECS desiredCount to 2, \
         got {reached:?}"
    );
    let (state, transitioned) = alarm_state(&emulator, alarm_name, case).await;
    assert_eq!(
        state, "ALARM",
        "case {case:?}: expected the alarm to report ALARM, got {state:?}"
    );

    // And now NOTHING is published. The alarm goes on reporting `ALARM`, its evaluations grade
    // the same measurement over again, and a decision it has already been invoked for raises no
    // further invocation: the capacity holds where that one movement left it, for a span well
    // past the interval a standing alarm re-invokes at.
    let watch = std::time::Instant::now() + QUIET_WATCH;
    let mut seen: Vec<i64> = vec![reached];
    while std::time::Instant::now() < watch {
        tokio::time::sleep(POLL).await;
        let now = emulator.ecs_desired_count(cluster, service).await;
        if seen.last() != Some(&now) {
            seen.push(now);
        }
    }
    assert_eq!(
        seen,
        vec![2],
        "case {case:?}: expected the capacity to hold at 2 while the alarm merely stands in \
         ALARM over the measurement it has already been invoked for, got {seen:?}"
    );
    let (state, still_transitioned) = alarm_state(&emulator, alarm_name, case).await;
    assert_eq!(
        state, "ALARM",
        "case {case:?}: expected the alarm to have stood in ALARM throughout, got {state:?}"
    );
    assert_eq!(
        still_transitioned, transitioned,
        "case {case:?}: expected the alarm never to have transitioned again, but its \
         StateTransitionedTimestamp moved from {transitioned:?} to {still_transitioned:?}"
    );

    // And the ledger holds the one movement that breach's one invocation made.
    let moved = movements(&emulator, &resource_id, case).await;
    let described: Vec<&str> = moved
        .iter()
        .map(|activity| activity["Description"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        described,
        vec!["Setting desired count to 2."],
        "case {case:?}: expected exactly the one movement, got {moved:?}"
    );
}
