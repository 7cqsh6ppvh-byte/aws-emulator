// SPDX-License-Identifier: CC0-1.0

//! When a capacity movement's scaling activity reaches its TERMINAL status, end to end over
//! the wire.
//!
//! The rule under test: setting a capacity and that capacity being REALISED are two different
//! things. This service decides a capacity and sets it on the resource — which is what the
//! activity's `Description` states ("Setting desired count to 3.") — and the service that owns
//! that resource then has to realise it, which is what the same activity's `StatusMessage`
//! says it is still waiting for ("Successfully set desired count to 3. Waiting for change to be
//! fulfilled by ecs."). So a movement reports `InProgress` when it is made, and `Successful` —
//! with an `EndTime` and the settled message ("Change successfully fulfilled by ecs.") — once
//! the owning service has that capacity in effect on the scaled property; a movement that
//! service never realises stays `InProgress` with no `EndTime`, however long the ledger is
//! polled, because `Successful` means the capacity was realised.
//!
//! Realising a capacity is holding it AND having the work it asks for. The capacity a movement
//! sets is a property OF the resource — `ecs:service:DesiredCount` is "The task count of an ECS
//! service", which is `Service$desiredCount` — and the tasks the service holds for that count
//! are what `Service$runningCount`/`$pendingCount` count. So a cluster with a container
//! instance realises the count and the movement settles, while a cluster with NONE is short of
//! the tasks its count asks for for ever — the EC2 launch type has nowhere to run them — and
//! its movement never leaves `InProgress`. Those are the two facts the `runs_tasks` rows are
//! asserted on, on both estates and in both directions.
//!
//! What the scheduler then does with the tasks it holds — bringing each of them up to `RUNNING`
//! — is its own work and not what the change waits on, which is why a settling row asserts the
//! `runningCount` separately from the activity's status.
//!
//! The docs the rows are read off:
//!
//! * `RegisterScalableTarget$ScalableDimension`: "ecs:service:DesiredCount - The task count of
//!   an ECS service", and `Service$desiredCount`: "The desired number of instantiations of the
//!   task definition to keep running on the service" — the capacity an
//!   `ecs:service:DesiredCount` movement asks the owning service for.
//! * `Service$runningCount` / `$pendingCount`: "The number of tasks in the cluster that are in
//!   the RUNNING state" and the same for `PENDING` — the tasks the service holds for the count
//!   it was given, which a cluster with nowhere to place a task holds none of.
//! * `CreateService`: "runs and maintains your desired number of tasks", and the scheduler's own
//!   account of the placement it cannot make ("unable to place a task because no container
//!   instance met all of its requirements") — the estate the stalled rows are built on.
//! * `ScalingActivity$StatusCode` / `$StatusMessage` / `$EndTime`: "Indicates the status of the
//!   scaling activity", "A simple message about the current status of the scaling activity" and
//!   "The Unix timestamp for when the scaling activity ended"
//!   (`smithy_query(query="shape",shape="com.amazonaws.applicationautoscaling#ScalingActivity")`),
//!   whose values are the `ScalingActivityStatusCode` enum (`Pending`, `InProgress`,
//!   `Successful`, `Overridden`, `Unfulfilled`, `Failed`).
//! * `PutMetricAlarmInput$AlarmActions`: "The actions to execute when this alarm transitions to
//!   the ALARM state from any other state", which is what wires the alarm of the second suite
//!   to the step scaling policy it executes.
//!
//! Every suite drives the production router through the shared harness in
//! `tests/all/emulator.rs`: the first over a table of movement paths, directions, magnitudes
//! and namespaces, the second over the alarm-driven step scaling topology on both kinds of
//! estate, the third over the movements a TARGET-TRACKING policy's own control loop performs —
//! the path a client drives when it asks Application Auto Scaling to hold a metric at a value
//! and then asks the activity ledger whether the scaling succeeded.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_applicationautoscaling_anyscalefrontendservice::state::ACTIVITY_FULFILMENT;

use crate::emulator::{
    is_policy_invocation, resource_id_for, Emulator, POLICY_INVOCATION_DESCRIPTION,
};

/// The status a movement carries until the owning service has the capacity it set in effect.
const IN_PROGRESS: &str = "InProgress";
/// The status it reaches once that service does. See [`IN_PROGRESS`].
const SUCCESSFUL: &str = "Successful";

/// How long a case waits before a movement the owning service has taken on must have settled:
/// the span this service gives a movement, plus generous room for the owning service to place
/// or stop the tasks the new count asks for and for the requests that read it. Nothing in the
/// emulator sleeps for it.
fn settling_wait() -> Duration {
    ACTIVITY_FULFILMENT + Duration::from_secs(20)
}

/// How long a case WATCHES a status it expects to HOLD: twice the span this service gives a
/// movement, so an activity that leaves the status it settled on is caught doing it, and the
/// clock of the service that owns the scaled resource has had every chance to place a task.
fn settled_watch() -> Duration {
    ACTIVITY_FULFILMENT * 2
}

/// How long a case watches a movement the owning service CANNOT realise, which must stay
/// in flight: many times the span this service gives a movement, so an activity that settles
/// on the strength of the span alone — or once the owning service has taken the count on
/// without being able to place the work — is caught doing it.
fn stalled_watch() -> Duration {
    ACTIVITY_FULFILMENT * 4
}

/// How long a bounded poll sleeps between looks.
const POLL: Duration = Duration::from_millis(100);

/// How long a case waits for an alarm-driven breach to reach the resource it scales.
///
/// A just-published datapoint is inside the alarm's evaluation range only once that range has
/// rolled past it, so which evaluation pass first grades it depends on where in the alarm's
/// period the publish landed — the same bounded wait `published_breach_execution.rs` gives
/// that cadence.
const BREACH_WAIT: Duration = Duration::from_secs(15);

