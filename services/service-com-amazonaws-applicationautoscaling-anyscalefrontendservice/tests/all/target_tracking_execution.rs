// SPDX-License-Identifier: CC0-1.0

//! EXECUTING a target-tracking scaling policy: what a breach of the alarms it minted does to
//! the resource the scalable target scales, end to end over the wire.
//!
//! The rules under test:
//!
//! * a target-tracking policy carries no adjustment, so when one of the two alarms it minted
//!   on the metric it tracks is in `ALARM` the policy moves the capacity to the LEAST capacity
//!   at which that metric would sit at the target value — "Application Auto Scaling […] scales
//!   the capacity to keep the metric at, or close to, the specified target value". For a
//!   metric that counts the capacity units CONSUMED over the alarm's period that capacity is
//!   `measured / (TargetValue% * period)`, and for a metric that already is the quantity the
//!   target names, which varies inversely with the capacity serving it, it is
//!   `current * measured / TargetValue`; the result is clamped into the `MinCapacity` /
//!   `MaxCapacity` the target carries at that instant, and recorded as one scaling activity;
//! * `SuspendedState.DynamicScalingOutSuspended` — "Whether scale out by a target tracking
//!   scaling policy or a step scaling policy is suspended" — WITHHOLDS that movement: the
//!   suspended target keeps the same alarms as an unsuspended control, records no scaling
//!   activity at all (including in the `IncludeNotScaledActivities` view) while its own
//!   scale-out alarm sits in `ALARM`, and stays at the capacity it started at. The decision is
//!   DROPPED rather than deferred: what invokes a policy is an alarm's TRANSITION into `ALARM`,
//!   so lifting the suspension replays nothing while the alarm goes on standing where it stood,
//!   and the capacity moves on the next transition of that alarm — as a `Successful` activity
//!   whose `Cause` names the alarm and the policy and whose `Description` names the capacity
//!   that was set.
//! * the pair a policy minted is GRADED whether or not anybody calls CloudWatch: those alarms
//!   are written into the alarm store by this service and the series they watch is published
//!   into the metric store by the service that owns the scaled resource, so a client that
//!   drives load through that owning service makes no CloudWatch request at all — and the
//!   policy still moves the capacity its target value asks for.
//! * the capacity a breach answers with is the one the PEAK of the range its alarm graded asks
//!   for: an alarm fires because every datapoint of its evaluation range breached, so a
//!   capacity computed from the newest of them alone would leave the metric past the target for
//!   the rest of the same breach.
//! * that capacity is an ABSOLUTE capacity, so it belongs to the capacity the series it was
//!   computed from was MEASURED at: a measurement the evaluation read over a span the policy
//!   moved the capacity during or after still reports the series at the capacity that movement
//!   started from, so it asks for no more than that movement already delivered and the control
//!   loop comes to REST rather than re-applying the same correction until the registered
//!   `MaxCapacity` absorbs it
//!   ([`a_measurement_taken_before_the_policys_own_movement_moves_nothing`]).
//!
//! * that capacity is an ABSOLUTE capacity, so it belongs to the capacity the series it was
//!   computed from was MEASURED at: a reading a movement of the target has already been made for
//!   goes on asking for the capacity that movement provided, which is what makes a CLOSED loop —
//!   one whose series responds to the capacity under it — converge on the fixed point its target
//!   value states and come to rest there instead of walking on to the registered `MaxCapacity`
//!   ([`converges_and_rests`]).
//!
//! Every case goes through the front door a client uses — the table, the target, the policy,
//! the alarm state and the read-back of the provisioned capacity are all requests. The only
//! thing not published over the wire is the load itself: `PutMetricData` refuses an `AWS/`
//! namespace, so the consumed-capacity and CPU series the alarms watch are seeded into the
//! metric store the way the service that owns each of them writes it
//! ([`crate::emulator::Emulator::seed_metric_data`]).

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::emulator::{alarm_kind, alarm_kinds, Emulator};

/// How long a poll that waits for a clock keeps looking, and how long it sleeps between
/// looks. Generous: both the alarm clock and the scaling clock wake up several times inside
/// this window, and nothing in the emulator sleeps for either.
const CLOCK_WAIT: Duration = Duration::from_secs(10);
/// See [`CLOCK_WAIT`].
const CLOCK_POLL: Duration = Duration::from_millis(100);

/// How many closed period windows a row seeds its series into.
///
/// The scale-in alarm of a tracked metric is evaluated over fifteen periods, so a breach of it
/// has to be fifteen datapoints wide; the scale-out alarms need two or three. Seeding this
/// many covers every one of them.
const SEEDED_WINDOWS: i64 = 18;

/// Which alarm of the pair on the tracked metric a row breaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    /// `AlarmHigh`: the metric is above the target.
    Out,
    /// `AlarmLow`: the metric is below the buffered target.
    In,
}

impl Direction {
    /// The kind segment the alarm of this direction carries in its name.
    fn alarm_kind(self) -> &'static str {
        match self {
            Self::Out => "AlarmHigh",
            Self::In => "AlarmLow",
        }
    }
}

/// The resource a row scales, and the series its policy tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tracked {
    /// A PROVISIONED DynamoDB table's read capacity, tracked by
    /// `DynamoDBReadCapacityUtilization`: a Sum of the units consumed over each 60-second
    /// period.
    DynamodbRead,
    /// The same table's WRITE capacity, tracked by `DynamoDBWriteCapacityUtilization`: the
    /// other half of the same provisioned throughput, published as its own series.
    DynamodbWrite,
    /// An ECS service's task count, tracked by `ECSServiceAverageCPUUtilization`: an Average
    /// percentage, which is already the quantity the target value is expressed in.
    EcsCpu,
}

/// One execution to pin: the capacity the resource starts at, the window it is registered
/// with, the policy's target value, the value the seeded series takes in each graded window,
/// and the capacity the movement must land on.
struct ExecutionRow {
    case: &'static str,
    tracked: Tracked,
    starting: i64,
    min: i64,
    max: i64,
    target_value: f64,
    /// The value of the tracked series in each seeded window: a Sum of consumed units for a
    /// consumed-units metric, an Average percentage for the ECS row.
    measured: f64,
    direction: Direction,
    capacity: i64,
}

/// The rows differ along what the rule generalises over: which service owns the resource,
/// whether the tracked metric counts consumed units or is already a percentage, the direction
/// the alarm breaches in, the target value, and whether the capacity the control loop asks for
/// falls inside the registered window or past either bound.
const EXECUTION_CATALOG: &[ExecutionRow] = &[
    // 300 consumed units a minute at a 50% target is 10 units of provisioned capacity:
    // 300 / (0.5 * 60).
    ExecutionRow {
        case: "a DynamoDB read breach inside the window",
        tracked: Tracked::DynamodbRead,
        starting: 2,
        min: 1,
        max: 50,
        target_value: 50.0,
        measured: 300.0,
        direction: Direction::Out,
        capacity: 10,
    },
    // The same arithmetic at a different target: 300 / (0.25 * 60) is 20 units.
    ExecutionRow {
        case: "a DynamoDB read breach at a 25% target",
        tracked: Tracked::DynamodbRead,
        starting: 2,
        min: 1,
        max: 50,
        target_value: 25.0,
        measured: 300.0,
        direction: Direction::Out,
        capacity: 20,
    },
    // A fraction of a unit short of the target is still short of it: 310 / 30 is 10.33 units,
    // taken up.
    ExecutionRow {
        case: "a DynamoDB read breach that lands between two units",
        tracked: Tracked::DynamodbRead,
        starting: 2,
        min: 1,
        max: 50,
        target_value: 50.0,
        measured: 310.0,
        direction: Direction::Out,
        capacity: 11,
    },
    // 3000 / 30 is 100 units, which is past the ceiling: the movement happens AT the ceiling.
    ExecutionRow {
        case: "a DynamoDB read breach past the ceiling",
        tracked: Tracked::DynamodbRead,
        starting: 2,
        min: 1,
        max: 12,
        target_value: 50.0,
        measured: 3000.0,
        direction: Direction::Out,
        capacity: 12,
    },
    // Scaling IN: 60 consumed units a minute is below the scale-in alarm's threshold
    // ((50 - 20)% of 10 units over 60 s = 180), and the capacity that puts the load at the
    // target is 60 / 30 = 2 units.
    ExecutionRow {
        case: "a DynamoDB read scale-in inside the window",
        tracked: Tracked::DynamodbRead,
        starting: 10,
        min: 1,
        max: 50,
        target_value: 50.0,
        measured: 60.0,
        direction: Direction::In,
        capacity: 2,
    },
    // The same scale-in against a floor it may not go under: the movement happens AT the floor.
    ExecutionRow {
        case: "a DynamoDB read scale-in past the floor",
        tracked: Tracked::DynamodbRead,
        starting: 10,
        min: 6,
        max: 50,
        target_value: 50.0,
        measured: 60.0,
        direction: Direction::In,
        capacity: 6,
    },
    // A metric that already IS the quantity the target names: 4 tasks averaging 75% CPU
    // against a 50% target need 4 * 75 / 50 = 6 tasks.
    ExecutionRow {
        case: "an ECS CPU breach on a percentage metric",
        tracked: Tracked::EcsCpu,
        starting: 4,
        min: 1,
        max: 20,
        target_value: 50.0,
        measured: 75.0,
        direction: Direction::Out,
        capacity: 6,
    },
    // The mirror of it: 6 tasks averaging 20% CPU are below the scale-in alarm's threshold
    // (a tenth under the target, 45%), and 6 * 20 / 50 = 2.4 tasks, taken up to 3.
    ExecutionRow {
        case: "an ECS CPU scale-in on a percentage metric",
        tracked: Tracked::EcsCpu,
        starting: 6,
        min: 1,
        max: 20,
        target_value: 50.0,
        measured: 20.0,
        direction: Direction::In,
        capacity: 3,
    },
];

