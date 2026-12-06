// SPDX-License-Identifier: CC0-1.0

//! WHICH READING a target-tracking policy's control loop answers: the metric it tracks as
//! measured for the action being performed.
//!
//! RULE: a target-tracking policy states a target value for a METRIC — "Application Auto Scaling
//! […] scales the capacity to keep the metric at, or close to, the specified target value" — so
//! the capacity one action of it asks for is computed from that metric as measured FOR THAT
//! ACTION, and clamped into the `MinCapacity`/`MaxCapacity` the target carries at that instant.
//! What the alarm contributes is that the metric is past the target and which direction that is:
//! its "explanation for the alarm state, in JSON format" (`MetricAlarm$StateReasonData`) is the
//! record of the evaluation that PUT it in the state it reports, so an alarm standing in `ALARM`
//! goes on naming the datapoints of its last state CHANGE. A loop deciding every action over that
//! one record goes on asking for the capacity it has already provided, however far the load has
//! moved since — which leaves a resource under exactly the load the policy exists to absorb stuck
//! at the first correction, short of the capacity the metric is asking for and of the registered
//! ceiling the load is past.
//!
//! Each row drives that difference through the front door a client uses. The load the row's
//! series reads is graded into the breach, and the movement it asks for is WITHHELD by the
//! registered window: "Application Auto Scaling will not scale capacity to values that are
//! outside of the minimum and maximum range", so a reading asking past a `MaxCapacity` the target
//! already sits at is the not-scaled decision `NotScaledReason$Code` names — the alarm goes on
//! breaching and the decision is still owed. While it is withheld the series is published into
//! again, to a HIGHER load; registering the window that admits the movement then delivers it, and
//! the capacity it moves to is the one the load reads NOW rather than the one the record the alarm
//! still carries asked for.
//!
//! The rows span what the rule generalises over: whether the policy tracks a PREDEFINED metric or
//! a customised one, whether that metric COUNTS the capacity units consumed over the alarm's
//! period or already is the quantity the target names, which service owns the scaled resource,
//! the target value, and whether the capacity the fresh reading asks for lies inside the
//! registered window or past its ceiling — where the clamp is what the movement lands on, because
//! the policy really asked for more. Every row's two readings ask for different capacities, so a
//! loop answering the stale record is caught by the capacity it delivers.
//!
//! The rows tracking a percentage track a CUSTOMISED series in a customer namespace — "the metric
//! and target value for a predefined or customized metric" is what a target-tracking
//! configuration carries, and a customised one "describes a CloudWatch metric of your choosing" —
//! so the load each of them reads is the load the row published and nothing else: the service
//! that owns an ECS service writes its own `AWS/ECS` `CPUUtilization` datapoints into the same
//! windows.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::emulator::{alarm_kind, alarm_triggered_cause, Emulator};

/// How long a poll that waits for a clock keeps looking, and how long it sleeps between looks.
///
/// Generous: the alarm clock, the scaling clock and the owning service's own delivery each wake
/// on a clock of their own and nothing in the emulator sleeps for them, so a row fails on a
/// capacity that never moved rather than on a host that was busy.
const CLOCK_WAIT: Duration = Duration::from_secs(30);
/// See [`CLOCK_WAIT`].
const CLOCK_POLL: Duration = Duration::from_millis(100);

/// How long a row watches a WITHHELD movement to make sure it is not performed.
///
/// Several wake-ups of both clocks wide, so a window that leaked a movement is caught.
const WITHHELD_WATCH: Duration = Duration::from_secs(2);

/// The `NotScaledReason$Code` a reading asking PAST the ceiling the target sits at is reported
/// under.
const ALREADY_AT_MAX: &str = "AlreadyAtMaxCapacity";

/// How many closed period windows a row seeds its series into.
///
/// The scale-out alarm of a tracked metric is evaluated over two or three periods, so seeding
/// this many covers every one of them with room to spare. The window the clock is IN is seeded
/// too: it carries no graded value yet, but it is the window that CLOSES if the clock crosses a
/// boundary while the row runs, and [`raise_newest_windows`] raises a window from the one
/// observation each of them holds.
const SEEDED_WINDOWS: i64 = 6;