/// The activity log of one target, newest first.
async fn activities(emulator: &Emulator, target: &Value, case: &str) -> Vec<Value> {
    let mut request = target.clone();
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

/// The newest activity of one target.
async fn newest(emulator: &Emulator, target: &Value, case: &str) -> Value {
    let listed = activities(emulator, target, case).await;
    listed
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected at least one scaling activity"))
}

/// A member of an activity as text.
fn field(activity: &Value, member: &str) -> String {
    activity[member].as_str().unwrap_or_default().to_string()
}

/// The newest activity of one target for the whole of `within`, answered as it was last read —
/// returning as soon as it LEAVES `wanted`, which is what a case that expects a status to hold
/// fails on.
async fn watched_status(
    emulator: &Emulator,
    target: &Value,
    wanted: &str,
    within: Duration,
    case: &str,
) -> Value {
    let deadline = Instant::now() + within;
    loop {
        let last = newest(emulator, target, case).await;
        if field(&last, "StatusCode") != wanted || Instant::now() >= deadline {
            return last;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// The newest activity of one target once it carries `wanted`, or once the deadline is up — so
/// a case whose movement never reaches that status fails on what it last read.
async fn awaited_status(
    emulator: &Emulator,
    target: &Value,
    wanted: &str,
    within: Duration,
    case: &str,
) -> Value {
    let deadline = Instant::now() + within;
    let mut last = newest(emulator, target, case).await;
    while field(&last, "StatusCode") != wanted && Instant::now() < deadline {
        tokio::time::sleep(POLL).await;
        last = newest(emulator, target, case).await;
    }
    last
}

/// The `runningCount` ECS reports for the suite's service once it reaches `wanted`, or once the
/// deadline is up — so a case whose cluster never places the tasks fails on what it last read.
async fn awaited_running_count(emulator: &Emulator, wanted: i64, within: Duration) -> i64 {
    let deadline = Instant::now() + within;
    let mut last = emulator.ecs_running_count(CLUSTER, SERVICE).await;
    while last != wanted && Instant::now() < deadline {
        tokio::time::sleep(POLL).await;
        last = emulator.ecs_running_count(CLUSTER, SERVICE).await;
    }
    last
}

/// The message a movement still waiting on the owning service reports.
fn awaiting_message(noun: &str, capacity: i64, namespace: &str) -> String {
    format!(
        "Successfully set {noun} to {capacity}. Waiting for change to be fulfilled by \
         {namespace}."
    )
}

/// The message the same movement reports once that service has made the capacity take effect.
fn fulfilled_message(noun: &str, capacity: i64, namespace: &str) -> String {
    format!(
        "Successfully set {noun} to {capacity}. Change successfully fulfilled by {namespace}."
    )
}

/// Assert that `activity` is a movement to `capacity` the owning service has still to take on:
/// the non-terminal status, the awaited message and no `EndTime` to report.
fn assert_awaiting(activity: &Value, noun: &str, capacity: i64, namespace: &str, case: &str) {
    let expected = awaiting_message(noun, capacity, namespace);
    assert_eq!(
        field(activity, "StatusCode"),
        IN_PROGRESS,
        "case {case:?}: expected a movement the owning service has not fulfilled to be \
         {IN_PROGRESS}, got {activity:?}"
    );
    assert_eq!(
        activity["StatusMessage"],
        json!(expected),
        "case {case:?}: expected StatusMessage {expected:?}, got {activity:?}"
    );
    assert_eq!(
        activity["EndTime"],
        Value::Null,
        "case {case:?}: expected a movement that has not ended to carry no EndTime, \
         got {activity:?}"
    );
}

/// Assert that `activity` is a movement to `capacity` the owning service has taken on: the
/// terminal status, the settled message and an `EndTime` at or after its `StartTime`.
fn assert_fulfilled(activity: &Value, noun: &str, capacity: i64, namespace: &str, case: &str) {
    let expected = fulfilled_message(noun, capacity, namespace);
    assert_eq!(
        field(activity, "StatusCode"),
        SUCCESSFUL,
        "case {case:?}: expected a movement the owning service fulfilled to be {SUCCESSFUL}, \
         got {activity:?}"
    );
    assert_eq!(
        activity["StatusMessage"],
        json!(expected),
        "case {case:?}: expected StatusMessage {expected:?}, got {activity:?}"
    );
    let start = activity["StartTime"].as_f64().unwrap_or_default();
    let end = activity["EndTime"].as_f64().unwrap_or_else(|| {
        panic!("case {case:?}: expected a fulfilled movement to carry an EndTime, got {activity:?}")
    });
    assert!(
        end >= start,
        "case {case:?}: expected EndTime {end} at or after StartTime {start}, got {activity:?}"
    );
}

/// The dimension the `ecs` rows of every suite below scale: "ecs:service:DesiredCount - The
/// task count of an ECS service".
const ECS_DIMENSION: &str = "ecs:service:DesiredCount";

/// That dimension's scaling property read as words, which the messages of its activities
/// carry. See [`ECS_DIMENSION`].
const ECS_NOUN: &str = "desired count";

/// One registration-driven movement: the estate the resource lives on, where its capacity
/// starts, the window registered next, and where the movement lands.
struct MovementRow {
    case: &'static str,
    /// The `ScalableDimension` the row scales, which names the namespace too.
    dimension: &'static str,
    /// Whether the estate the resource lives on can RUN what the capacity asks for — for
    /// `ecs`, whether its cluster has a container instance to place tasks on. It is what the
    /// movement waits on: a row whose cluster has none is short of the tasks its count asks
    /// for for ever, so its movement never leaves the status it was recorded in, and its
    /// `runningCount` is asserted to stay at nothing while it does.
    runs_tasks: bool,
    /// The capacity the resource is created at, inside the first registered window.
    starting: i64,
    /// The window registered next, which is what moves the capacity.
    window: (i64, i64),
    /// Where the capacity lands under that window.
    capacity: i64,
    /// The dimension's scaling property read as words, which the messages carry.
    noun: &'static str,
}

/// The rows differ in the direction the capacity moves, in its magnitude, in whether the estate
/// can realise the capacity at all, and in whether the owning service's stored capacity can be
/// read back in the first place.
const MOVEMENT_CATALOG: &[MovementRow] = &[
    // A scale in on a cluster that can place tasks: the scheduler brings the task set down to
    // the new count, and the movement settles.
    MovementRow {
        case: "a scale in an ECS cluster with capacity runs",
        dimension: ECS_DIMENSION,
        runs_tasks: true,
        starting: 6,
        window: (1, 3),
        capacity: 3,
        noun: ECS_NOUN,
    },
    // The symmetric leg: a scale out of three tasks the same cluster can place.
    MovementRow {
        case: "a scale out an ECS cluster with capacity runs",
        dimension: ECS_DIMENSION,
        runs_tasks: true,
        starting: 2,
        window: (5, 9),
        capacity: 5,
        noun: ECS_NOUN,
    },
    // The estate of the recorded scenario: a cluster with no container instance, where the
    // EC2 launch type has nowhere to run a task. Amazon ECS takes the count on and is short of
    // the tasks it asks for for ever, so the change is never realised and the movement never
    // ends.
    MovementRow {
        case: "a scale in an ECS cluster with no container instance stalls",
        dimension: ECS_DIMENSION,
        runs_tasks: false,
        starting: 6,
        window: (1, 3),
        capacity: 3,
        noun: ECS_NOUN,
    },
    // The same estate scaling out, by a larger magnitude.
    MovementRow {
        case: "a scale out an ECS cluster with no container instance stalls",
        dimension: ECS_DIMENSION,
        runs_tasks: false,
        starting: 2,
        window: (7, 12),
        capacity: 7,
        noun: ECS_NOUN,
    },
    // And by a single task, which is the smallest change there is.
    MovementRow {
        case: "a single-task scale in an ECS cluster with no container instance stalls",
        dimension: ECS_DIMENSION,
        runs_tasks: false,
        starting: 4,
        window: (1, 3),
        capacity: 3,
        noun: ECS_NOUN,
    },
    // A namespace whose owning service's capacity this emulator cannot read back at all: the
    // span this service gives a movement is the whole of the wait.
    MovementRow {
        case: "a namespace whose owning service's capacity cannot be read back",
        dimension: "lambda:function:ProvisionedConcurrency",
        runs_tasks: true,
        starting: 2,
        window: (6, 8),
        capacity: 6,
        noun: "provisioned concurrency",
    },
];

/// The namespace a dimension belongs to: its first segment.
fn namespace_of(dimension: &str) -> &str {
    dimension.split(':').next().unwrap_or_default()
}

/// The three identity members of a target on `dimension`.
fn target_of(dimension: &str, resource_id: &str) -> Value {
    json!({
        "ServiceNamespace": namespace_of(dimension),
        "ResourceId": resource_id,
        "ScalableDimension": dimension,
    })
}

/// Register the target `resource_id` names on `dimension` with the window `min`..`max`.
async fn register(
    emulator: &Emulator,
    dimension: &str,
    resource_id: &str,
    (min, max): (i64, i64),
    case: &str,
) {
    let mut request = target_of(dimension, resource_id);
    request["MinCapacity"] = json!(min);
    request["MaxCapacity"] = json!(max);
    let (status, body) = emulator.call("RegisterScalableTarget", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected RegisterScalableTarget {min}..{max} to answer 200, \
         got {status} {body:?}"
    );
}

/// The ECS cluster and service of a row, and the resource created for it.
const CLUSTER: &str = "fulfilment";
/// See [`CLUSTER`].
const SERVICE: &str = "web";

/// Create the resource a row scales and answer the `ResourceId` its target names it by.
async fn given_resource(emulator: &Emulator, row: &MovementRow) -> String {
    if namespace_of(row.dimension) != "ecs" {
        // A namespace whose owning service this emulator holds no store for has nothing to
        // create: the registration is accepted on its own terms.
        return resource_id_for(row.dimension);
    }
    if row.runs_tasks {
        emulator
            .given_ecs_service(CLUSTER, SERVICE, row.starting)
            .await
    } else {
        emulator
            .given_ecs_service_without_capacity(CLUSTER, SERVICE, row.starting)
            .await
    }
}

#[tokio::test]
async fn a_movement_settles_once_the_owning_service_has_realised_the_capacity_it_set() {
    for row in MOVEMENT_CATALOG {
        let case = row.case;
        let namespace = namespace_of(row.dimension);
        let emulator = Emulator::empty();
        let resource_id = given_resource(&emulator, row).await;
        let target = target_of(row.dimension, &resource_id);

        // The first registration declares a window the capacity already sits inside, so it
        // moves nothing and the log opens empty.
        register(
            &emulator,
            row.dimension,
            &resource_id,
            (1.min(row.starting), row.starting.max(row.window.1)),
            case,
        )
        .await;
        let none_yet = activities(&emulator, &target, case).await;
        assert!(
            none_yet.is_empty(),
            "case {case:?}: expected a first registration to record no activity, got {none_yet:?}"
        );

        // The movement: the window registered next holds the capacity at `row.capacity`.
        register(&emulator, row.dimension, &resource_id, row.window, case).await;
        let started = newest(&emulator, &target, case).await;
        assert_awaiting(&started, row.noun, row.capacity, namespace, case);
        let expected_description = format!("Setting {} to {}.", row.noun, row.capacity);
        assert_eq!(
            started["Description"],
            json!(expected_description),
            "case {case:?}: expected Description {expected_description:?}, got {started:?}"
        );

        if namespace == "ecs" {
            // The movement itself happened: what is outstanding is the owning service's
            // fulfilment of it, not this service's decision.
            let desired = emulator.ecs_desired_count(CLUSTER, SERVICE).await;
            assert_eq!(
                desired, row.capacity,
                "case {case:?}: expected the ECS desiredCount to be {}, got {desired}",
                row.capacity
            );
        }

        if !row.runs_tasks {
            // The estate has nowhere to run what the count asks for, so the owning service is
            // short of the tasks it took the count on for and the change is never realised:
            // the same activity keeps the status it was recorded in, with the message naming
            // what it waits on and no `EndTime`, for the whole of a watch many times the span
            // this service gives a movement.
            let stalled =
                watched_status(&emulator, &target, IN_PROGRESS, stalled_watch(), case).await;
            assert_awaiting(&stalled, row.noun, row.capacity, namespace, case);
            assert_eq!(
                stalled["ActivityId"], started["ActivityId"],
                "case {case:?}: expected the same activity to be the one still in flight, \
                 got {stalled:?}"
            );
            // And the tasks the count asks for: none of them, which is why nothing was
            // realised.
            let running = emulator.ecs_running_count(CLUSTER, SERVICE).await;
            assert_eq!(
                running, 0,
                "case {case:?}: expected the ECS runningCount to stay at 0 on a cluster with \
                 no container instance, got {running}"
            );
            // And a read does not change what the next reader sees.
            let again = activities(&emulator, &target, case).await;
            let once_more = activities(&emulator, &target, case).await;
            assert_eq!(
                again, once_more,
                "case {case:?}: expected a second read to answer identically, got {once_more:?}"
            );
            continue;
        }

        // The owning service has REALISED the capacity this movement set, so the change took
        // effect and the activity settles — the same activity, not a second one.
        let settled = awaited_status(&emulator, &target, SUCCESSFUL, settling_wait(), case).await;
        assert_fulfilled(&settled, row.noun, row.capacity, namespace, case);
        assert_eq!(
            settled["ActivityId"], started["ActivityId"],
            "case {case:?}: expected the same activity to settle, not a second one, \
             got {settled:?}"
        );
        // And it stays settled: a terminal status is terminal.
        let held = watched_status(&emulator, &target, SUCCESSFUL, settled_watch(), case).await;
        assert_fulfilled(&held, row.noun, row.capacity, namespace, case);

        if namespace == "ecs" {
            // What the scheduler then does with the tasks it holds is a different fact from the
            // change having been realised, and is read back where it lives: a cluster with
            // somewhere to run the tasks runs them.
            let running = awaited_running_count(&emulator, row.capacity, settling_wait()).await;
            assert_eq!(
                running, row.capacity,
                "case {case:?}: expected the ECS runningCount to be {}, got {running}",
                row.capacity
            );
        }

        // And a read does not change what the next reader sees.
        let again = activities(&emulator, &target, case).await;
        let once_more = activities(&emulator, &target, case).await;
        assert_eq!(
            again, once_more,
            "case {case:?}: expected a second read to answer identically, got {once_more:?}"
        );
    }
}

/// The metric namespace the alarms of the second suite watch. A customer namespace, so the
/// alarm is one a client could create itself.
const METRIC_NAMESPACE: &str = "Emulator/MovementFulfilment";
/// The metric those alarms watch inside it.
const METRIC_NAME: &str = "NonBreachDriver";
/// The value published to it, which sits below every row's threshold.
const PUBLISHED_VALUE: f64 = 50.0;
/// The threshold a `LessThanThreshold` alarm on that value breaches.
const THRESHOLD: f64 = 90.0;
/// The policy every row of the second suite puts.
const POLICY_NAME: &str = "scale-in";

/// One alarm-driven step scaling breach: the estate the ECS service lives on, where its count
/// starts, the step the policy carries and where the movement lands.
struct BreachRow {
    case: &'static str,
    /// Whether the cluster has a container instance to place the tasks on. See
    /// [`MovementRow::runs_tasks`].
    runs_tasks: bool,
    starting: i64,
    /// The window the target is registered with, which admits the adjustment in full.
    window: (i64, i64),
    /// The `ScalingAdjustment` of the single step, negative to remove capacity.
    adjustment: i64,
    /// Where the count lands: the adjustment applied to the starting count.
    capacity: i64,
}

/// The rows differ in whether the estate can realise the new count and in the magnitude of the
/// step; every row carries the topology of the recorded scenario — a `LessThanThreshold` alarm
/// whose `AlarmActions` name the policy, fed by a published datapoint.
const BREACH_CATALOG: &[BreachRow] = &[
    BreachRow {
        case: "a breach on a cluster with no container instance",
        runs_tasks: false,
        starting: 6,
        window: (1, 40),
        adjustment: -3,
        capacity: 3,
    },
    BreachRow {
        case: "a breach on a cluster with capacity",
        runs_tasks: true,
        starting: 6,
        window: (1, 40),
        adjustment: -3,
        capacity: 3,
    },
    BreachRow {
        case: "a single-task breach on a cluster with no container instance",
        runs_tasks: false,
        starting: 4,
        window: (1, 40),
        adjustment: -1,
        capacity: 3,
    },
];

/// Wait for the ECS service's `desiredCount` to reach `expected`, answering what it last read.
async fn await_desired_count(emulator: &Emulator, expected: i64, within: Duration) -> i64 {
    let deadline = Instant::now() + within;
    let mut last = emulator.ecs_desired_count(CLUSTER, SERVICE).await;
    while last != expected && Instant::now() < deadline {
        tokio::time::sleep(POLL).await;
        last = emulator.ecs_desired_count(CLUSTER, SERVICE).await;
    }
    last
}

#[tokio::test]
async fn an_alarm_driven_step_scaling_movement_settles_on_the_count_the_ecs_service_realises() {
    for row in BREACH_CATALOG {
        let case = row.case;
        let emulator = Emulator::empty();
        let resource_id = if row.runs_tasks {
            emulator
                .given_ecs_service(CLUSTER, SERVICE, row.starting)
                .await
        } else {
            emulator
                .given_ecs_service_without_capacity(CLUSTER, SERVICE, row.starting)
                .await
        };
        let target = target_of(ECS_DIMENSION, &resource_id);
        register(&emulator, ECS_DIMENSION, &resource_id, row.window, case).await;

        let mut request = target.clone();
        request["PolicyName"] = json!(POLICY_NAME);
        request["PolicyType"] = json!("StepScaling");
        request["StepScalingPolicyConfiguration"] = json!({
            "AdjustmentType": "ChangeInCapacity",
            "MetricAggregationType": "Maximum",
            // Nothing here breaches twice, so the wait a previous activity is given is named
            // rather than left to its default.
            "Cooldown": 0,
            "StepAdjustments": [
                {"MetricIntervalUpperBound": 0.0, "ScalingAdjustment": row.adjustment},
            ],
        });
        let (status, body) = emulator.call("PutScalingPolicy", request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected PutScalingPolicy to answer 200, got {status} {body:?}"
        );
        let policy_arn = body["PolicyARN"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a PolicyARN, got {body:?}"))
            .to_string();

        // The alarm a client wires itself: its actions name the policy's ARN, and the
        // published value sits below the threshold it compares against.
        let alarm_name = format!("{}-alarm", case.replace(' ', "-"));
        let (status, body) = emulator
            .call_cloudwatch(
                "PutMetricAlarm",
                json!({
                    "AlarmName": alarm_name,
                    "Namespace": METRIC_NAMESPACE,
                    "MetricName": METRIC_NAME,
                    "Dimensions": [{"Name": "ServiceName", "Value": SERVICE}],
                    "Statistic": "Maximum",
                    "Period": 10,
                    "EvaluationPeriods": 1,
                    "DatapointsToAlarm": 1,
                    "Threshold": THRESHOLD,
                    "ComparisonOperator": "LessThanThreshold",
                    "TreatMissingData": "notBreaching",
                    "AlarmActions": [policy_arn],
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected PutMetricAlarm to answer 200, got {status} {body:?}"
        );
        let (status, body) = emulator
            .call_cloudwatch(
                "PutMetricData",
                json!({
                    "Namespace": METRIC_NAMESPACE,
                    "MetricData": [{
                        "MetricName": METRIC_NAME,
                        "Dimensions": [{"Name": "ServiceName", "Value": SERVICE}],
                        "Value": PUBLISHED_VALUE,
                        // The alarm above is evaluated on a sub-minute period, which a series
                        // is readable at only when it is STORED at that resolution: "Data
                        // points with a period of less than 60 seconds are available only for
                        // custom metrics defined with a StorageResolution of 1"
                        // (`MetricDatum$StorageResolution`), a regular-resolution datapoint
                        // holding no sub-minute detail at all.
                        "StorageResolution": 1,
                    }],
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected PutMetricData to answer 200, got {status} {body:?}"
        );

        let moved = await_desired_count(&emulator, row.capacity, BREACH_WAIT).await;
        assert_eq!(
            moved, row.capacity,
            "case {case:?}: expected the breach to move the ECS desiredCount to {}, got {moved}",
            row.capacity
        );

        // The activity the breach recorded names the capacity it set, the alarm that fired and
        // the policy it executed.
        let activity = newest(&emulator, &target, case).await;
        let expected_description = format!("Setting {ECS_NOUN} to {}.", row.capacity);
        assert_eq!(
            activity["Description"],
            json!(expected_description),
            "case {case:?}: expected Description {expected_description:?}, got {activity:?}"
        );
        let cause = field(&activity, "Cause");
        assert!(
            cause.contains(&alarm_name) && cause.contains(POLICY_NAME),
            "case {case:?}: expected the Cause to name the alarm {alarm_name:?} and the policy \
             {POLICY_NAME:?}, got {cause:?}"
        );

        if !row.runs_tasks {
            // The breach's movement landed on an estate with nowhere to run what the count
            // asks for, so Amazon ECS is short of the tasks it took the count on for and the
            // change is never realised: the activity stays in flight with no `EndTime`.
            let stalled =
                watched_status(&emulator, &target, IN_PROGRESS, stalled_watch(), case).await;
            assert_awaiting(&stalled, ECS_NOUN, row.capacity, "ecs", case);
            assert_eq!(
                stalled["ActivityId"], activity["ActivityId"],
                "case {case:?}: expected the same activity to be the one still in flight, \
                 got {stalled:?}"
            );
            let running = emulator.ecs_running_count(CLUSTER, SERVICE).await;
            assert_eq!(
                running, 0,
                "case {case:?}: expected the ECS runningCount to stay at 0 on a cluster with \
                 no container instance, got {running}"
            );
            continue;
        }

        // The owning service REALISED the count the breach set, so the change took effect and
        // the activity settles — the same activity, not a second one.
        let settled = awaited_status(&emulator, &target, SUCCESSFUL, settling_wait(), case).await;
        assert_fulfilled(&settled, ECS_NOUN, row.capacity, "ecs", case);
        assert_eq!(
            settled["ActivityId"], activity["ActivityId"],
            "case {case:?}: expected the same activity to settle, not a second one, \
             got {settled:?}"
        );
        let held = watched_status(&emulator, &target, SUCCESSFUL, settled_watch(), case).await;
        assert_fulfilled(&held, ECS_NOUN, row.capacity, "ecs", case);

        // And what the scheduler did with the tasks it holds, read back where it lives.
        let running = awaited_running_count(&emulator, row.capacity, settling_wait()).await;
        assert_eq!(
            running, row.capacity,
            "case {case:?}: expected the ECS runningCount to be {}, got {running}",
            row.capacity
        );
    }
}

// ---------------------------------------------------------------------------
// A target-tracking movement settles on the count the ECS service realises
// ---------------------------------------------------------------------------
//
// The same ledger rule over the OTHER policy type: a target-tracking policy's control loop
// decides the capacity itself — "Application Auto Scaling […] scales the capacity to keep the
// metric at, or close to, the specified target value" — so the activity it records is a
// movement like any other: it reaches `Successful`, with an `EndTime` and the settled message,
// once Amazon ECS has realised the task count it set, and stays in flight on an estate that
// cannot. It is the path a client that drives scaling from Application Auto Scaling and
// verifies it through `DescribeScalingActivities` takes, and nothing about the deciding policy
// changes what the ledger owes.

/// The target value every row of the third suite holds its metric at.
///
/// `TargetTrackingScalingPolicyConfiguration$TargetValue` is "The target value for the metric",
/// and the series the rows track varies inversely with the capacity serving it, so the capacity
/// the loop asks for is `starting * measured / TargetValue`, taken up.
const TRACKED_TARGET_VALUE: f64 = 50.0;

/// The metric the rows' policies track, inside the same customer namespace the second suite's
/// alarm watches ([`METRIC_NAMESPACE`]).
///
/// A CUSTOMISED metric specification "describes a CloudWatch metric of your choosing", so the
/// load each row reads is the load it published and nothing else — where a service-authored
/// series is also written by the service that owns the resource, whose own datapoints would
/// land in the same windows.
const TRACKED_METRIC_NAME: &str = "TrackedLoad";

/// The statistic the policy's alarms fold each window of it by.
const TRACKED_STATISTIC: &str = "Average";

/// How many closed period windows a row publishes its series into: enough for the fifteen
/// periods the scale-in alarm of a tracked metric is evaluated over, and so for the three the
/// scale-out alarm grades. The window the clock is still in is published too, so a case that
/// spans a period boundary reads the same breach throughout.
const TRACKED_PUBLISHED_WINDOWS: i64 = 18;

/// One target-tracking movement: where the count starts, the window registered for it, the
/// average CPU the seeded series reports, and the count the control loop lands on.
struct TrackingRow {
    case: &'static str,
    /// Whether the cluster has a container instance to place the tasks on. See
    /// [`MovementRow::runs_tasks`].
    runs_tasks: bool,
    starting: i64,
    window: (i64, i64),
    /// The value of the tracked series in every window the policy's alarms grade.
    measured: f64,
    /// `starting * measured / TRACKED_TARGET_VALUE`, taken up.
    capacity: i64,
}

/// The rows differ in the direction the control loop moves the count, in the magnitude it moves
/// it by, and in whether the estate can realise the new count at all.
const TRACKING_CATALOG: &[TrackingRow] = &[
    // A scale out of three tasks: a reading of 90 at 3 tasks against a target of 50 asks for
    // 3 * 90 / 50 = 5.4, taken up to 6.
    TrackingRow {
        case: "a target-tracking scale out on a cluster with capacity",
        runs_tasks: true,
        starting: 3,
        window: (1, 20),
        measured: 90.0,
        capacity: 6,
    },
    // The estate of the recorded scenario — a cluster with no container instance — scaling out
    // by a larger factor: 2 * 150 / 50 = 6.
    TrackingRow {
        case: "a target-tracking scale out on a cluster with no container instance",
        runs_tasks: false,
        starting: 2,
        window: (1, 20),
        measured: 150.0,
        capacity: 6,
    },
    // The other direction, which the scale-in alarm of the pair drives: a reading of 20 at 8
    // tasks sits below that alarm's threshold (a tenth under the target, 45), and
    // 8 * 20 / 50 = 3.2, taken up to 4.
    TrackingRow {
        case: "a target-tracking scale in on a cluster with capacity",
        runs_tasks: true,
        starting: 8,
        window: (1, 20),
        measured: 20.0,
        capacity: 4,
    },
];

/// The middle of the `index`-th most recent period window that has already CLOSED.
///
/// A metric is aggregated into periods anchored at multiples of the period and an alarm grades
/// the periods that are complete, so a datapoint meant to decide an alarm now is stamped in a
/// closed window rather than in the one the clock is still in.
fn closed_window_stamp(period: f64, index: i64) -> f64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    ((now / period).floor() - index as f64) * period + period / 2.0
}

/// Publish the series the rows' policies track, in every window their alarms grade and in the
/// window the clock is still in, the way a client publishes it.
async fn publish_tracked_load(emulator: &Emulator, measured: f64, case: &str) {
    let data: Vec<Value> = (0..=TRACKED_PUBLISHED_WINDOWS)
        .map(|index| {
            json!({
                "MetricName": TRACKED_METRIC_NAME,
                "Dimensions": [{"Name": "ServiceName", "Value": SERVICE}],
                "Timestamp": closed_window_stamp(60.0, index),
                "Value": measured,
            })
        })
        .collect();
    let (status, body) = emulator
        .call_cloudwatch(
            "PutMetricData",
            json!({"Namespace": METRIC_NAMESPACE, "MetricData": data}),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected PutMetricData to answer 200, got {status} {body:?}"
    );
}

#[tokio::test]
async fn a_target_tracking_movement_settles_on_the_count_the_ecs_service_realises() {
    for row in TRACKING_CATALOG {
        let case = row.case;
        let emulator = Emulator::empty();
        let resource_id = if row.runs_tasks {
            emulator
                .given_ecs_service(CLUSTER, SERVICE, row.starting)
                .await
        } else {
            emulator
                .given_ecs_service_without_capacity(CLUSTER, SERVICE, row.starting)
                .await
        };
        let target = target_of(ECS_DIMENSION, &resource_id);
        register(&emulator, ECS_DIMENSION, &resource_id, row.window, case).await;

        let mut request = target.clone();
        request["PolicyName"] = json!("tracker");
        request["PolicyType"] = json!("TargetTrackingScaling");
        request["TargetTrackingScalingPolicyConfiguration"] = json!({
            "TargetValue": TRACKED_TARGET_VALUE,
            // Nothing here is decided twice, so the wait a previous activity is given is named
            // rather than left to its default.
            "ScaleOutCooldown": 0,
            "ScaleInCooldown": 0,
            "CustomizedMetricSpecification": {
                "Namespace": METRIC_NAMESPACE,
                "MetricName": TRACKED_METRIC_NAME,
                "Dimensions": [{"Name": "ServiceName", "Value": SERVICE}],
                "Statistic": TRACKED_STATISTIC,
            },
        });
        let (status, body) = emulator.call("PutScalingPolicy", request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected PutScalingPolicy to answer 200, got {status} {body:?}"
        );

        publish_tracked_load(&emulator, row.measured, case).await;

        let moved = await_desired_count(&emulator, row.capacity, BREACH_WAIT).await;
        assert_eq!(
            moved, row.capacity,
            "case {case:?}: expected the control loop to move the ECS desiredCount to {}, \
             got {moved} (activities {:?})",
            row.capacity,
            activities(&emulator, &target, case).await,
        );

        // The movement the loop performed, as the ledger describes it.
        let activity = newest(&emulator, &target, case).await;
        let expected_description = format!("Setting {ECS_NOUN} to {}.", row.capacity);
        assert_eq!(
            activity["Description"],
            json!(expected_description),
            "case {case:?}: expected Description {expected_description:?}, got {activity:?}"
        );
        let cause = field(&activity, "Cause");
        assert!(
            cause.contains("TargetTracking") && cause.contains("tracker"),
            "case {case:?}: expected the Cause to name the policy's own alarm and the policy \
             tracker, got {cause:?}"
        );

        if !row.runs_tasks {
            // The loop's movement landed on an estate with nowhere to run what the count asks
            // for, so Amazon ECS never realises it: the SIZING activity is still in flight with
            // no `EndTime`, and no movement of this target has succeeded. The INVOCATION that
            // issued the change is settled all the same — what that record reports is that the
            // policy acted — so the one successful activity in the ledger is that record
            // ([`a_policy_invocation_settles_beside_the_sizing_activity_it_issued`]).
            let stalled =
                watched_status(&emulator, &target, IN_PROGRESS, stalled_watch(), case).await;
            assert_awaiting(&stalled, ECS_NOUN, row.capacity, "ecs", case);
            let listed = activities(&emulator, &target, case).await;
            let successful: Vec<&Value> = listed
                .iter()
                .filter(|entry| field(entry, "StatusCode") == SUCCESSFUL)
                .collect();
            assert!(
                successful.iter().all(|entry| is_policy_invocation(entry)),
                "case {case:?}: expected no MOVEMENT to be {SUCCESSFUL} for a count Amazon ECS \
                 cannot realise, got {listed:?}"
            );
            assert_eq!(
                successful.len(),
                1,
                "case {case:?}: expected the invocation that issued the change to be the one \
                 {SUCCESSFUL} activity, got {listed:?}"
            );
            continue;
        }

        // Amazon ECS has REALISED the count the loop set, so the change took effect and this
        // same activity reaches its terminal status with the instant it ended.
        let settled = awaited_status(&emulator, &target, SUCCESSFUL, settling_wait(), case).await;
        assert_fulfilled(&settled, ECS_NOUN, row.capacity, "ecs", case);
        assert_eq!(
            settled["ActivityId"], activity["ActivityId"],
            "case {case:?}: expected the same activity to settle, not a second one, \
             got {settled:?}"
        );
        // And a terminal status is terminal: it is still what the ledger reports for the whole
        // of the watch, which is the answer a client filtering on it polls for.
        let held = watched_status(&emulator, &target, SUCCESSFUL, settled_watch(), case).await;
        assert_fulfilled(&held, ECS_NOUN, row.capacity, "ecs", case);

        // Read as a client reads it: the default view of the ledger holds this one movement and
        // the invocation that issued it, and both are reported as having succeeded.
        let listed = activities(&emulator, &target, case).await;
        let successful: Vec<&Value> = listed
            .iter()
            .filter(|entry| field(entry, "StatusCode") == SUCCESSFUL)
            .collect();
        assert_eq!(
            successful.len(),
            2,
            "case {case:?}: expected the movement and the invocation that issued it to be the \
             {SUCCESSFUL} activities in the ledger, got {listed:?}"
        );
        assert_eq!(
            successful
                .iter()
                .filter(|entry| is_policy_invocation(entry))
                .count(),
            1,
            "case {case:?}: expected exactly one of them to be the invocation record, \
             got {listed:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// A stalled movement settles once the capacity to realise it arrives
// ---------------------------------------------------------------------------
//
// The other half of the rule, and what makes the status a reading of the owning service rather
// than a verdict of this one: a movement is in flight because the service that owns the resource
// has not realised its capacity, so the moment that service CAN — a container instance registers
// into the cluster, which is the capacity "the EC2 launch type runs your tasks on" — the same
// activity settles. Nothing of this service is called in between: the only thing that changed is
// what Amazon ECS can answer about the count it was given.

/// One stalled movement whose estate is then given capacity: where the count starts, the window
/// registered next, and where the movement lands.
struct ArrivalRow {
    case: &'static str,
    /// The count the service is created at, inside the first registered window.
    starting: i64,
    /// The window registered next, which is what moves the count.
    window: (i64, i64),
    /// Where the count lands under that window.
    capacity: i64,
}

/// The rows differ in the direction the count moves and in the magnitude it moves by; every row
/// starts on a cluster with no container instance, so every movement is stalled before the
/// capacity arrives.
const ARRIVAL_CATALOG: &[ArrivalRow] = &[
    // A scale in: the count comes down, and the tasks it still asks for are the ones the
    // cluster cannot place until it has somewhere to put them.
    ArrivalRow {
        case: "a stalled scale in settles once the cluster has capacity",
        starting: 6,
        window: (1, 3),
        capacity: 3,
    },
    // A scale out, by a larger magnitude.
    ArrivalRow {
        case: "a stalled scale out settles once the cluster has capacity",
        starting: 2,
        window: (7, 12),
        capacity: 7,
    },
    // And by a single task, which is the smallest change there is.
    ArrivalRow {
        case: "a stalled single-task scale in settles once the cluster has capacity",
        starting: 4,
        window: (1, 3),
        capacity: 3,
    },
];

#[tokio::test]
async fn a_stalled_movement_settles_once_the_capacity_to_realise_it_arrives() {
    for row in ARRIVAL_CATALOG {
        let case = row.case;
        let emulator = Emulator::empty();
        let resource_id = emulator
            .given_ecs_service_without_capacity(CLUSTER, SERVICE, row.starting)
            .await;
        let target = target_of(ECS_DIMENSION, &resource_id);
        // The first registration declares a window the count already sits inside, so it moves
        // nothing; the second is what moves it.
        register(
            &emulator,
            ECS_DIMENSION,
            &resource_id,
            (1.min(row.starting), row.starting.max(row.window.1)),
            case,
        )
        .await;
        register(&emulator, ECS_DIMENSION, &resource_id, row.window, case).await;

        // The movement was made and cannot be realised: the cluster has nowhere to run the
        // tasks the new count asks for, so the activity is in flight and stays there for the
        // whole of a watch many times the span this service gives a movement.
        let started = newest(&emulator, &target, case).await;
        assert_awaiting(&started, ECS_NOUN, row.capacity, "ecs", case);
        let stalled = watched_status(&emulator, &target, IN_PROGRESS, stalled_watch(), case).await;
        assert_awaiting(&stalled, ECS_NOUN, row.capacity, "ecs", case);

        // The capacity ARRIVES: one container instance registers into the cluster, which is
        // what lets the scheduler place the tasks the count asks for. No call is made to this
        // service at all.
        emulator.given_container_instance(CLUSTER).await;

        // So the SAME activity reaches its terminal status, with the settled message and the
        // instant it ended: the ledger's answer changed because the owning service's did.
        let settled = awaited_status(&emulator, &target, SUCCESSFUL, settling_wait(), case).await;
        assert_fulfilled(&settled, ECS_NOUN, row.capacity, "ecs", case);
        assert_eq!(
            settled["ActivityId"], started["ActivityId"],
            "case {case:?}: expected the stalled activity itself to settle, not a second one, \
             got {settled:?}"
        );
        let running = awaited_running_count(&emulator, row.capacity, settling_wait()).await;
        assert_eq!(
            running, row.capacity,
            "case {case:?}: expected the ECS runningCount to reach {} once the cluster has \
             capacity, got {running}",
            row.capacity
        );
    }
}

// ---------------------------------------------------------------------------
// A policy invocation settles beside the sizing activity it issued
// ---------------------------------------------------------------------------
//
// One alarm-driven policy invocation leaves TWO records in the ledger, because they report two
// different things. The SIZING activity reports a capacity change, so it is outstanding until
// the owning service has realised that capacity and stays `InProgress` for ever on an estate
// that cannot (the suites above). The INVOCATION activity reports that the alarm invoked the
// policy and that the capacity change was issued — which this service decides by itself — so it
// is terminal at the instant it is recorded: `Successful`, with an `EndTime`, whatever the
// owning service does with the capacity afterwards.
//
// That is the answer `DescribeScalingActivities` owes a client asking "did my policy fire, and
// did the invocation succeed?": a policy that really moved capacity leaves at least one
// `Successful` activity even where the new capacity is never realised, so a client filtering the
// log on that status can tell a policy that was never invoked from one whose target has not
// caught up.
//
// The rows differ in the policy TYPE whose invocation is recorded, in the direction and
// magnitude of the movement it issues, and in whether the estate can realise that movement at
// all.

/// Which kind of policy a row's invocation comes from, and so what invokes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InvokedPolicy {
    /// A `StepScaling` policy, fired by an alarm a client wires to it through its
    /// `AlarmActions`.
    Step,
    /// A `TargetTrackingScaling` policy, fired by one of the alarms the policy itself minted on
    /// the metric it tracks.
    TargetTracking,
}

/// One policy invocation that issued a capacity change.
struct InvocationRow {
    case: &'static str,
    policy: InvokedPolicy,
    /// Whether the cluster has a container instance to place the tasks on. See
    /// [`MovementRow::runs_tasks`].
    runs_tasks: bool,
    starting: i64,
    window: (i64, i64),
    /// The `ScalingAdjustment` of the single step, for an [`InvokedPolicy::Step`] row.
    adjustment: i64,
    /// The value of the tracked series, for an [`InvokedPolicy::TargetTracking`] row.
    measured: f64,
    /// Where the count lands.
    capacity: i64,
}

/// The policy each row below puts, by the type it is.
const INVOCATION_POLICY_NAME: &str = "invoked";

const INVOCATION_CATALOG: &[InvocationRow] = &[
    // The estate of the recorded scenario: a step scaling policy scaling out a service whose
    // cluster has no container instance, so the count it sets is never realised.
    InvocationRow {
        case: "a step scaling scale out on a cluster with no container instance",
        policy: InvokedPolicy::Step,
        runs_tasks: false,
        starting: 2,
        window: (1, 20),
        adjustment: 6,
        measured: 0.0,
        capacity: 8,
    },
    // The other direction, by another magnitude, on a cluster that realises the count: the
    // invocation record is the same record, settled at the same instant.
    InvocationRow {
        case: "a step scaling scale in on a cluster with capacity",
        policy: InvokedPolicy::Step,
        runs_tasks: true,
        starting: 5,
        window: (1, 20),
        adjustment: -3,
        measured: 0.0,
        capacity: 2,
    },
    // The other policy TYPE, whose own control loop decides the capacity: 2 * 150 / 50 = 6,
    // again on the estate that can never realise it.
    InvocationRow {
        case: "a target-tracking scale out on a cluster with no container instance",
        policy: InvokedPolicy::TargetTracking,
        runs_tasks: false,
        starting: 2,
        window: (1, 20),
        adjustment: 0,
        measured: 150.0,
        capacity: 6,
    },
];

/// Put the row's policy and arrange for it to be invoked, answering the name of the alarm whose
/// transition invokes it where the row's client wires one itself.
async fn given_invoked_policy(
    emulator: &Emulator,
    target: &Value,
    row: &InvocationRow,
) -> Option<String> {
    let case = row.case;
    let mut request = target.clone();
    request["PolicyName"] = json!(INVOCATION_POLICY_NAME);
    match row.policy {
        InvokedPolicy::Step => {
            request["PolicyType"] = json!("StepScaling");
            request["StepScalingPolicyConfiguration"] = json!({
                "AdjustmentType": "ChangeInCapacity",
                "MetricAggregationType": "Maximum",
                // Nothing here breaches twice, so the wait a previous activity is given is
                // named rather than left to its default.
                "Cooldown": 0,
                "StepAdjustments": [
                    {"MetricIntervalUpperBound": 0.0, "ScalingAdjustment": row.adjustment},
                ],
            });
        }
        InvokedPolicy::TargetTracking => {
            request["PolicyType"] = json!("TargetTrackingScaling");
            request["TargetTrackingScalingPolicyConfiguration"] = json!({
                "TargetValue": TRACKED_TARGET_VALUE,
                "ScaleOutCooldown": 0,
                "ScaleInCooldown": 0,
                "CustomizedMetricSpecification": {
                    "Namespace": METRIC_NAMESPACE,
                    "MetricName": TRACKED_METRIC_NAME,
                    "Dimensions": [{"Name": "ServiceName", "Value": SERVICE}],
                    "Statistic": TRACKED_STATISTIC,
                },
            });
        }
    }
    let (status, body) = emulator.call("PutScalingPolicy", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected PutScalingPolicy to answer 200, got {status} {body:?}"
    );
    if row.policy == InvokedPolicy::TargetTracking {
        // The policy minted its own alarms on the metric it tracks, so publishing the series is
        // what puts one of them in `ALARM`.
        publish_tracked_load(emulator, row.measured, case).await;
        return None;
    }
    let policy_arn = body["PolicyARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a PolicyARN, got {body:?}"))
        .to_string();
    // The alarm a client wires itself: its actions name the policy's ARN, and the published
    // value sits below the threshold it compares against.
    let alarm_name = format!("{}-alarm", case.replace(' ', "-"));
    let (status, body) = emulator
        .call_cloudwatch(
            "PutMetricAlarm",
            json!({
                "AlarmName": alarm_name,
                "Namespace": METRIC_NAMESPACE,
                "MetricName": METRIC_NAME,
                "Dimensions": [{"Name": "ServiceName", "Value": SERVICE}],
                "Statistic": "Maximum",
                "Period": 10,
                "EvaluationPeriods": 1,
                "DatapointsToAlarm": 1,
                "Threshold": THRESHOLD,
                "ComparisonOperator": "LessThanThreshold",
                "TreatMissingData": "notBreaching",
                "AlarmActions": [policy_arn],
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected PutMetricAlarm to answer 200, got {status} {body:?}"
    );
    let (status, body) = emulator
        .call_cloudwatch(
            "PutMetricData",
            json!({
                "Namespace": METRIC_NAMESPACE,
                "MetricData": [{
                    "MetricName": METRIC_NAME,
                    "Dimensions": [{"Name": "ServiceName", "Value": SERVICE}],
                    "Value": PUBLISHED_VALUE,
                    // The alarm above is evaluated on a sub-minute period, which a series is
                    // readable at only when it is STORED at that resolution
                    // (`MetricDatum$StorageResolution`).
                    "StorageResolution": 1,
                }],
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected PutMetricData to answer 200, got {status} {body:?}"
    );
    Some(alarm_name)
}

/// The two activities one invocation left for `target`: the capacity-sizing record and the
/// invocation record, told apart by the `Description` only the latter carries.
async fn invocation_pair(emulator: &Emulator, target: &Value, case: &str) -> (Value, Value) {
    let listed = activities(emulator, target, case).await;
    let invocations: Vec<&Value> = listed
        .iter()
        .filter(|activity| is_policy_invocation(activity))
        .collect();
    assert_eq!(
        invocations.len(),
        1,
        "case {case:?}: expected exactly one invocation record, got {listed:?}"
    );
    let sizing: Vec<&Value> = listed
        .iter()
        .filter(|activity| !is_policy_invocation(activity))
        .collect();
    assert_eq!(
        sizing.len(),
        1,
        "case {case:?}: expected exactly one capacity-sizing record, got {listed:?}"
    );
    (sizing[0].clone(), invocations[0].clone())
}

#[tokio::test]
async fn a_policy_invocation_settles_beside_the_sizing_activity_it_issued() {
    for row in INVOCATION_CATALOG {
        let case = row.case;
        let emulator = Emulator::empty();
        let resource_id = if row.runs_tasks {
            emulator
                .given_ecs_service(CLUSTER, SERVICE, row.starting)
                .await
        } else {
            emulator
                .given_ecs_service_without_capacity(CLUSTER, SERVICE, row.starting)
                .await
        };
        let target = target_of(ECS_DIMENSION, &resource_id);
        register(&emulator, ECS_DIMENSION, &resource_id, row.window, case).await;
        let alarm_name = given_invoked_policy(&emulator, &target, row).await;

        let moved = await_desired_count(&emulator, row.capacity, BREACH_WAIT).await;
        assert_eq!(
            moved, row.capacity,
            "case {case:?}: expected the invocation to move the ECS desiredCount to {}, \
             got {moved} (activities {:?})",
            row.capacity,
            activities(&emulator, &target, case).await,
        );

        // The pair the invocation left: the sizing record naming the capacity it set, and the
        // invocation record naming the trigger, both caused by the same transition.
        let (sizing, invocation) = invocation_pair(&emulator, &target, case).await;
        let expected_description = format!("Setting {ECS_NOUN} to {}.", row.capacity);
        assert_eq!(
            field(&sizing, "Description"),
            expected_description,
            "case {case:?}: expected the sizing record's Description {expected_description:?}, \
             got {sizing:?}"
        );
        assert_eq!(
            field(&invocation, "Description"),
            POLICY_INVOCATION_DESCRIPTION,
            "case {case:?}: expected the invocation record's Description \
             {POLICY_INVOCATION_DESCRIPTION:?}, got {invocation:?}"
        );
        let cause = field(&invocation, "Cause");
        assert!(
            cause.contains(INVOCATION_POLICY_NAME),
            "case {case:?}: expected the invocation's Cause to name the policy \
             {INVOCATION_POLICY_NAME:?}, got {cause:?}"
        );
        if let Some(alarm_name) = &alarm_name {
            assert!(
                cause.contains(alarm_name),
                "case {case:?}: expected the invocation's Cause to name the alarm \
                 {alarm_name:?}, got {cause:?}"
            );
        }
        assert_eq!(
            cause,
            field(&sizing, "Cause"),
            "case {case:?}: expected both records of one invocation to report the same Cause, \
             got {invocation:?} beside {sizing:?}"
        );
        assert_eq!(
            invocation["NotScaledReasons"],
            Value::Null,
            "case {case:?}: expected an invocation that scaled to carry no NotScaledReasons, \
             got {invocation:?}"
        );
        assert_ne!(
            invocation["ActivityId"], sizing["ActivityId"],
            "case {case:?}: expected the two records to carry ActivityIds of their own, \
             got {invocation:?} beside {sizing:?}"
        );

        // The invocation's own record is terminal from the instant it was written, and stays so
        // for the whole of a watch — while the sizing record of an estate that cannot realise
        // the capacity is still in flight with no `EndTime` throughout.
        let watch = if row.runs_tasks {
            settled_watch()
        } else {
            stalled_watch()
        };
        let deadline = Instant::now() + watch;
        loop {
            let (sizing, invocation) = invocation_pair(&emulator, &target, case).await;
            assert_eq!(
                field(&invocation, "StatusCode"),
                SUCCESSFUL,
                "case {case:?}: expected the invocation that issued the change to report \
                 {SUCCESSFUL}, got {invocation:?}"
            );
            let start = invocation["StartTime"].as_f64().unwrap_or_default();
            let end = invocation["EndTime"].as_f64().unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected a settled invocation to carry an EndTime, \
                     got {invocation:?}"
                )
            });
            assert!(
                end >= start,
                "case {case:?}: expected EndTime {end} at or after StartTime {start}, \
                 got {invocation:?}"
            );
            if !row.runs_tasks {
                assert_awaiting(&sizing, ECS_NOUN, row.capacity, "ecs", case);
            }
            if Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(POLL).await;
        }

        if row.runs_tasks {
            // And the estate that CAN realise the capacity settles the sizing record too, which
            // is the second successful activity of the same invocation.
            let settled =
                awaited_status(&emulator, &target, SUCCESSFUL, settling_wait(), case).await;
            assert_fulfilled(&settled, ECS_NOUN, row.capacity, "ecs", case);
        }
    }
}