/// The middle of the `index`-th most recent period window that has already CLOSED.
///
/// A metric is aggregated into periods anchored at multiples of the period and an alarm grades
/// the periods that are complete, so a datapoint meant to decide an alarm now is stamped in a
/// closed window rather than in the one the clock is still in.
fn graded_window_stamp(period: f64, index: i64) -> f64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    ((now / period).floor() - index as f64) * period + period / 2.0
}

/// The three identity members of the scalable target a row registers.
fn target_of(row: &ExecutionRow, resource_id: &str) -> Value {
    json!({
        "ServiceNamespace": match row.tracked {
            Tracked::DynamodbRead | Tracked::DynamodbWrite => "dynamodb",
            Tracked::EcsCpu => "ecs",
        },
        "ResourceId": resource_id,
        "ScalableDimension": match row.tracked {
            Tracked::DynamodbRead => "dynamodb:table:ReadCapacityUnits",
            Tracked::DynamodbWrite => "dynamodb:table:WriteCapacityUnits",
            Tracked::EcsCpu => "ecs:service:DesiredCount",
        },
    })
}

/// The predefined metric type a row's policy tracks.
fn metric_type(tracked: Tracked) -> &'static str {
    match tracked {
        Tracked::DynamodbRead => "DynamoDBReadCapacityUtilization",
        Tracked::DynamodbWrite => "DynamoDBWriteCapacityUtilization",
        Tracked::EcsCpu => "ECSServiceAverageCPUUtilization",
    }
}

/// The series a row's policy tracks, as the service that OWNS the scaled resource publishes it:
/// its namespace, its metric name and the dimensions that identify the resource.
fn tracked_series_of<'a>(
    row: &ExecutionRow,
    resource: &'a str,
) -> (&'static str, &'static str, Vec<(&'a str, &'a str)>) {
    match row.tracked {
        Tracked::DynamodbRead => (
            "AWS/DynamoDB",
            "ConsumedReadCapacityUnits",
            vec![("TableName", resource)],
        ),
        Tracked::DynamodbWrite => (
            "AWS/DynamoDB",
            "ConsumedWriteCapacityUnits",
            vec![("TableName", resource)],
        ),
        Tracked::EcsCpu => (
            "AWS/ECS",
            "CPUUtilization",
            vec![("ClusterName", "tracked"), ("ServiceName", resource)],
        ),
    }
}

/// Seed the series a row's policy tracks, in every window its alarms grade.
fn seed_load(emulator: &Emulator, row: &ExecutionRow, resource: &str) {
    let (namespace, metric, dimensions) = tracked_series_of(row, resource);
    for index in 1..=SEEDED_WINDOWS {
        emulator.seed_metric_data(
            namespace,
            metric,
            &dimensions,
            graded_window_stamp(60.0, index),
            &[row.measured],
        );
    }
}

/// Put the target-tracking policy a row describes, with both cooldowns at zero so no row waits
/// for a previous activity, and answer the `PolicyARN`.
async fn put_policy(emulator: &Emulator, row: &ExecutionRow, target: &Value, name: &str) -> String {
    let mut request = target.clone();
    request["PolicyName"] = json!(name);
    request["PolicyType"] = json!("TargetTrackingScaling");
    request["TargetTrackingScalingPolicyConfiguration"] = json!({
        "TargetValue": row.target_value,
        "ScaleOutCooldown": 0,
        "ScaleInCooldown": 0,
        "PredefinedMetricSpecification": {"PredefinedMetricType": metric_type(row.tracked)},
    });
    let (status, body) = emulator.call("PutScalingPolicy", request).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected PutScalingPolicy to answer 200, got {status} {body:?}",
        row.case
    );
    body["PolicyARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: expected a PolicyARN, got {body:?}", row.case))
        .to_string()
}