/// How many of the newest closed windows a row RAISES to its second load.
///
/// Two, so the raise reaches the newest window the policy's own decision grades whether or not
/// the clock crosses a period boundary between the invocation and the raise: the range that
/// decision is folded over ends at the boundary of the period the invocation was raised in, which
/// a crossing leaves one window behind the newest closed one.
const RAISED_WINDOWS: i64 = 2;

/// How wide one period of every series here is, in seconds: the resolution the predefined-metric
/// table publishes for the consumed-capacity metrics, and the one CloudWatch's own standard
/// period gives a customised series.
const PERIOD_SECS: f64 = 60.0;

/// The kind of alarm a scale-out is driven by, as the name Application Auto Scaling mints carries
/// it.
const ALARM_HIGH: &str = "AlarmHigh";

/// The policy name every row puts.
const POLICY_NAME: &str = "tracker";

/// The ECS cluster, and the name of the resource, every row scales.
const RESOURCE: &str = "tracked";

/// The customer namespace the percentage rows publish their own series into, and the metric and
/// dimension inside it: a series nothing but the row writes.
const CUSTOM_NAMESPACE: &str = "Emulator/FreshReading";
/// See [`CUSTOM_NAMESPACE`].
const CUSTOM_METRIC: &str = "Load";
/// See [`CUSTOM_NAMESPACE`].
const CUSTOM_DIMENSION: &str = "Resource";
/// The statistic the customised specification folds each window by.
const CUSTOM_STATISTIC: &str = "Average";

/// Which metric a row's policy tracks, which is what decides the shape of its arithmetic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tracked {
    /// A DynamoDB table's provisioned READ throughput, tracked through the predefined metric for
    /// that dimension, which counts the units consumed over the alarm's period.
    DynamodbRead,
    /// The WRITE half of the same throughput.
    DynamodbWrite,
    /// An ECS service's task count, tracked through a CUSTOMISED percentage series that already
    /// is the quantity the target names.
    EcsCustomLoad,
}

impl Tracked {
    /// The series this metric names: its namespace, its metric name, the statistic each window is
    /// folded by and the dimensions that identify the resource.
    fn series(self) -> (&'static str, &'static str, Statistic, Vec<(&'static str, &'static str)>) {
        match self {
            Self::DynamodbRead => (
                "AWS/DynamoDB",
                "ConsumedReadCapacityUnits",
                Statistic::Sum,
                vec![("TableName", RESOURCE)],
            ),
            Self::DynamodbWrite => (
                "AWS/DynamoDB",
                "ConsumedWriteCapacityUnits",
                Statistic::Sum,
                vec![("TableName", RESOURCE)],
            ),
            Self::EcsCustomLoad => (
                CUSTOM_NAMESPACE,
                CUSTOM_METRIC,
                Statistic::Average,
                vec![(CUSTOM_DIMENSION, RESOURCE)],
            ),
        }
    }

    /// The metric specification a row's policy carries: the predefined metric type for the
    /// dimension, or the customised series the row publishes itself.
    fn specification(self) -> Value {
        match self {
            Self::DynamodbRead => {
                json!({"PredefinedMetricSpecification":
                       {"PredefinedMetricType": "DynamoDBReadCapacityUtilization"}})
            }
            Self::DynamodbWrite => {
                json!({"PredefinedMetricSpecification":
                       {"PredefinedMetricType": "DynamoDBWriteCapacityUtilization"}})
            }
            Self::EcsCustomLoad => json!({"CustomizedMetricSpecification": {
                "Namespace": CUSTOM_NAMESPACE,
                "MetricName": CUSTOM_METRIC,
                "Statistic": CUSTOM_STATISTIC,
                "Dimensions": [{"Name": CUSTOM_DIMENSION, "Value": RESOURCE}],
            }}),
        }
    }