/// Every alarm CloudWatch holds under the `TargetTracking` prefix, each as
/// `(kind, StateValue)`.
async fn alarm_states(emulator: &Emulator) -> Vec<(String, String)> {
    emulator
        .target_tracking_alarms()
        .await
        .iter()
        .map(|alarm| {
            (
                alarm_kind(alarm),
                alarm["StateValue"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// Wait for the alarm of `kind` to be evaluated into `ALARM`, answering its `AlarmName`.
///
/// The poll is the TEST waiting for CloudWatch's own alarm clock to grade the seeded series;
/// a `DescribeAlarms` is also what leaves that clock running.
async fn await_alarm(emulator: &Emulator, kind: &str, case: &str) -> String {
    let deadline = Instant::now() + CLOCK_WAIT;
    loop {
        let alarms = emulator.target_tracking_alarms().await;
        let breaching = alarms.iter().find(|alarm| {
            alarm_kind(alarm) == kind && alarm["StateValue"].as_str() == Some("ALARM")
        });
        if let Some(alarm) = breaching {
            return alarm["AlarmName"]
                .as_str()
                .unwrap_or_default()
                .to_string();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the {kind} alarm to be evaluated into ALARM, got {:?}",
            alarm_states(emulator).await
        );
        tokio::time::sleep(CLOCK_POLL).await;
    }
}

/// The capacity the service that owns a row's resource holds for it right now.
async fn capacity_of(emulator: &Emulator, row: &ExecutionRow, resource: &str) -> i64 {
    match row.tracked {
        Tracked::DynamodbRead | Tracked::DynamodbWrite => {
            let (status, body) = emulator
                .call_dynamodb("DescribeTable", json!({"TableName": resource}))
                .await;
            assert_eq!(
                status, 200,
                "case {:?}: expected DescribeTable to answer 200, got {status} {body:?}",
                row.case
            );
            let member = if row.tracked == Tracked::DynamodbRead {
                "ReadCapacityUnits"
            } else {
                "WriteCapacityUnits"
            };
            body["Table"]["ProvisionedThroughput"][member]
                .as_i64()
                .unwrap_or_default()
        }
        Tracked::EcsCpu => emulator.ecs_desired_count("tracked", resource).await,
    }
}

/// Wait for that capacity to reach `expected`, answering what it last read.
async fn await_capacity(
    emulator: &Emulator,
    row: &ExecutionRow,
    resource: &str,
    expected: i64,
) -> i64 {
    await_capacity_within(emulator, row, resource, expected, CLOCK_WAIT).await
}

/// [`await_capacity`] over the window the caller chooses, for a row that waits on a longer
/// chain of clocks than one this suite has already stepped by hand.
async fn await_capacity_within(
    emulator: &Emulator,
    row: &ExecutionRow,
    resource: &str,
    expected: i64,
    within: Duration,
) -> i64 {
    let deadline = Instant::now() + within;
    let mut last = capacity_of(emulator, row, resource).await;
    while last != expected && Instant::now() < deadline {
        tokio::time::sleep(CLOCK_POLL).await;
        last = capacity_of(emulator, row, resource).await;
    }
    last
}

/// The scaling activities recorded for one target, newest first.
async fn activities(emulator: &Emulator, target: &Value, case: &str) -> Vec<Value> {
    let (status, body) = emulator
        .call("DescribeScalingActivities", target.clone())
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

/// Stand up the resource a row scales, in the service that OWNS it, and answer the
/// `ResourceId` a scalable target names it by.
async fn given_resource(emulator: &Emulator, row: &ExecutionRow, resource: &str) -> String {
    match row.tracked {
        Tracked::DynamodbRead | Tracked::DynamodbWrite => {
            emulator
                .create_provisioned_table(resource, row.starting, row.starting)
                .await;
            format!("table/{resource}")
        }
        Tracked::EcsCpu => {
            emulator
                .given_ecs_service("tracked", resource, row.starting)
                .await
        }
    }
}

/// The noun a scaling activity's text names a row's capacity by.
fn capacity_noun(tracked: Tracked) -> &'static str {
    match tracked {
        Tracked::DynamodbRead => "read capacity units",
        Tracked::DynamodbWrite => "write capacity units",
        Tracked::EcsCpu => "desired count",
    }
}

#[tokio::test]
async fn a_breach_moves_the_capacity_the_target_value_asks_for() {
    for row in EXECUTION_CATALOG {
        let case = row.case;
        let emulator = Emulator::empty();
        let resource = "tracked";
        let resource_id = given_resource(&emulator, row, resource).await;
        let target = target_of(row, &resource_id);

        let mut registration = target.clone();
        registration["MinCapacity"] = json!(row.min);
        registration["MaxCapacity"] = json!(row.max);
        let (status, body) = emulator.call("RegisterScalableTarget", registration).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected RegisterScalableTarget to answer 200, got {status} {body:?}"
        );
        put_policy(&emulator, row, &target, "tracker").await;

        // The policy on its own moves nothing: a target-tracking policy is driven by its
        // alarms.
        let before = capacity_of(&emulator, row, resource).await;
        assert_eq!(
            before, row.starting,
            "case {case:?}: expected putting the policy to move no capacity, got {before}"
        );

        seed_load(&emulator, row, resource);
        let alarm_name = await_alarm(&emulator, row.direction.alarm_kind(), case).await;

        let moved = await_capacity(&emulator, row, resource, row.capacity).await;
        assert_eq!(
            moved, row.capacity,
            "case {case:?}: expected the capacity to reach {}, got {moved}",
            row.capacity
        );

        // The movement is reported as one scaling activity, naming the capacity it set and
        // the alarm and policy that caused it.
        let listed = activities(&emulator, &target, case).await;
        assert_eq!(
            listed.len(),
            1,
            "case {case:?}: expected exactly one scaling activity, got {listed:?}"
        );
        let activity = &listed[0];
        let expected_description = format!(
            "Setting {} to {}.",
            capacity_noun(row.tracked),
            row.capacity
        );
        assert_eq!(
            activity["Description"],
            json!(expected_description),
            "case {case:?}: expected Description {expected_description:?}, got {activity:?}"
        );
        let expected_cause =
            format!("monitor alarm {alarm_name} in state ALARM triggered policy tracker");
        assert_eq!(
            activity["Cause"],
            json!(expected_cause),
            "case {case:?}: expected Cause {expected_cause:?}, got {activity:?}"
        );
    }
}

#[tokio::test]
async fn a_suspended_scale_out_is_dropped_and_the_next_transition_moves_the_capacity() {
    // The first catalogue row, driven on two identical tables at once: one SUSPENDED subject
    // and one unsuspended control. The control completing its scale-out under the same load is
    // the barrier the subject is judged at — exactly what a client watching both would wait
    // for.
    let row = &EXECUTION_CATALOG[0];
    let case = "scale out suspended";
    let emulator = Emulator::empty();
    let subject = "subject";
    let control = "control";
    for table in [subject, control] {
        emulator
            .create_provisioned_table(table, row.starting, row.starting)
            .await;
    }
    let subject_target = target_of(row, &format!("table/{subject}"));
    let control_target = target_of(row, &format!("table/{control}"));

    let mut suspended = subject_target.clone();
    suspended["MinCapacity"] = json!(row.min);
    suspended["MaxCapacity"] = json!(row.max);
    suspended["SuspendedState"] = json!({
        "DynamicScalingInSuspended": false,
        "DynamicScalingOutSuspended": true,
        "ScheduledScalingSuspended": false,
    });
    let (status, body) = emulator.call("RegisterScalableTarget", suspended).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the suspended registration to answer 200, got {status} {body:?}"
    );
    let mut running = control_target.clone();
    running["MinCapacity"] = json!(row.min);
    running["MaxCapacity"] = json!(row.max);
    let (status, body) = emulator.call("RegisterScalableTarget", running).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the control registration to answer 200, got {status} {body:?}"
    );
    put_policy(&emulator, row, &subject_target, "subject-tracker").await;
    put_policy(&emulator, row, &control_target, "control-tracker").await;

    seed_load(&emulator, row, subject);
    seed_load(&emulator, row, control);

    // The barrier: the control's own scale-out arrives.
    await_alarm(&emulator, row.direction.alarm_kind(), case).await;
    let control_moved = await_capacity(&emulator, row, control, row.capacity).await;
    assert_eq!(
        control_moved, row.capacity,
        "case {case:?}: expected the unsuspended control to reach {}, got {control_moved}",
        row.capacity
    );
    let control_activities = activities(&emulator, &control_target, case).await;
    assert_eq!(
        control_activities.len(),
        1,
        "case {case:?}: expected the control to record one activity, got {control_activities:?}"
    );

    // The suspended subject: its own scale-out alarm is in ALARM, it keeps the same alarm
    // kinds the control has, and it has moved nothing and recorded nothing.
    let subject_alarms: Vec<Value> = emulator
        .target_tracking_alarms()
        .await
        .into_iter()
        .filter(|alarm| {
            alarm["AlarmName"]
                .as_str()
                .is_some_and(|name| name.contains(subject))
        })
        .collect();
    let control_alarms: Vec<Value> = emulator
        .target_tracking_alarms()
        .await
        .into_iter()
        .filter(|alarm| {
            alarm["AlarmName"]
                .as_str()
                .is_some_and(|name| name.contains(control))
        })
        .collect();
    assert_eq!(
        alarm_kinds(&subject_alarms),
        alarm_kinds(&control_alarms),
        "case {case:?}: expected the suspended subject to keep the alarm kinds the control \
         has, got {subject_alarms:?}"
    );
    let subject_high = subject_alarms
        .iter()
        .find(|alarm| alarm_kind(alarm) == row.direction.alarm_kind())
        .unwrap_or_else(|| panic!("case {case:?}: expected the subject's scale-out alarm"));
    assert_eq!(
        subject_high["StateValue"],
        json!("ALARM"),
        "case {case:?}: expected the subject's own scale-out alarm to be in ALARM, got \
         {subject_high:?}"
    );
    let withheld = capacity_of(&emulator, row, subject).await;
    assert_eq!(
        withheld, row.starting,
        "case {case:?}: expected the suspended subject to stay at {}, got {withheld}",
        row.starting
    );
    assert!(
        activities(&emulator, &subject_target, case).await.is_empty(),
        "case {case:?}: expected the suspended subject to record no scaling activity, got {:?}",
        activities(&emulator, &subject_target, case).await
    );
    let mut including_not_scaled = subject_target.clone();
    including_not_scaled["IncludeNotScaledActivities"] = json!(true);
    let listed = activities(&emulator, &including_not_scaled, case).await;
    assert!(
        listed.is_empty(),
        "case {case:?}: expected no activity in the IncludeNotScaledActivities view either, \
         got {listed:?}"
    );

    // Lifting the suspension is not an invocation of anything: the subject's own scale-out
    // alarm is left standing in the ALARM state it already held, so no action is raised and no
    // capacity moves for the whole watch.
    let mut resume = subject_target.clone();
    resume["SuspendedState"] = json!({
        "DynamicScalingInSuspended": false,
        "DynamicScalingOutSuspended": false,
        "ScheduledScalingSuspended": false,
    });
    let (status, body) = emulator.call("RegisterScalableTarget", resume).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the resuming registration to answer 200, got {status} {body:?}"
    );
    let held_alarm = subject_high["AlarmName"].as_str().unwrap_or_default();
    let readings = readings_while(&emulator, row, subject, RESUME_WATCH).await;
    assert_eq!(
        readings,
        vec![row.starting],
        "case {case:?}: expected resuming to replay no withheld movement, so a capacity still \
         at {}, got {readings:?} (alarms {:?})",
        row.starting,
        alarm_states(&emulator).await
    );
    assert!(
        activities(&emulator, &subject_target, case).await.is_empty(),
        "case {case:?}: expected the resume to record no scaling activity, got {:?}",
        activities(&emulator, &subject_target, case).await
    );
    assert_eq!(
        alarm_state_of(&emulator, held_alarm, case).await,
        "ALARM",
        "case {case:?}: expected the subject's scale-out alarm to have stood in ALARM across \
         the resume"
    );

    // The next TRANSITION of that alarm is the next invocation, and it moves the capacity the
    // load asks for: the alarm leaves ALARM and breaches again, reporting the same datapoints
    // its evaluation graded.
    force_transition(&emulator, held_alarm, row.measured, case).await;
    let delivered = await_capacity(&emulator, row, subject, row.capacity).await;
    assert_eq!(
        delivered, row.capacity,
        "case {case:?}: expected the transition after the resume to move the subject to {}, got \
         {delivered} (alarms {:?}, activities {:?})",
        row.capacity,
        alarm_states(&emulator).await,
        activities(&emulator, &subject_target, case).await,
    );
    let listed = activities(&emulator, &subject_target, case).await;
    assert_eq!(
        listed.len(),
        1,
        "case {case:?}: expected the delivery to be one scaling activity, got {listed:?}"
    );
    let activity = &listed[0];
    let expected_description = format!(
        "Setting {} to {}.",
        capacity_noun(row.tracked),
        row.capacity
    );
    assert_eq!(
        activity["Description"],
        json!(expected_description),
        "case {case:?}: expected Description {expected_description:?}, got {activity:?}"
    );
    let expected_cause = format!(
        "monitor alarm {} in state ALARM triggered policy subject-tracker",
        subject_high["AlarmName"].as_str().unwrap_or_default()
    );
    assert_eq!(
        activity["Cause"],
        json!(expected_cause),
        "case {case:?}: expected Cause {expected_cause:?}, got {activity:?}"
    );
    let status_code = activity["StatusCode"].as_str().unwrap_or_default();
    assert!(
        status_code == "Successful" || status_code == "InProgress",
        "case {case:?}: expected the delivered activity to be a performed movement, got \
         {activity:?}"
    );
}

/// How long a resumed target is WATCHED for a movement that must never arrive.
///
/// Generous: the scaling clock wakes up several times a second, so this covers many passes
/// over the breach the suspension withheld, and nothing in the emulator sleeps for it.
const RESUME_WATCH: Duration = Duration::from_secs(6);

/// Read one row's capacity for the whole of `watch`, answering every DISTINCT capacity it was
/// reported at in the order they were read.
///
/// The loop is what a leg expecting NO movement fails on: a movement arriving on any of the
/// clock's wake-ups inside the watch is one of the readings.
async fn readings_while(
    emulator: &Emulator,
    row: &ExecutionRow,
    resource: &str,
    watch: Duration,
) -> Vec<i64> {
    let deadline = Instant::now() + watch;
    let mut readings: Vec<i64> = Vec::new();
    loop {
        let capacity = capacity_of(emulator, row, resource).await;
        if readings.last() != Some(&capacity) {
            readings.push(capacity);
        }
        if Instant::now() >= deadline {
            return readings;
        }
        tokio::time::sleep(CLOCK_POLL).await;
    }
}

/// The `StateValue` CloudWatch reports for one alarm.
async fn alarm_state_of(emulator: &Emulator, alarm_name: &str, case: &str) -> String {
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

/// Drive one alarm into `ALARM` AFRESH: out to `OK` and back in, reporting `measured` as the
/// datapoint the evaluation graded.
///
/// What invokes a policy is the alarm CHANGING state, so a client that wants another action out
/// of an alarm already standing in `ALARM` has to move it out and back — which is what this
/// does, with `SetAlarmState` ("temporarily sets the state of an alarm for testing purposes").
async fn force_transition(emulator: &Emulator, alarm_name: &str, measured: f64, case: &str) {
    force_state(emulator, alarm_name, "OK", None, case).await;
    force_state(emulator, alarm_name, "ALARM", Some(measured), case).await;
}

/// One `SetAlarmState` call, carrying the graded datapoints for a state that reports a breach.
async fn force_state(
    emulator: &Emulator,
    alarm_name: &str,
    state_value: &str,
    measured: Option<f64>,
    case: &str,
) {
    let mut request = json!({
        "AlarmName": alarm_name,
        "StateValue": state_value,
        "StateReason": "driven by the test suite",
    });
    if let Some(measured) = measured {
        // "The reason that this alarm is set to this specific state, in JSON format"
        // (`SetAlarmStateInput$StateReasonData`): the datapoints the evaluation graded, which
        // is the load a target-tracking control loop answers.
        request["StateReasonData"] = json!(json!({"recentDatapoints": [measured]}).to_string());
    }
    let (status, body) = emulator.call_cloudwatch("SetAlarmState", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected SetAlarmState {state_value} on {alarm_name:?} to answer 200, \
         got {status} {body:?}"
    );
}

#[tokio::test]
async fn the_alarms_that_watch_the_provisioned_capacity_move_nothing() {
    // The pair a consumed-units policy mints on the resource's own provisioned capacity
    // reports that the utilisation thresholds were computed from a capacity the resource no
    // longer has; it states no target for the tracked metric, so a breach of it is no
    // control-loop input and moves no capacity.
    let case = "a provisioned-capacity alarm in ALARM";
    let row = &EXECUTION_CATALOG[0];
    let emulator = Emulator::empty();
    let resource = "tracked";
    emulator
        .create_provisioned_table(resource, row.starting, row.starting)
        .await;
    let target = target_of(row, &format!("table/{resource}"));
    let mut registration = target.clone();
    registration["MinCapacity"] = json!(row.min);
    registration["MaxCapacity"] = json!(row.max);
    let (status, body) = emulator.call("RegisterScalableTarget", registration).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected RegisterScalableTarget to answer 200, got {status} {body:?}"
    );
    put_policy(&emulator, row, &target, "tracker").await;

    let alarms = emulator.target_tracking_alarms().await;
    let capacity_alarm = alarms
        .iter()
        .find(|alarm| alarm_kind(alarm) == "ProvisionedCapacityHigh")
        .unwrap_or_else(|| panic!("case {case:?}: expected a ProvisionedCapacityHigh alarm"));
    let alarm_name = capacity_alarm["AlarmName"].as_str().unwrap_or_default();
    emulator.set_alarm_state(alarm_name, "ALARM").await;

    // Long enough for several scaling-clock wake-ups: nothing is owed, so nothing moves.
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    let held = capacity_of(&emulator, row, resource).await;
    assert_eq!(
        held, row.starting,
        "case {case:?}: expected the capacity to stay at {}, got {held}",
        row.starting
    );
    let listed = activities(&emulator, &target, case).await;
    assert!(
        listed.is_empty(),
        "case {case:?}: expected no scaling activity, got {listed:?}"
    );
}

/// How long a row of [`a_managed_alarm_is_graded_with_no_cloudwatch_request_at_all`] keeps
/// looking for the capacity its load asks for.
///
/// That row steps NO clock by hand: the alarm the policy minted is graded by CloudWatch's own
/// clock and the breach is performed by this service's, so the wait spans both. Generous, and a
/// bound on a condition rather than a measurement — each clock wakes up several times a second,
/// and nothing in the emulator sleeps for either.
const QUIET_CLOUDWATCH_WAIT: Duration = Duration::from_secs(60);

/// The rows of [`a_managed_alarm_is_graded_with_no_cloudwatch_request_at_all`].
///
/// They differ along what the rule generalises over: which service owns the scaled resource and
/// so publishes the series, which half of a two-part provisioned throughput is tracked, whether
/// the tracked metric counts units consumed over the period or already is the quantity the
/// target names, and the target value the control loop divides by. Every row scales OUT, which
/// is the direction a load the owning service published drives.
const QUIET_CLOUDWATCH_CATALOG: &[ExecutionRow] = &[
    // 300 read units consumed a minute at a 50% target is 300 / (0.5 * 60) = 10 units, and
    // 300 is past the scale-out threshold of 0.5 * 60 * 5 = 150.
    ExecutionRow {
        case: "a DynamoDB read-capacity policy under published read load",
        tracked: Tracked::DynamodbRead,
        starting: 5,
        min: 1,
        max: 20,
        target_value: 50.0,
        measured: 300.0,
        direction: Direction::Out,
        capacity: 10,
    },
    // The other half of the same throughput, at another target: 180 write units a minute at a
    // 30% target is 180 / (0.3 * 60) = 10 units, past the threshold of 0.3 * 60 * 5 = 90.
    ExecutionRow {
        case: "a DynamoDB write-capacity policy under published write load",
        tracked: Tracked::DynamodbWrite,
        starting: 5,
        min: 1,
        max: 20,
        target_value: 30.0,
        measured: 180.0,
        direction: Direction::Out,
        capacity: 10,
    },
    // A metric that already IS the quantity the target names: 4 tasks averaging 90% CPU
    // against a 60% target need ceil(4 * 90 / 60) = 6 tasks.
    ExecutionRow {
        case: "an ECS CPU policy under published CPU load",
        tracked: Tracked::EcsCpu,
        starting: 4,
        min: 1,
        max: 20,
        target_value: 60.0,
        measured: 90.0,
        direction: Direction::Out,
        capacity: 6,
    },
];

#[tokio::test]
async fn a_managed_alarm_is_graded_with_no_cloudwatch_request_at_all() {
    // The alarms a target-tracking policy owns are not created by a CloudWatch request, and the
    // series they watch is published by the service that owns the scaled resource rather than
    // by a client: the whole path is in-process. So a client that provisions a resource, puts a
    // policy on it and then drives load through the OWNING service never calls CloudWatch —
    // which is exactly what this row does. Nothing below asks CloudWatch anything: the capacity
    // and the activity are read where a client reads them, in the owning service and in this
    // one.
    for row in QUIET_CLOUDWATCH_CATALOG {
        let case = row.case;
        let emulator = Emulator::empty();
        let resource = "tracked";
        let resource_id = given_resource(&emulator, row, resource).await;
        let target = target_of(row, &resource_id);

        let mut registration = target.clone();
        registration["MinCapacity"] = json!(row.min);
        registration["MaxCapacity"] = json!(row.max);
        let (status, body) = emulator.call("RegisterScalableTarget", registration).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected RegisterScalableTarget to answer 200, got {status} {body:?}"
        );
        put_policy(&emulator, row, &target, "tracker").await;

        // The load, as the service that owns the resource publishes it.
        seed_load(&emulator, row, resource);

        let moved =
            await_capacity_within(&emulator, row, resource, row.capacity, QUIET_CLOUDWATCH_WAIT)
                .await;
        assert_eq!(
            moved, row.capacity,
            "case {case:?}: expected the published load to move the capacity to {} with no \
             CloudWatch request made at all, got {moved} (activities {:?})",
            row.capacity,
            activities(&emulator, &target, case).await,
        );

        // And the movement is explained: one activity, naming the capacity it set and the
        // policy's own scale-out alarm that caused it.
        let listed = activities(&emulator, &target, case).await;
        assert_eq!(
            listed.len(),
            1,
            "case {case:?}: expected exactly one scaling activity, got {listed:?}"
        );
        let activity = &listed[0];
        let expected_description = format!(
            "Setting {} to {}.",
            capacity_noun(row.tracked),
            row.capacity
        );
        assert_eq!(
            activity["Description"],
            json!(expected_description),
            "case {case:?}: expected Description {expected_description:?}, got {activity:?}"
        );
        let cause = activity["Cause"].as_str().unwrap_or_default();
        assert!(
            cause.starts_with("monitor alarm TargetTracking-")
                && cause.contains(Direction::Out.alarm_kind())
                && cause.ends_with(" in state ALARM triggered policy tracker"),
            "case {case:?}: expected the Cause to name the policy's own scale-out alarm, got \
             {cause:?}"
        );
    }
}