    /// The `ServiceNamespace` the target is registered in.
    fn service_namespace(self) -> &'static str {
        match self {
            Self::DynamodbRead | Self::DynamodbWrite => "dynamodb",
            Self::EcsCustomLoad => "ecs",
        }
    }

    /// The `ScalableDimension` the policy scales.
    fn scalable_dimension(self) -> &'static str {
        match self {
            Self::DynamodbRead => "dynamodb:table:ReadCapacityUnits",
            Self::DynamodbWrite => "dynamodb:table:WriteCapacityUnits",
            Self::EcsCustomLoad => "ecs:service:DesiredCount",
        }
    }

    /// The noun a scaling activity's text names this capacity by.
    fn capacity_noun(self) -> &'static str {
        match self {
            Self::DynamodbRead => "read capacity units",
            Self::DynamodbWrite => "write capacity units",
            Self::EcsCustomLoad => "desired count",
        }
    }
}

/// How one window of a series is folded into the value an alarm grades.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Statistic {
    /// The total of the observations in the window, which is what a metric counting consumed
    /// capacity units over the period is read by.
    Sum,
    /// Their mean, which is what the percentage rows' specification names.
    Average,
}

impl Statistic {
    /// What has to be published into a window already holding ONE observation of `held` so that
    /// the window's own statistic reads `wanted`.
    ///
    /// The row raises the load its series reads by publishing into it, the way the service that
    /// owns the resource publishes a busier minute, so the arithmetic of the fold is stated here
    /// rather than assumed: a total takes the difference, and a mean of two observations takes
    /// the value that averages with `held` to `wanted`.
    fn raises(self, held: f64, wanted: f64) -> f64 {
        match self {
            Self::Sum => wanted - held,
            Self::Average => 2.0 * wanted - held,
        }
    }
}

/// One row: the resource and the window it is registered with, the policy's target value, the
/// load its series reads first and the capacity that asks for, and the load it is raised to
/// before the withheld movement is delivered beside the capacity THAT asks for.
#[derive(Debug)]
struct Row {
    case: &'static str,
    tracked: Tracked,
    /// The capacity the resource is created with, which both readings are measured at — the
    /// movement is withheld throughout, so nothing moves it in between. It is also the window
    /// the row is registered with WHILE the movement is withheld, which is what withholds it.
    starting: i64,
    min: i64,
    max: i64,
    target_value: f64,
    /// The value every graded window of the series takes first: the reading the breach is graded
    /// over, and the one the alarm's own record goes on naming.
    first: f64,
    /// The capacity `first` asks for, clamped into the registered window — what a loop answering
    /// the record alone would deliver.
    first_capacity: i64,
    /// What the newest graded window is raised to read while the movement is withheld.
    second: f64,
    /// The capacity `second` asks for, clamped into the registered window.
    second_capacity: i64,
}

/// The rows, spanning the metric specification, the shape of the tracked metric, the owning
/// service, the target value and whether the fresh reading's answer lands inside the registered
/// window or on its ceiling.
const CATALOG: &[Row] = &[
    // The shape a client sizing a provisioned DynamoDB table has, and the one a saturating load
    // drives: a 40% target on one provisioned read unit reads 60 consumed units a minute, which
    // asks for 60 / (0.4 * 60) = 2.5 units, taken up to 3 — and a load of 600 units a minute
    // asks for 25, which the registered ceiling of 10 holds it at.
    Row {
        case: "a read capacity whose fresh reading asks past the registered ceiling",
        tracked: Tracked::DynamodbRead,
        starting: 1,
        min: 1,
        max: 10,
        target_value: 40.0,
        first: 60.0,
        first_capacity: 3,
        second: 600.0,
        second_capacity: 10,
    },
    // The other half of the same provisioned throughput, at another target, with both answers
    // INSIDE the registered window: 300 units a minute against a 50% target asks for
    // 300 / (0.5 * 60) = 10 units, and 540 asks for 18.
    Row {
        case: "a write capacity whose fresh reading asks for more inside the window",
        tracked: Tracked::DynamodbWrite,
        starting: 2,
        min: 1,
        max: 40,
        target_value: 50.0,
        first: 300.0,
        first_capacity: 10,
        second: 540.0,
        second_capacity: 18,
    },
    // A metric that already IS the quantity the target names, so the answer is computed from the
    // capacity the reading was measured at: 2 tasks averaging 200 against a target of 50 ask for
    // 2 * 200 / 50 = 8 tasks, and the same 2 tasks averaging 400 ask for 16.
    Row {
        case: "a percentage metric whose fresh reading asks for more inside the window",
        tracked: Tracked::EcsCustomLoad,
        starting: 2,
        min: 1,
        max: 20,
        target_value: 50.0,
        first: 200.0,
        first_capacity: 8,
        second: 400.0,
        second_capacity: 16,
    },
    // The same shape with the fresh reading asking PAST the ceiling: 4 tasks at 75 against a
    // target of 60 ask for 5 tasks, and at 450 they ask for 30, which the ceiling of 20 holds.
    Row {
        case: "a percentage metric whose fresh reading asks past the registered ceiling",
        tracked: Tracked::EcsCustomLoad,
        starting: 4,
        min: 1,
        max: 20,
        target_value: 60.0,
        first: 75.0,
        first_capacity: 5,
        second: 450.0,
        second_capacity: 20,
    },
];

/// The middle of the `index`-th most recent period window that has already CLOSED.
///
/// A metric is aggregated into periods anchored at multiples of the period and an alarm grades
/// the periods that are complete, so a datapoint meant to decide an alarm now is stamped in a
/// closed window rather than in the one the clock is still in.
fn graded_window_stamp(index: i64) -> f64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    #[allow(clippy::cast_precision_loss)]
    let windows_back = index as f64;
    ((now / PERIOD_SECS).floor() - windows_back) * PERIOD_SECS + PERIOD_SECS / 2.0
}

/// The three identity members of the scalable target a row registers.
fn target_of(row: &Row, resource_id: &str) -> Value {
    json!({
        "ServiceNamespace": row.tracked.service_namespace(),
        "ResourceId": resource_id,
        "ScalableDimension": row.tracked.scalable_dimension(),
    })
}

/// Stand up the resource a row scales, in the service that OWNS it, and answer the `ResourceId`
/// a scalable target names it by.
async fn given_resource(emulator: &Emulator, row: &Row) -> String {
    match row.tracked {
        Tracked::DynamodbRead | Tracked::DynamodbWrite => {
            emulator
                .create_provisioned_table(RESOURCE, row.starting, row.starting)
                .await;
            format!("table/{RESOURCE}")
        }
        Tracked::EcsCustomLoad => {
            emulator
                .given_ecs_service(RESOURCE, RESOURCE, row.starting)
                .await
        }
    }
}

/// Register the row's scalable target with `window` as its `MinCapacity`/`MaxCapacity`, which is
/// what withholds and then delivers the movement its breach asks for.
async fn register(emulator: &Emulator, row: &Row, target: &Value, window: (i64, i64)) {
    let case = row.case;
    let mut request = target.clone();
    request["MinCapacity"] = json!(window.0);
    request["MaxCapacity"] = json!(window.1);
    let (status, body) = emulator.call("RegisterScalableTarget", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected RegisterScalableTarget to answer 200, got {status} {body:?}"
    );
}

/// Put the row's target-tracking policy, with both cooldowns at zero so no row waits for a
/// previous activity to take effect.
async fn put_policy(emulator: &Emulator, row: &Row, target: &Value) {
    let case = row.case;
    let mut request = target.clone();
    request["PolicyName"] = json!(POLICY_NAME);
    request["PolicyType"] = json!("TargetTrackingScaling");
    let mut configuration = json!({
        "TargetValue": row.target_value,
        "ScaleOutCooldown": 0,
        "ScaleInCooldown": 0,
    });
    for (member, value) in row.tracked.specification().as_object().into_iter().flatten() {
        configuration[member] = value.clone();
    }
    request["TargetTrackingScalingPolicyConfiguration"] = configuration;
    let (status, body) = emulator.call("PutScalingPolicy", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected PutScalingPolicy to answer 200, got {status} {body:?}"
    );
}

/// Publish the row's first load into every window its scale-out alarm grades, and into the one
/// the clock is in ([`SEEDED_WINDOWS`]).
fn seed_first_load(emulator: &Emulator, row: &Row) {
    let (namespace, metric, _statistic, dimensions) = row.tracked.series();
    for index in 0..=SEEDED_WINDOWS {
        emulator.seed_metric_data(
            namespace,
            metric,
            &dimensions,
            graded_window_stamp(index),
            &[row.first],
        );
    }
}