/// One graded RANGE to pin: the values the tracked series took in the windows the scale-out
/// alarm decided on, and the capacity the breach of that range must answer with.
struct GradedRangeRow {
    /// The resource, the registered window, the target value and the capacity expected, as
    /// every row of this suite states them. Its `measured` is the SMALLEST of the graded values
    /// below, which is what the windows OUTSIDE the alarm's evaluation range are seeded with,
    /// so nothing older than the range can decide the answer.
    row: ExecutionRow,
    /// The values the series took in the windows the alarm grades, OLDEST first: the newest of
    /// them lands in the newest closed window.
    graded: &'static [f64],
}

/// The rows of [`a_breach_answers_the_peak_of_the_range_its_alarm_graded`].
///
/// They differ along what the rule generalises over: where in the graded range the peak sits
/// (an older window, the newest one, or every window alike), whether the tracked metric counts
/// units consumed over the period or already is the quantity the target names, and whether the
/// capacity the peak asks for falls inside the registered window or past its ceiling.
const GRADED_RANGE_CATALOG: &[GradedRangeRow] = &[
    // A SATURATED table: the window the breach began in drained the burst allowance a
    // provisioned table keeps, and the window after it reports only what one provisioned unit
    // can serve. The peak asks for 300 / (0.4 * 60) = 12.5 units, taken up and clamped to the
    // registered ceiling of 10; the newest window alone would have asked for 3.
    GradedRangeRow {
        row: ExecutionRow {
            case: "a consumed-units peak in an older graded window, past the ceiling",
            tracked: Tracked::DynamodbRead,
            starting: 1,
            min: 1,
            max: 10,
            target_value: 40.0,
            measured: 60.0,
            direction: Direction::Out,
            capacity: 10,
        },
        graded: &[300.0, 60.0],
    },
    // The peak in the NEWEST window instead — a load still rising: 120 / (0.4 * 60) = 5 units.
    GradedRangeRow {
        row: ExecutionRow {
            case: "a consumed-units peak in the newest graded window",
            tracked: Tracked::DynamodbRead,
            starting: 1,
            min: 1,
            max: 20,
            target_value: 40.0,
            measured: 60.0,
            direction: Direction::Out,
            capacity: 5,
        },
        graded: &[60.0, 120.0],
    },
    // A flat breach, where the peak IS the newest window: 72 / (0.4 * 60) = 3 units.
    GradedRangeRow {
        row: ExecutionRow {
            case: "a flat consumed-units breach",
            tracked: Tracked::DynamodbRead,
            starting: 1,
            min: 1,
            max: 20,
            target_value: 40.0,
            measured: 72.0,
            direction: Direction::Out,
            capacity: 3,
        },
        graded: &[72.0, 72.0],
    },
    // A metric that already IS the quantity the target names, graded over three periods: the
    // peak of 150% against a 60% target asks for 4 * 150 / 60 = 10 tasks, where the newest
    // window alone would have asked for 5.
    GradedRangeRow {
        row: ExecutionRow {
            case: "a percentage peak in an older graded window",
            tracked: Tracked::EcsCpu,
            starting: 4,
            min: 1,
            max: 20,
            target_value: 60.0,
            measured: 75.0,
            direction: Direction::Out,
            capacity: 10,
        },
        graded: &[150.0, 150.0, 75.0],
    },
];