/// Publish into the newest closed windows ([`RAISED_WINDOWS`]) what makes the series read the
/// row's second load there — the busier minutes the resource's own load has moved to.
fn raise_newest_windows(emulator: &Emulator, row: &Row) {
    let (namespace, metric, statistic, dimensions) = row.tracked.series();
    for index in 1..=RAISED_WINDOWS {
        emulator.seed_metric_data(
            namespace,
            metric,
            &dimensions,
            graded_window_stamp(index),
            &[statistic.raises(row.first, row.second)],
        );
    }
}

/// Every alarm the policy minted, each as `(kind, StateValue)`.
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

/// Wait for the row's scale-out alarm to be evaluated into `ALARM`, answering its `AlarmName`.
async fn await_alarm_high(emulator: &Emulator, row: &Row) -> String {
    let case = row.case;
    let deadline = Instant::now() + CLOCK_WAIT;
    loop {
        let alarms = emulator.target_tracking_alarms().await;
        let breaching = alarms
            .iter()
            .find(|alarm| alarm_kind(alarm) == ALARM_HIGH && alarm["StateValue"] == json!("ALARM"));
        if let Some(alarm) = breaching {
            return alarm["AlarmName"].as_str().unwrap_or_default().to_string();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the {ALARM_HIGH} alarm to be evaluated into ALARM over a \
             load of {}, got {:?}",
            row.first,
            alarm_states(emulator).await
        );
        tokio::time::sleep(CLOCK_POLL).await;
    }
}

/// The capacity the service that owns the row's resource holds for it right now.
async fn capacity_of(emulator: &Emulator, row: &Row) -> i64 {
    match row.tracked {
        Tracked::DynamodbRead | Tracked::DynamodbWrite => {
            let (status, body) = emulator
                .call_dynamodb("DescribeTable", json!({"TableName": RESOURCE}))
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
        Tracked::EcsCustomLoad => emulator.ecs_desired_count(RESOURCE, RESOURCE).await,
    }
}

/// Wait for that capacity to reach `expected`, answering what it last read.
async fn await_capacity(emulator: &Emulator, row: &Row, expected: i64) -> i64 {
    let deadline = Instant::now() + CLOCK_WAIT;
    let mut last = capacity_of(emulator, row).await;
    while last != expected && Instant::now() < deadline {
        tokio::time::sleep(CLOCK_POLL).await;
        last = capacity_of(emulator, row).await;
    }
    last
}

/// The scaling activities recorded for one target, newest first; `include_not_scaled` adds the\n/// decisions no capacity moved for.
async fn activities(
    emulator: &Emulator,
    target: &Value,
    row: &Row,
    include_not_scaled: bool,
) -> Vec<Value> {
    let case = row.case;
    let mut request = target.clone();
    request["IncludeNotScaledActivities"] = json!(include_not_scaled);
    let (status, body) = emulator.call("DescribeScalingActivities", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeScalingActivities to answer 200, got {status} {body:?}"
    );
    body["ScalingActivities"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The registered window the target reports right now.
async fn registered_window(emulator: &Emulator, target: &Value, row: &Row) -> (i64, i64) {
    let case = row.case;
    let (status, body) = emulator
        .call(
            "DescribeScalableTargets",
            json!({"ServiceNamespace": target["ServiceNamespace"]}),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeScalableTargets to answer 200, got {status} {body:?}"
    );
    let reported = body["ScalableTargets"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|reported| {
            reported["ResourceId"] == target["ResourceId"]
                && reported["ScalableDimension"] == target["ScalableDimension"]
        })
        .unwrap_or_else(|| panic!("case {case:?}: expected the target to be reported"));
    (
        reported["MinCapacity"].as_i64().unwrap_or_default(),
        reported["MaxCapacity"].as_i64().unwrap_or_default(),
    )
}

#[tokio::test]
async fn a_withheld_movement_is_decided_over_the_load_the_metric_reads_now() {
    for row in CATALOG {
        let case = row.case;
        // The row only says something about WHICH reading was answered if the two readings ask
        // for different capacities, and it only withholds the first one if that reading asks
        // past the capacity the resource starts at.
        assert_ne!(
            row.first_capacity, row.second_capacity,
            "case {case:?}: the two loads of a row must ask for different capacities"
        );
        assert!(
            row.first_capacity > row.starting,
            "case {case:?}: the first reading must ask for more than the {} units the resource \
             starts at, it asks for {}",
            row.starting,
            row.first_capacity
        );

        let emulator = Emulator::empty();
        let resource_id = given_resource(&emulator, row).await;
        let target = target_of(row, &resource_id);
        // Registered at the capacity the resource holds, so the movement the load below asks for
        // is one the registered ceiling withholds: the alarm goes on breaching and the decision
        // is still owed.
        register(&emulator, row, &target, (row.starting, row.starting)).await;
        put_policy(&emulator, row, &target).await;

        seed_first_load(&emulator, row);
        let alarm_name = await_alarm_high(&emulator, row).await;

        // Nothing moved while the ceiling withholds it, and the capacity the first reading asked
        // for was never delivered. The decision is reported only to a caller that asks for the
        // activities nothing scaled for, under the reason code the bound is named by.
        let deadline = Instant::now() + WITHHELD_WATCH;
        loop {
            let held = capacity_of(&emulator, row).await;
            assert_eq!(
                held, row.starting,
                "case {case:?}: expected the registered ceiling to leave the capacity at {}, got \
                 {held} (activities {:?})",
                row.starting,
                activities(&emulator, &target, row, true).await
            );
            let scaled = activities(&emulator, &target, row, false).await;
            assert!(
                scaled.is_empty(),
                "case {case:?}: expected a withheld movement to record no scaling activity, got \
                 {scaled:?}"
            );
            if Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(CLOCK_POLL).await;
        }
        let withheld = activities(&emulator, &target, row, true).await;
        let reason = withheld
            .first()
            .map(|activity| activity["NotScaledReasons"][0]["Code"].clone());
        assert_eq!(
            reason,
            Some(json!(ALREADY_AT_MAX)),
            "case {case:?}: expected the withheld decision to be reported as \
             {ALREADY_AT_MAX}, got {withheld:?}"
        );

        // The load the resource is under has moved on while the movement was withheld; the alarm
        // stands in the state its earlier evaluation put it in, so its own record still names
        // the first load.
        raise_newest_windows(&emulator, row);
        register(&emulator, row, &target, (row.min, row.max)).await;

        let moved = await_capacity(&emulator, row, row.second_capacity).await;
        assert_eq!(
            moved, row.second_capacity,
            "case {case:?}: expected the delivered movement to answer the load of {} the series \
             reads now with {} units, got {moved} — the load of {} the alarm's own record still \
             names asks for {} (activities {:?}, alarms {:?})",
            row.second,
            row.second_capacity,
            row.first,
            row.first_capacity,
            activities(&emulator, &target, row, true).await,
            alarm_states(&emulator).await,
        );

        // The movement is reported as one scaling activity, naming the capacity it set and the
        // alarm and policy that caused it.
        let listed = activities(&emulator, &target, row, false).await;
        let newest = listed
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected the movement's activity"));
        let expected_description = format!(
            "Setting {} to {}.",
            row.tracked.capacity_noun(),
            row.second_capacity
        );
        assert_eq!(
            newest["Description"],
            json!(expected_description),
            "case {case:?}: expected the newest activity to read {expected_description:?}, got \
             {newest:?}"
        );
        assert_eq!(
            newest["Cause"],
            json!(alarm_triggered_cause(&alarm_name, POLICY_NAME)),
            "case {case:?}: expected the activity to name the alarm and the policy, got {newest:?}"
        );

        // Dynamic scaling moves the resource's capacity and never the registered bounds — which
        // is what the row whose reading asked PAST the ceiling is clamped by.
        let window = registered_window(&emulator, &target, row).await;
        assert_eq!(
            window,
            (row.min, row.max),
            "case {case:?}: expected the registered window to stay {}..{}, got {window:?}",
            row.min,
            row.max
        );
    }
}