/// Seed the series `range` tracks so the windows its scale-out alarm grades take
/// `range.graded`, newest last, and every older window takes the smallest of them.
fn seed_graded_range(emulator: &Emulator, range: &GradedRangeRow, resource: &str) {
    let (namespace, metric, dimensions) = tracked_series_of(&range.row, resource);
    let floor = range
        .graded
        .iter()
        .copied()
        .reduce(f64::min)
        .unwrap_or(range.row.measured);
    for index in 1..=SEEDED_WINDOWS {
        // Window 1 is the newest CLOSED one and `graded` is oldest first, so the newest graded
        // value lands there and the oldest in the oldest window of the range.
        let value = usize::try_from(index)
            .ok()
            .and_then(|from_newest| range.graded.len().checked_sub(from_newest))
            .map_or(floor, |at| range.graded[at]);
        emulator.seed_metric_data(
            namespace,
            metric,
            &dimensions,
            graded_window_stamp(60.0, index),
            &[value],
        );
    }
}

#[tokio::test]
async fn a_breach_answers_the_peak_of_the_range_its_alarm_graded() {
    // An alarm fires because EVERY datapoint of its evaluation range breached, so that whole
    // range is the load the policy is answering: the capacity it moves to is the one at which
    // the LARGEST of those values would have sat at the target, not the one the newest value
    // alone asks for.
    for range in GRADED_RANGE_CATALOG {
        let row = &range.row;
        let case = row.case;
        let emulator = Emulator::empty();
        let resource = "tracked";
        let resource_id = given_resource(&emulator, row, resource).await;
        let target = target_of(row, &resource_id);

        let mut registration = target.clone();
        registration["MinCapacity"] = json!(row.min);
        registration["MaxCapacity"] = json!(row.max);
        let (status, body) = emulator.call("RegisterScalableTarget", registration).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected RegisterScalableTarget to answer 200, got {status} {body:?}"
        );
        put_policy(&emulator, row, &target, "tracker").await;

        seed_graded_range(&emulator, range, resource);
        await_alarm(&emulator, Direction::Out.alarm_kind(), case).await;

        let moved = await_capacity(&emulator, row, resource, row.capacity).await;
        assert_eq!(
            moved, row.capacity,
            "case {case:?}: expected the peak of {:?} to move the capacity to {}, got {moved} \
             (activities {:?})",
            range.graded,
            row.capacity,
            activities(&emulator, &target, case).await,
        );
        let listed = activities(&emulator, &target, case).await;
        let expected_description = format!(
            "Setting {} to {}.",
            capacity_noun(row.tracked),
            row.capacity
        );
        assert_eq!(
            listed.first().map(|activity| activity["Description"].clone()),
            Some(json!(expected_description)),
            "case {case:?}: expected the newest activity to read {expected_description:?}, got \
             {listed:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// A metric sitting AT the target asks for no movement at all
// ---------------------------------------------------------------------------
//
// The capacity a target-tracking policy asks for is the one at which the tracked metric would
// sit at the target value — "Application Auto Scaling […] scales the capacity to keep the metric
// at, or close to, the specified target value" — so the controller is proportional and comes to
// REST: a metric that already reads the target at the capacity the resource holds asks for that
// same capacity, which is no movement and no scaling activity. The alarms say the same thing
// first: the pair a policy mints is a `GreaterThanThreshold` on the target utilisation and a
// `LessThanThreshold` on the buffered one, and a metric at the target is on neither side of
// them, so nothing is even triggered.
//
// What that forbids is a controller with no proportional answer: one that treats any reading at
// or above the target as a breach and adds capacity again on every evaluation walks the capacity
// up until the registered `MaxCapacity` absorbs it, and then reports the customer's own safety
// limit as where the metric settled. So every row here is asserted to hold its capacity over a
// watch window, to record nothing, and to rest somewhere other than that bound.

/// How long a resting row is WATCHED: long enough for the alarm clock and the scaling clock to
/// wake several times, so a controller that acts once per evaluation is caught acting. Nothing
/// in the emulator sleeps for it.
const REST_WATCH: Duration = Duration::from_secs(5);

/// The metric values that ask for no movement, as rows of [`ExecutionRow`]: `measured` is the
/// value the tracked series takes in every window its alarms grade, and `capacity` is the
/// capacity the resource holds throughout — the one the row starts at.
///
/// The rows differ along what the rule generalises over: which service owns the resource,
/// whether the tracked metric counts consumed units or is already the quantity the target names,
/// the target value, whether the metric reads exactly the target or just under it, and where the
/// resting capacity sits in the registered window (at its floor, in the middle, one unit under
/// its ceiling). Neither alarm of the pair is breaching on any of them.
const RESTING_CATALOG: &[ExecutionRow] = &[
    // The shape of a closed loop that has converged: 8 tasks each averaging the 50% target.
    ExecutionRow {
        case: "a percentage metric at the target",
        tracked: Tracked::EcsCpu,
        starting: 8,
        min: 1,
        max: 20,
        target_value: 50.0,
        measured: 50.0,
        direction: Direction::Out,
        capacity: 8,
    },
    // Just under the target, and still above the buffered target the scale-in alarm watches (a
    // tenth under, 45%): neither direction is triggered, and the proportional answer
    // (8 * 49 / 50 = 7.84, taken up) is the capacity already held.
    ExecutionRow {
        case: "a percentage metric just under the target",
        tracked: Tracked::EcsCpu,
        starting: 8,
        min: 1,
        max: 20,
        target_value: 50.0,
        measured: 49.0,
        direction: Direction::Out,
        capacity: 8,
    },
    // The same reading with ONE task of room left under the ceiling, which is where a
    // controller that scales out on every evaluation would end up.
    ExecutionRow {
        case: "a percentage metric at the target one task under the ceiling",
        tracked: Tracked::EcsCpu,
        starting: 8,
        min: 1,
        max: 9,
        target_value: 50.0,
        measured: 50.0,
        direction: Direction::Out,
        capacity: 8,
    },
    // A single task at a higher target: the resting capacity is the window's floor.
    ExecutionRow {
        case: "a percentage metric at a 70% target on one task",
        tracked: Tracked::EcsCpu,
        starting: 1,
        min: 1,
        max: 20,
        target_value: 70.0,
        measured: 70.0,
        direction: Direction::Out,
        capacity: 1,
    },
    // A metric that COUNTS consumed units instead: 300 units a minute is exactly 50% of the 10
    // provisioned units over the 60-second period, so 300 / (0.5 * 60) is the 10 units held.
    ExecutionRow {
        case: "a consumed-units metric at the target",
        tracked: Tracked::DynamodbRead,
        starting: 10,
        min: 1,
        max: 50,
        target_value: 50.0,
        measured: 300.0,
        direction: Direction::Out,
        capacity: 10,
    },
    // The other half of the same provisioned throughput, at another target: 144 units a minute
    // is 40% of 6 provisioned units, and 144 / (0.4 * 60) is those 6 units.
    ExecutionRow {
        case: "a consumed-units write metric at a 40% target",
        tracked: Tracked::DynamodbWrite,
        starting: 6,
        min: 1,
        max: 50,
        target_value: 40.0,
        measured: 144.0,
        direction: Direction::Out,
        capacity: 6,
    },
];

/// Stand a resting row up: the resource, the scalable target, the policy and the load it reads.
async fn given_resting_row(emulator: &Emulator, row: &ExecutionRow, resource: &str) -> Value {
    let case = row.case;
    let resource_id = given_resource(emulator, row, resource).await;
    let target = target_of(row, &resource_id);
    let mut registration = target.clone();
    registration["MinCapacity"] = json!(row.min);
    registration["MaxCapacity"] = json!(row.max);
    let (status, body) = emulator.call("RegisterScalableTarget", registration).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected RegisterScalableTarget to answer 200, got {status} {body:?}"
    );
    put_policy(emulator, row, &target, "tracker").await;
    seed_load(emulator, row, resource);
    target
}

#[tokio::test]
async fn a_metric_at_the_target_moves_no_capacity_and_records_nothing() {
    for row in RESTING_CATALOG {
        let case = row.case;
        let emulator = Emulator::empty();
        let resource = "tracked";
        let target = given_resting_row(&emulator, row, resource).await;

        // The capacity and the log are both WATCHED rather than looked at once: a controller
        // that acts per evaluation acts inside this window, and reading the log and the owning
        // service is also what keeps the alarm clock and the scaling clock running.
        let deadline = Instant::now() + REST_WATCH;
        loop {
            let held = capacity_of(&emulator, row, resource).await;
            assert_eq!(
                held, row.capacity,
                "case {case:?}: expected a metric reading {} against a target of {} to leave the \
                 capacity at {}, got {held} (activities {:?})",
                row.measured,
                row.target_value,
                row.capacity,
                activities(&emulator, &target, case).await,
            );
            let mut with_not_scaled = target.clone();
            with_not_scaled["IncludeNotScaledActivities"] = json!(true);
            let listed = activities(&emulator, &with_not_scaled, case).await;
            assert!(
                listed.is_empty(),
                "case {case:?}: expected a metric at the target to record no scaling activity, \
                 got {listed:?}"
            );
            if Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(CLOCK_POLL).await;
        }

        // The resting capacity is not the bound the customer set as a safety limit: a run-away
        // controller ends there, a converged one ends where the metric asked.
        assert_ne!(
            row.capacity, row.max,
            "case {case:?}: expected the resting capacity to be inside the registered window, \
             not its MaxCapacity {}",
            row.max
        );

        // And NEITHER alarm of the pair on the tracked metric is in `ALARM`: a metric at the
        // target is on neither side of the thresholds the target value decides.
        let states = alarm_states(&emulator).await;
        for direction in [Direction::Out, Direction::In] {
            let kind = direction.alarm_kind();
            let breaching = states
                .iter()
                .any(|(held, state)| held == kind && state == "ALARM");
            assert!(
                !breaching,
                "case {case:?}: expected no {kind} alarm to be in ALARM for a metric reading {} \
                 against a target of {}, got {states:?}",
                row.measured, row.target_value
            );
        }
    }
}

/// The status a movement the owning service has taken the capacity on reaches.
const SUCCESSFUL: &str = "Successful";

/// A metric PAST the target, and the capacity its proportional answer asks for.
///
/// The rows differ in how far past the target the reading is — a single point over it, double
/// it, and six times it — which is what says the answer is proportional to the reading rather
/// than a step towards a bound. The last row's answer is past the registered ceiling, where the
/// clamp is what the capacity lands on because the policy really asked for more.
const PROPORTIONAL_CATALOG: &[ExecutionRow] = &[
    // 8 tasks one point over a 50% target: 8 * 51 / 50 = 8.16, taken up to 9 — one task, not
    // the twelve that separate 8 from the ceiling.
    ExecutionRow {
        case: "a reading one point over the target",
        tracked: Tracked::EcsCpu,
        starting: 8,
        min: 1,
        max: 20,
        target_value: 50.0,
        measured: 51.0,
        direction: Direction::Out,
        capacity: 9,
    },
    // Double the target asks for double the capacity: 8 * 100 / 50 = 16, still under the
    // ceiling.
    ExecutionRow {
        case: "a reading at double the target",
        tracked: Tracked::EcsCpu,
        starting: 8,
        min: 1,
        max: 20,
        target_value: 50.0,
        measured: 100.0,
        direction: Direction::Out,
        capacity: 16,
    },
    // Six times the target asks for 48 tasks, which the registered window holds at its
    // ceiling: a movement that overshoots a bound is still performed, at the bound.
    ExecutionRow {
        case: "a reading the ceiling holds",
        tracked: Tracked::EcsCpu,
        starting: 8,
        min: 1,
        max: 20,
        target_value: 50.0,
        measured: 300.0,
        direction: Direction::Out,
        capacity: 20,
    },
];

#[tokio::test]
async fn a_reading_past_the_target_moves_once_to_the_capacity_it_asks_for() {
    for row in PROPORTIONAL_CATALOG {
        let case = row.case;
        let emulator = Emulator::empty();
        let resource = "tracked";
        let target = given_resting_row(&emulator, row, resource).await;
        await_alarm(&emulator, row.direction.alarm_kind(), case).await;

        let moved = await_capacity(&emulator, row, resource, row.capacity).await;
        assert_eq!(
            moved, row.capacity,
            "case {case:?}: expected a reading of {} against a target of {} to move the capacity \
             to {}, got {moved} (activities {:?})",
            row.measured,
            row.target_value,
            row.capacity,
            activities(&emulator, &target, case).await,
        );

        // ONE movement, however long the alarm goes on reporting the same breach: an alarm
        // executes its actions when it CHANGES state, so the capacity the answer asked for is
        // reached once rather than added to on every evaluation.
        let deadline = Instant::now() + REST_WATCH;
        loop {
            let listed = activities(&emulator, &target, case).await;
            assert_eq!(
                listed.len(),
                1,
                "case {case:?}: expected the one movement the breach asked for, got {listed:?}"
            );
            let held = capacity_of(&emulator, row, resource).await;
            assert_eq!(
                held, row.capacity,
                "case {case:?}: expected the capacity to stay at {} while the same breach went \
                 on being reported, got {held}",
                row.capacity
            );
            if Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(CLOCK_POLL).await;
        }

        // And that movement settles: the service that owns the resource holds the capacity it
        // set, so the activity reaches its terminal status with an `EndTime`.
        let deadline = Instant::now() + CLOCK_WAIT;
        let mut newest = activities(&emulator, &target, case).await;
        while newest
            .first()
            .is_some_and(|activity| activity["StatusCode"] != json!(SUCCESSFUL))
            && Instant::now() < deadline
        {
            tokio::time::sleep(CLOCK_POLL).await;
            newest = activities(&emulator, &target, case).await;
        }
        let activity = newest
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected the movement's activity"));
        assert_eq!(
            activity["StatusCode"],
            json!(SUCCESSFUL),
            "case {case:?}: expected the movement to reach {SUCCESSFUL}, got {activity:?}"
        );
        assert!(
            activity["EndTime"].as_f64().is_some(),
            "case {case:?}: expected a settled movement to carry an EndTime, got {activity:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// A measurement is answered at the capacity it was taken at
// ---------------------------------------------------------------------------
//
// A measurement of a resource measures the capacity that resource was serving the load with
// while it was taken, so a proportional control loop — whose answer is computed from the
// reading AND the capacity under it — has to take both of one instant. Answering a reading
// from a capacity the resource has since been moved to reads a load the resource never
// carried: the same reading then asks for a larger capacity every time it is read, and a loop
// doing that walks the capacity up to whatever bound stops it instead of coming to rest at
// what the reading asked for.
//
// Which reading an invocation answers is the alarm's own: "An explanation for the alarm state,
// in JSON format" (`MetricAlarm$StateReasonData`) records the evaluation that PUT the alarm in
// the state it reports, so an alarm standing in `ALARM` goes on naming the datapoints its last
// state change graded, and every invocation that state raises answers that one reading. The
// rows below drive exactly that: the reading is graded while the registered window WITHHOLDS
// the movement it asks for — "Application Auto Scaling will not scale capacity to values that
// are outside of the minimum and maximum range", so a reading asking past a bound the target
// already sits at is the not-scaled decision `NotScaledReason$Code` names and the alarm goes on
// breaching — and the window is then re-registered both to admit that capacity and to move the
// resource to a different one. What the delivered decision asks for is the capacity the reading
// asked for all along: the part the registration has already provided is not asked for twice,
// and the part it has not is still delivered in full.
//
// Every row tracks a CUSTOMISED metric specification — "the metric and target value for a
// predefined or customized metric" is what a target-tracking configuration carries, and a
// customised one "describes a CloudWatch metric of your choosing" — over a customer-namespace
// series the rows PUBLISH themselves. So the load each row reads is the load it published and
// nothing else: a service-authored series (`AWS/ECS` `CPUUtilization`) is also written by the
// service that owns the resource, whose own datapoints would land in the same windows.

/// The series every row of this suite tracks and publishes: a customer namespace, so it is one
/// a client could publish itself and one nothing else writes.
const ANSWERED_NAMESPACE: &str = "Emulator/AnsweredReadings";
/// The metric inside it. See [`ANSWERED_NAMESPACE`].
const ANSWERED_METRIC: &str = "Load";
/// The statistic its alarms fold each window by, which the specification names.
const ANSWERED_STATISTIC: &str = "Average";

/// One reading answered after a movement of its own target: what the reading asks for at the
/// capacity it was taken at, the windows that withhold and then deliver the decision, and where
/// the delivered decision leaves the resource.
struct AnsweredRow {
    /// The resource, the target value, the reading and the capacity that reading asks for AT
    /// `starting` — the capacity it was taken at. Its `min`/`max` are the window the decision is
    /// DELIVERED under; the one that withholds it is [`AnsweredRow::withheld_window`].
    row: ExecutionRow,
    /// The window registered FIRST, which leaves the resource at the capacity it already holds
    /// and so withholds the movement the reading asks for.
    withheld_window: (i64, i64),
    /// The `NotScaledReason$Code` the withheld decision is reported under: the bound the
    /// reading asked past, which the target already sits at.
    withheld_code: &'static str,
    /// The capacity the second registration moves the resource to as it admits the asked-for
    /// capacity, or `None` for a row where that registration moves nothing.
    moved_to: Option<i64>,
    /// The capacity the delivered decision leaves the resource at: the reading's own answer
    /// where the second registration has not already provided it, and the capacity that
    /// registration provided where it has.
    settles_on: i64,
    /// Whether the row tracks the PREDEFINED metric of its dimension rather than a customised
    /// series of its own.
    ///
    /// One row does, for the metric shape only a predefined specification has: a series that
    /// counts the capacity units CONSUMED over the alarm's period measures the load in absolute
    /// units, so the capacity it asks for is the same whatever capacity was serving it — which
    /// is the arm of the rule where the capacity a reading was taken at does not come into the
    /// answer at all.
    predefined: bool,
}

/// The `NotScaledReason$Code` of a reading asking PAST the ceiling the target sits at.
const ALREADY_AT_MAX: &str = "AlreadyAtMaxCapacity";
/// The mirror of it, for a reading asking below the floor. See [`ALREADY_AT_MAX`].
const ALREADY_AT_MIN: &str = "AlreadyAtMinCapacity";

/// The rows differ along what the rule generalises over: whether a movement intervened between
/// the reading and the invocation that answers it, which direction that movement and the
/// reading's own answer are in, whether the reading asks for more than the movement provided or
/// no more, the magnitude of both, which service owns the scaled resource, and whether the
/// tracked series is relative to the capacity serving it or counts the load in absolute units.
const ANSWERED_CATALOG: &[AnsweredRow] = &[
    // A reading of 75 at 4 tasks against a target of 50 asks for 4 * 75 / 50 = 6 tasks. The
    // floor raised to 8 has already provided more than that, so the delivered decision moves
    // nothing — where answering the same reading from 8 tasks would ask for 12 and go on
    // climbing.
    AnsweredRow {
        row: ExecutionRow {
            case: "a reading the raised floor has already provided",
            tracked: Tracked::EcsCpu,
            starting: 4,
            min: 8,
            max: 20,
            target_value: 50.0,
            measured: 75.0,
            direction: Direction::Out,
            capacity: 6,
        },
        withheld_window: (1, 4),
        withheld_code: ALREADY_AT_MAX,
        moved_to: Some(8),
        settles_on: 8,
        predefined: false,
    },
    // The same movement under a reading that asks for MORE than it provided: 4 * 150 / 50 = 12
    // tasks, which is still what the decision delivers — not the 8 * 150 / 50 = 24 that
    // answering it from the capacity the floor provided would ask for, which this window holds
    // at its ceiling of 20.
    AnsweredRow {
        row: ExecutionRow {
            case: "a reading that asks for more than the raised floor provided",
            tracked: Tracked::EcsCpu,
            starting: 4,
            min: 8,
            max: 20,
            target_value: 50.0,
            measured: 150.0,
            direction: Direction::Out,
            capacity: 12,
        },
        withheld_window: (1, 4),
        withheld_code: ALREADY_AT_MAX,
        moved_to: Some(8),
        settles_on: 12,
        predefined: false,
    },
    // The arm of the rule where the capacity the reading was taken at does not come into the
    // answer: a DynamoDB table's `DynamoDBReadCapacityUtilization` counts the units CONSUMED
    // over the alarm's period, so the capacity it asks for — 300 / (0.5 * 60) = 10 units — is
    // the same whatever capacity was serving that load, and the floor raised to 6 changes
    // nothing about it.
    AnsweredRow {
        row: ExecutionRow {
            case: "a consumed-units reading, measured in absolute units",
            tracked: Tracked::DynamodbRead,
            starting: 2,
            min: 6,
            max: 50,
            target_value: 50.0,
            measured: 300.0,
            direction: Direction::Out,
            capacity: 10,
        },
        withheld_window: (1, 2),
        withheld_code: ALREADY_AT_MAX,
        moved_to: Some(6),
        settles_on: 10,
        predefined: true,
    },
    // The other direction: a reading of 20 at 8 tasks is below the scale-in alarm's threshold
    // (a tenth under the target, 45) and asks for 8 * 20 / 50 = 3.2, taken up to 4. The ceiling
    // lowered to 6 has delivered part of that scale in, and the decision still asks for the 4
    // tasks the reading asked for — not the 6 * 20 / 50 = 2.4, taken up to 3, that answering it
    // from 6 would ask for.
    AnsweredRow {
        row: ExecutionRow {
            case: "a scale-in reading the lowered ceiling has part-provided",
            tracked: Tracked::EcsCpu,
            starting: 8,
            min: 1,
            max: 6,
            target_value: 50.0,
            measured: 20.0,
            direction: Direction::In,
            capacity: 4,
        },
        withheld_window: (8, 20),
        withheld_code: ALREADY_AT_MIN,
        moved_to: Some(6),
        settles_on: 4,
        predefined: false,
    },
    // The control: the same reading as the first row, delivered under a window that moves
    // NOTHING, where the capacity it was taken at is the capacity the resource still holds.
    AnsweredRow {
        row: ExecutionRow {
            case: "a reading nothing has moved the capacity since",
            tracked: Tracked::EcsCpu,
            starting: 4,
            min: 1,
            max: 20,
            target_value: 50.0,
            measured: 75.0,
            direction: Direction::Out,
            capacity: 6,
        },
        withheld_window: (1, 4),
        withheld_code: ALREADY_AT_MAX,
        moved_to: None,
        settles_on: 6,
        predefined: false,
    },
];

/// Register `target` again with the window `min`..`max`: the members the request leaves out are
/// the ones the registered target keeps.
async fn register_window(emulator: &Emulator, target: &Value, (min, max): (i64, i64), case: &str) {
    let mut request = target.clone();
    request["MinCapacity"] = json!(min);
    request["MaxCapacity"] = json!(max);
    let (status, body) = emulator.call("RegisterScalableTarget", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected RegisterScalableTarget {min}..{max} to answer 200, \
         got {status} {body:?}"
    );
}

/// The `NotScaledReason$Code` values the activities of one target report, newest first.
async fn not_scaled_codes(emulator: &Emulator, target: &Value, case: &str) -> Vec<String> {
    let mut request = target.clone();
    request["IncludeNotScaledActivities"] = json!(true);
    activities(emulator, &request, case)
        .await
        .iter()
        .filter_map(|activity| activity["NotScaledReasons"].as_array())
        .flatten()
        .filter_map(|reason| reason["Code"].as_str().map(str::to_string))
        .collect()
}

/// The capacity of a row's resource for the whole of `within`, answered as it was last read —
/// returning as soon as it LEAVES `expected`, which is what a case expecting it to hold fails
/// on.
async fn watched_capacity(
    emulator: &Emulator,
    row: &ExecutionRow,
    resource: &str,
    expected: i64,
    within: Duration,
) -> i64 {
    let deadline = Instant::now() + within;
    loop {
        let last = capacity_of(emulator, row, resource).await;
        if last != expected || Instant::now() >= deadline {
            return last;
        }
        tokio::time::sleep(CLOCK_POLL).await;
    }
}

/// Publish a row's reading into every window its alarms grade AND into the window the clock is
/// still in, the way a client publishes it.
///
/// The extra window is what makes a case that spans a period boundary mid-flight read the same
/// breach throughout: the window that was open when the series was published is the newest
/// CLOSED one once the boundary is crossed, so it carries the reading too — exactly as the
/// series of a client publishing continuously does.
async fn publish_answered_load(emulator: &Emulator, row: &ExecutionRow, resource: &str) {
    let data: Vec<Value> = (0..=SEEDED_WINDOWS)
        .map(|index| {
            json!({
                "MetricName": ANSWERED_METRIC,
                "Dimensions": [{"Name": "Resource", "Value": resource}],
                "Timestamp": graded_window_stamp(60.0, index),
                "Value": row.measured,
            })
        })
        .collect();
    let (status, body) = emulator
        .call_cloudwatch(
            "PutMetricData",
            json!({"Namespace": ANSWERED_NAMESPACE, "MetricData": data}),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {:?}: expected PutMetricData to answer 200, got {status} {body:?}",
        row.case
    );
}

/// Put the target-tracking policy a row describes over the series it publishes, with both
/// cooldowns at zero so no row waits for a previous activity.
async fn put_answered_policy(
    emulator: &Emulator,
    row: &ExecutionRow,
    target: &Value,
    resource: &str,
) {
    let mut request = target.clone();
    request["PolicyName"] = json!("tracker");
    request["PolicyType"] = json!("TargetTrackingScaling");
    request["TargetTrackingScalingPolicyConfiguration"] = json!({
        "TargetValue": row.target_value,
        "ScaleOutCooldown": 0,
        "ScaleInCooldown": 0,
        "CustomizedMetricSpecification": {
            "Namespace": ANSWERED_NAMESPACE,
            "MetricName": ANSWERED_METRIC,
            "Dimensions": [{"Name": "Resource", "Value": resource}],
            "Statistic": ANSWERED_STATISTIC,
        },
    });
    let (status, body) = emulator.call("PutScalingPolicy", request).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected PutScalingPolicy to answer 200, got {status} {body:?}",
        row.case
    );
}

/// Seed the PREDEFINED series a row tracks in every window its alarms grade and in the window
/// the clock is still in, the way the service that owns the resource writes it.
///
/// Seeded rather than published because `PutMetricData` refuses an `AWS/` namespace, which is
/// where a predefined metric lives ([`crate::emulator::Emulator::seed_metric_data`]). One
/// datapoint per window, because a consumed-units series is SUMMED over its period and a second
/// datapoint in one window would be a second reading.
fn seed_predefined_load(emulator: &Emulator, row: &ExecutionRow, resource: &str) {
    let (namespace, metric, dimensions) = tracked_series_of(row, resource);
    for index in 0..=SEEDED_WINDOWS {
        emulator.seed_metric_data(
            namespace,
            metric,
            &dimensions,
            graded_window_stamp(60.0, index),
            &[row.measured],
        );
    }
}

/// The activities of one target once one of them carries `description`, or once the deadline is
/// up — so a case whose movement is never recorded fails on what it last read.
async fn awaited_activity(emulator: &Emulator, target: &Value, description: &str, case: &str) -> Vec<Value> {
    let deadline = Instant::now() + CLOCK_WAIT;
    loop {
        let listed = activities(emulator, target, case).await;
        let recorded = listed
            .iter()
            .any(|activity| activity["Description"] == json!(description));
        if recorded || Instant::now() >= deadline {
            return listed;
        }
        tokio::time::sleep(CLOCK_POLL).await;
    }
}

#[tokio::test]
async fn a_withheld_reading_is_answered_at_the_capacity_it_was_measured_at() {
    for answered in ANSWERED_CATALOG {
        let row = &answered.row;
        let case = row.case;
        let emulator = Emulator::empty();
        let resource = "tracked";
        let resource_id = given_resource(&emulator, row, resource).await;
        let target = target_of(row, &resource_id);

        // Registered with a window the resource already sits at the bound of, so the movement
        // the reading asks for is WITHHELD when the alarm grades it: the capacity it asks for is
        // past a bound the target is already at, and the registered window may not be left.
        register_window(&emulator, &target, answered.withheld_window, case).await;
        if answered.predefined {
            put_policy(&emulator, row, &target, "tracker").await;
            seed_predefined_load(&emulator, row, resource);
        } else {
            put_answered_policy(&emulator, row, &target, resource).await;
            publish_answered_load(&emulator, row, resource).await;
        }
        await_alarm(&emulator, row.direction.alarm_kind(), case).await;
        let withheld = watched_capacity(&emulator, row, resource, row.starting, REST_WATCH).await;
        assert_eq!(
            withheld, row.starting,
            "case {case:?}: expected the registered bound to leave the capacity at {}, \
             got {withheld} (activities {:?})",
            row.starting,
            activities(&emulator, &target, case).await,
        );
        let codes = not_scaled_codes(&emulator, &target, case).await;
        assert!(
            codes.iter().any(|code| code == answered.withheld_code),
            "case {case:?}: expected the withheld decision to be reported as {}, got {codes:?}",
            answered.withheld_code
        );

        // The window is then re-registered to admit the capacity the reading asks for, which for
        // every row but the control also moves the resource to a capacity of its own. That
        // movement is read back from the LEDGER rather than from the resource, because the
        // withheld decision is delivered as soon as the bound admits it — so the capacity the
        // registration left behind is not a reading the resource is guaranteed to still hold.
        register_window(&emulator, &target, (row.min, row.max), case).await;
        if let Some(moved_to) = answered.moved_to {
            let enforced = format!("Setting {} to {moved_to}.", capacity_noun(row.tracked));
            let listed = awaited_activity(&emulator, &target, &enforced, case).await;
            assert!(
                listed
                    .iter()
                    .any(|activity| activity["Description"] == json!(enforced)),
                "case {case:?}: expected the re-registered window to move the capacity to \
                 {moved_to}, got {listed:?}"
            );
        }

        // The withheld decision is then delivered, and it answers the reading the alarm graded
        // at the capacity that reading was taken at.
        let delivered = await_capacity(&emulator, row, resource, answered.settles_on).await;
        let mut with_not_scaled = target.clone();
        with_not_scaled["IncludeNotScaledActivities"] = json!(true);
        assert_eq!(
            delivered, answered.settles_on,
            "case {case:?}: expected a reading of {} taken at {} to leave the capacity at {}, \
             got {delivered} (alarms {:?}, activities {:?})",
            row.measured,
            row.starting,
            answered.settles_on,
            alarm_states(&emulator).await,
            activities(&emulator, &with_not_scaled, case).await,
        );

        // And it comes to REST there: the same reading goes on being the one the alarm reports,
        // so a loop that answered it again would be caught moving the capacity inside this
        // window.
        let held =
            watched_capacity(&emulator, row, resource, answered.settles_on, REST_WATCH).await;
        assert_eq!(
            held, answered.settles_on,
            "case {case:?}: expected the capacity to stay at {} while the same reading went on \
             being reported, got {held} (activities {:?})",
            answered.settles_on,
            activities(&emulator, &target, case).await,
        );
    }
}

// ---------------------------------------------------------------------------
// A CLOSED loop converges on the capacity the target value asks for, and stops
// ---------------------------------------------------------------------------
//
// The whole control loop over a series that RESPONDS to the capacity, which is what a client
// sizing a resource with target tracking has: the series each row publishes is the load it offers
// divided by the capacity serving it, so once the policy has moved the capacity to the fixed
// point of `current * measured / TargetValue` the series reads the target value itself.
//
// From there the loop is at REST, and it stays at rest for as long as the metric is held there:
// the metric is on neither side of the thresholds the pair of alarms watches, so nothing new is
// triggered, and the breach the policy already answered goes on reporting the reading the
// evaluation that raised it graded — a reading taken at the capacity the resource held BEFORE
// that movement, which asks for exactly the capacity the movement set. So the invocations a
// standing `ALARM` goes on raising ask for nothing, and the capacity the client reads is the
// fixed point. `MaxCapacity` is a bound and not a destination: a loop that answered its own
// earlier reading against the capacity that reading had already bought would climb to that bound
// on every invocation and report the client's own safety limit as where the metric settled, which
// is why each row asserts the capacity it rests at is strictly INSIDE the window it registered.
//
// Each row is its own test, so the rows wait for their clocks side by side, and each watches for
// longer than the cadence at which a standing alarm raises its actions again — the watch has to
// cover an invocation beyond the one that moved the capacity for the rest to mean anything.

/// How long a converged row is WATCHED, with its loop kept closed throughout.
///
/// Longer than the span an alarm that HOLDS `ALARM` raises the actions its state names again in,
/// so the watch covers at least one invocation of the policy after the one that moved the
/// capacity. Nothing in the emulator sleeps for it: the watch is this test re-reading the
/// resource and publishing what the capacity it reads produces.
const CONVERGED_WATCH: Duration = Duration::from_secs(70);

/// How often that watch reads the capacity and publishes the reading it produces.
const CONVERGED_POLL: Duration = Duration::from_secs(1);

/// One closed loop to pin: the load it offers, and where that load comes to rest.
struct ConvergenceRow {
    /// The resource, the window it is registered with, the target value, the direction the first
    /// breach drives, the reading the series takes at the capacity it starts from
    /// (`offered_load / starting`) and the capacity the loop converges on.
    row: ExecutionRow,
    /// The load the published series divides by the capacity serving it — the quantity a closed
    /// loop holds constant while the capacity under it moves.
    offered_load: f64,
}

/// The rows differ along what the rule generalises over: the direction the loop converges from
/// (a scale out and a scale in), the load offered, the target value, the capacity the resource
/// starts at, and where the fixed point sits in the registered window.
const CONVERGENCE_CATALOG: &[ConvergenceRow] = &[
    // The shape a client sizing an ECS service has: a load of 400 against a 50% target rests at
    // 400 / 50 = 8 tasks, reached from 2 (where the series reads 200). A loop that re-answered
    // that 200 would ask for 32 and be held at the ceiling of 20.
    ConvergenceRow {
        row: ExecutionRow {
            case: "a load of 400 converging on a 50% target",
            tracked: Tracked::EcsCpu,
            starting: 2,
            min: 1,
            max: 20,
            target_value: 50.0,
            measured: 200.0,
            direction: Direction::Out,
            capacity: 8,
        },
        offered_load: 400.0,
    },
    // Another load and another target, from a single task: 240 against 60% rests at 4 tasks.
    ConvergenceRow {
        row: ExecutionRow {
            case: "a load of 240 converging on a 60% target",
            tracked: Tracked::EcsCpu,
            starting: 1,
            min: 1,
            max: 10,
            target_value: 60.0,
            measured: 240.0,
            direction: Direction::Out,
            capacity: 4,
        },
        offered_load: 240.0,
    },
    // Converging DOWNWARD: a load of 100 on 20 tasks reads 5%, under the buffered target the
    // scale-in alarm watches, and rests at 100 / 50 = 2 tasks. A loop that re-answered that 5%
    // from the two tasks it bought would ask for one and sit on the floor.
    ConvergenceRow {
        row: ExecutionRow {
            case: "a load of 100 converging down onto a 50% target",
            tracked: Tracked::EcsCpu,
            starting: 20,
            min: 1,
            max: 40,
            target_value: 50.0,
            measured: 5.0,
            direction: Direction::In,
            capacity: 2,
        },
        offered_load: 100.0,
    },
];

/// The reading a load of `offered` produces at `capacity` units serving it.
fn reading_at(offered: f64, capacity: i64) -> f64 {
    offered / f64::from(i32::try_from(capacity.max(1)).unwrap_or(i32::MAX))
}

/// Publish ONE datapoint of the tracked series, stamped at the instant of the call, the way a
/// client publishing what it measures right now publishes it.
async fn publish_reading(emulator: &Emulator, resource: &str, value: f64, case: &str) {
    let (status, body) = emulator
        .call_cloudwatch(
            "PutMetricData",
            json!({
                "Namespace": ANSWERED_NAMESPACE,
                "MetricData": [{
                    "MetricName": ANSWERED_METRIC,
                    "Dimensions": [{"Name": "Resource", "Value": resource}],
                    "Value": value,
                }],
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected PutMetricData to answer 200, got {status} {body:?}"
    );
}

/// Drive one closed loop: converge, then hold the metric at the target and watch.
async fn converges_and_rests(converging: &ConvergenceRow) {
    let row = &converging.row;
    let case = row.case;
    let emulator = Emulator::empty();
    let resource = "tracked";
    let resource_id = given_resource(&emulator, row, resource).await;
    let target = target_of(row, &resource_id);
    register_window(&emulator, &target, (row.min, row.max), case).await;
    put_answered_policy(&emulator, row, &target, resource).await;

    // The row's own arithmetic, stated as the test reads it: the load it offers reads the target
    // value exactly at the capacity it converges on, and that capacity is inside the window it
    // registered rather than at either bound.
    let at_rest = reading_at(converging.offered_load, row.capacity);
    assert!(
        (at_rest - row.target_value).abs() < 1e-9,
        "case {case:?}: expected a load of {} at {} units to read the target value {}, got \
         {at_rest}",
        converging.offered_load,
        row.capacity,
        row.target_value
    );
    assert!(
        row.capacity > row.min && row.capacity < row.max,
        "case {case:?}: expected the fixed point {} to be inside the registered window {}..{}",
        row.capacity,
        row.min,
        row.max
    );

    // The load as it reads at the capacity the resource starts from, published into every window
    // the policy's alarms grade: the breach that starts the loop.
    publish_answered_load(&emulator, row, resource).await;
    await_alarm(&emulator, row.direction.alarm_kind(), case).await;
    let converged = await_capacity(&emulator, row, resource, row.capacity).await;
    assert_eq!(
        converged, row.capacity,
        "case {case:?}: expected a load of {} against a target of {} to converge on {}, got \
         {converged} (activities {:?})",
        converging.offered_load,
        row.target_value,
        row.capacity,
        activities(&emulator, &target, case).await,
    );

    // And it RESTS there with the loop kept closed: every pass reads the capacity the resource
    // holds and publishes what that capacity makes of the offered load — the target value itself
    // — so a loop that went on answering the reading it has already answered is caught moving
    // the capacity inside this watch.
    let deadline = Instant::now() + CONVERGED_WATCH;
    loop {
        let held = capacity_of(&emulator, row, resource).await;
        publish_reading(
            &emulator,
            resource,
            reading_at(converging.offered_load, held),
            case,
        )
        .await;
        assert_eq!(
            held, row.capacity,
            "case {case:?}: expected the capacity to hold at {} while the metric it produces was \
             held at the target value {}, got {held} (alarms {:?}, activities {:?})",
            row.capacity,
            row.target_value,
            alarm_states(&emulator).await,
            activities(&emulator, &target, case).await,
        );
        if Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(CONVERGED_POLL).await;
    }
}

#[tokio::test]
async fn a_load_of_400_converges_on_eight_tasks_and_stops() {
    converges_and_rests(&CONVERGENCE_CATALOG[0]).await;
}

#[tokio::test]
async fn a_load_of_240_converges_on_four_tasks_and_stops() {
    converges_and_rests(&CONVERGENCE_CATALOG[1]).await;
}

#[tokio::test]
async fn a_load_of_100_converges_down_onto_two_tasks_and_stops() {
    converges_and_rests(&CONVERGENCE_CATALOG[2]).await;
}
