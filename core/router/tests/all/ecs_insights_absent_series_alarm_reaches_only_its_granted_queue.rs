// SPDX-License-Identifier: CC0-1.0

//! The Container Insights alarm whose series holds NO DATAPOINT AT ALL: it settles into `ALARM`
//! on the emulator's own clock because its missing data is `breaching`, and the notification that
//! transition fires reaches exactly the subscribed queues whose own policy admits the delivery —
//! driven over the whole mounted service set, the one `core/router/src/lib.rs` assembles for the
//! binary.
//!
//! The RULE under test: **a metric alarm whose evaluation window holds no datapoint and whose
//! `TreatMissingData` is `breaching` is decided on the breaching side by its own evaluation — "sets
//! how this alarm is to handle missing data points […] `breaching` — Missing data points are
//! treated as breaching the threshold" (`PutMetricAlarmInput$TreatMissingData`) — whatever
//! namespace that absent series lives in and whichever service owns the records its dimensions
//! name, so `DescribeAlarms` reports `ALARM` with no call forcing it; every transition INTO that
//! state publishes one notification to each `AlarmActions` entry ("the actions to execute when
//! this alarm transitions to the ALARM state from any other state",
//! `PutMetricAlarmInput$AlarmActions`), and Amazon SNS enqueues that notification into each
//! subscribed Amazon SQS queue whose own `Policy` grants `sqs:SendMessage` to the SNS service
//! principal and into NO other — the grant being read when the delivery is MADE, so a queue
//! granted after a withheld transition receives the next one.**
//!
//! # Why this suite, beside the ones already here
//!
//! The sibling router suites pin the ends of this chain over series that DO carry data or over
//! transitions a client forces: an alarm over a Container Insights series Amazon ECS publishes
//! settling on the clock and fanning out to the queue its policy admits
//! (`ecs_container_insights_alarm_fans_out_to_its_granted_queues.rs`), round after forced round of
//! the same fan-out (`alarm_transition_rounds_reach_only_the_granted_queues.rs`), and a
//! `breaching` alarm over an absent series judged against the TARGET TOPIC's own access policy
//! (`cloudwatch_breaching_alarm_fires_through_the_whole_router.rs`). What only this one reaches is
//! the clock-driven transition of an alarm whose series nothing ever publishes into although the
//! service that owns that namespace is mounted and collecting — the alarm is decided by the
//! missing-data treatment rather than by any value — carried through to the DESTINATION QUEUE's
//! own resource policy, with both halves of that decision on one topic at once.
//!
//! The rows differ along what the rule generalises over: why the watched series is empty (a
//! cluster the collection is switched off for, dimensions naming a cluster Amazon ECS holds
//! nothing for at all, and dimensions naming a service a collecting cluster does not hold), which
//! Container Insights metric is watched and at which level it is dimensioned, the statistic its
//! windows would be folded by, the direction and the value of the comparison, and how many periods
//! the look-back covers.
//!
//! Every wait polls the CONDITION rather than a span, with a generous deadline: the deadlines are
//! here so a failure is a failure rather than a hang, and nothing is asserted about how long any
//! step took.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The queue-depth reader and the depth members the sibling suite that drives this same fan-out
// over FORCED rounds already keeps, reached rather than copied.
use crate::alarm_transition_rounds_reach_only_the_granted_queues::depths;
// The whole-emulator router, the CloudWatch and SNS doors this crate already keeps for the alarm
// fan-out, rather than a second copy of each.
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::{cw, router, sns};
// The Amazon ECS door, the queue setup and the two queue readers the sibling Container Insights
// fan-out suite already keeps, reached rather than copied: one implementation of "a queue with no
// policy", "grant Amazon SNS the send" and "look until it arrives".
use crate::ecs_container_insights_alarm_fans_out_to_its_granted_queues::{
    delivered_to, ecs, given_queue, grant_sns_delivery, what_arrived_over_several_looks,
};
// The ONE element reader this test crate keeps for the query-protocol wires.
use crate::query_wire::element;

/// The Region every request below is signed for — the one the queue helpers reached above sign
/// for, so one wiring lives in one Region.
const REGION: &str = "us-west-2";

/// The namespace Amazon ECS publishes its Container Insights metrics in, and the dimensions those
/// metrics carry. Their source is the CloudWatch User Guide's "Amazon ECS Container Insights
/// metrics" table, whose service-level rows are dimensioned by `ClusterName` and `ServiceName` and
/// whose cluster-level rows by `ClusterName` alone.
const NAMESPACE: &str = "ECS/ContainerInsights";
const CLUSTER_DIMENSION: &str = "ClusterName";
const SERVICE_DIMENSION: &str = "ServiceName";

/// The cluster setting that decides whether that namespace is published for a cluster
/// (`ClusterSetting$name`, `Cluster$settings`: "indicates whether CloudWatch Container Insights is
/// on or off for a cluster"), and the two values this suite uses it with.
const CONTAINER_INSIGHTS_SETTING: &str = "containerInsights";
const INSIGHTS_ENABLED: &str = "enabled";
const INSIGHTS_DISABLED: &str = "disabled";

/// The count the scheduler holds every service of this suite at: none, so nothing is ever placed
/// and no row's verdict depends on a container that ran.
const IDLE_COUNT: i64 = 0;

/// The image a row's task definition names and the memory its container reserves. Nothing is ever
/// placed, so neither decides anything here.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";
const CONTAINER_MEMORY: i64 = 128;

/// The period every alarm of this suite is evaluated over, in seconds: the resolution a service
/// publishes its own metrics at ("Setting this to 60 specifies this metric as regular resolution,
/// which CloudWatch stores at 1-minute resolution", `MetricDatum$StorageResolution`).
const ALARM_PERIOD: i32 = 60;

/// The missing-data treatment every row carries, which is the whole subject of this suite:
/// "`breaching` — Missing data points are treated as breaching the threshold"
/// (`PutMetricAlarmInput$TreatMissingData`).
const TREAT_MISSING_BREACHING: &str = "breaching";

/// The alarm type a client polling for a metric alarm asks about
/// (`DescribeAlarmsInput$AlarmTypes`), the state every row waits for, and the state a repair round
/// forces the alarm through first so the move back is a transition. Nothing configures an
/// `OKActions` entry, so that move fires nothing of its own.
const METRIC_ALARM_TYPE: &str = "MetricAlarm";
const ALARM_STATE: &str = "ALARM";
const OK_STATE: &str = "OK";

/// The action a delivery to a subscribed queue performs on that queue — what a queue policy has to
/// grant the SNS service principal for a notification to reach it, and what every assertion about
/// a withheld delivery names.
const SEND_MESSAGE: &str = "sqs:SendMessage";

/// How wide a window a statistics read asks about, in seconds: far enough back to hold every
/// collection the emulator could have made for this suite's clusters, and far enough ahead to hold
/// the period the clock is in.
const READ_BACK_SECS: f64 = 900.0;
const READ_AHEAD_SECS: f64 = 300.0;

/// How often a poll looks again, and how long it keeps looking for a state or a datapoint.
///
/// Generous, and the same span the sibling Container Insights fan-out suite waits a clock-owed
/// settle out for: the transition is owed inside the framework's window for a transition the clock
/// makes due, and this suite runs beside every other test of the workspace. Every poll stops the
/// instant its own condition holds.
const POLL: Duration = Duration::from_millis(100);
const DEADLINE: Duration = Duration::from_secs(240);

/// Why one row's watched series is empty: the records Amazon ECS is given before the alarm is
/// written.
#[derive(Debug, Clone, Copy)]
enum Records {
    /// A cluster the collection is switched OFF for, holding one service kept at no tasks: the
    /// records exist and nothing is published for them.
    CollectionOff,
    /// Nothing at all: the dimensions name a cluster Amazon ECS holds no record of.
    NoCluster,
    /// A cluster the collection is switched ON for, holding a service of another name: that
    /// cluster's own series IS published, and the series the row's dimensions select is still
    /// empty.
    CollectingWithoutThatService,
}

/// One row of the table: why its Container Insights series is empty, which series it is, and how
/// the alarm over it is folded and compared.
#[derive(Debug, Clone, Copy)]
struct Row {
    /// What this row is about, named by every assertion it makes.
    case: &'static str,
    /// The alarm, and the names its topic and its two queues are built from.
    alarm: &'static str,
    /// The records Amazon ECS is given, and the cluster and service they are named for.
    records: Records,
    cluster: &'static str,
    /// The service the records hold, for a row whose records hold one.
    held_service: Option<&'static str>,
    /// The metric the alarm watches and the service its dimensions select, if any: a row with no
    /// service is dimensioned by the cluster alone.
    metric: &'static str,
    watched_service: Option<&'static str>,
    /// The statistic each period would be folded by, the comparison the fold is graded with and
    /// the value it is compared against.
    statistic: &'static str,
    comparison: &'static str,
    threshold: f64,
    /// How many periods the look-back covers.
    evaluation_periods: i32,
    /// A cluster-level metric this row's cluster really publishes, polled for so the row's own
    /// empty series is known to be empty while the collection is running.
    witness_metric: Option<&'static str>,
}

impl Row {
    /// The dimension list the row's watched series is identified by.
    fn dimensions(self) -> Value {
        dimension_list(self.cluster, self.watched_service)
    }
}

/// The dimension list of a Container Insights series: the cluster, and the service beside it for a
/// service-level series.
fn dimension_list(cluster: &str, service: Option<&str>) -> Value {
    match service {
        Some(service) => json!([
            {"Name": CLUSTER_DIMENSION, "Value": cluster},
            {"Name": SERVICE_DIMENSION, "Value": service},
        ]),
        None => json!([{"Name": CLUSTER_DIMENSION, "Value": cluster}]),
    }
}

/// The table: one row per reason the watched series carries nothing.
///
/// The first row is the recorded shape — the running task count of one service of one cluster,
/// watched for a count that has fallen below the one task a client wants.
const ROWS: &[Row] = &[
    Row {
        case: "a service of a cluster the collection is switched off for",
        alarm: "insights-absent-running-tasks",
        records: Records::CollectionOff,
        cluster: "absentoff",
        held_service: Some("idleservice"),
        metric: "RunningTaskCount",
        watched_service: Some("idleservice"),
        statistic: "Maximum",
        comparison: "LessThanThreshold",
        threshold: 1.0,
        evaluation_periods: 1,
        witness_metric: None,
    },
    Row {
        case: "a cluster Amazon ECS holds no record of, over two periods",
        alarm: "insights-absent-cluster-tasks",
        records: Records::NoCluster,
        cluster: "absentcluster",
        held_service: None,
        metric: "TaskCount",
        watched_service: None,
        statistic: "Average",
        comparison: "LessThanOrEqualToThreshold",
        threshold: 0.5,
        evaluation_periods: 2,
        witness_metric: None,
    },
    Row {
        case: "a service a collecting cluster does not hold",
        alarm: "insights-absent-service-cpu",
        records: Records::CollectingWithoutThatService,
        cluster: "absenton",
        held_service: Some("heldservice"),
        metric: "CpuUtilized",
        watched_service: Some("otherservice"),
        statistic: "Minimum",
        comparison: "GreaterThanThreshold",
        threshold: 90.0,
        evaluation_periods: 1,
        // The cluster's own service count: published for a cluster the collection is on for, so
        // the row's own empty series is empty while that collection is running.
        witness_metric: Some("ServiceCount"),
    },
];

/// What one row's fan-out was wired to: the topic the alarm publishes to, the queue whose policy
/// admits the delivery, and the queue whose policy says nothing at all.
struct Wiring {
    topic: String,
    granted: String,
    silent: String,
    silent_arn: String,
}

/// Give Amazon ECS the records `row` names, and assert the precondition each kind rests on.
async fn given_records(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let setting = match row.records {
        Records::NoCluster => {
            // Nothing holds this cluster, which is what makes its series unpublishable.
            let described = ecs(
                router,
                case,
                "DescribeClusters",
                &json!({"clusters": [row.cluster]}),
            )
            .await;
            let held = described["clusters"].as_array().cloned().unwrap_or_default();
            assert!(
                held.is_empty(),
                "case {case:?}: Amazon ECS must hold no cluster called {}, got {described}",
                row.cluster
            );
            return;
        }
        Records::CollectionOff => INSIGHTS_DISABLED,
        Records::CollectingWithoutThatService => INSIGHTS_ENABLED,
    };
    ecs(
        router,
        case,
        "CreateCluster",
        &json!({
            "clusterName": row.cluster,
            "settings": [{"name": CONTAINER_INSIGHTS_SETTING, "value": setting}],
        }),
    )
    .await;
    let Some(service) = row.held_service else {
        return;
    };
    ecs(
        router,
        case,
        "RegisterTaskDefinition",
        &json!({
            "family": service,
            "containerDefinitions": [{
                "name": "app",
                "image": IMAGE,
                "memory": CONTAINER_MEMORY,
                "essential": true,
            }],
        }),
    )
    .await;
    ecs(
        router,
        case,
        "CreateService",
        &json!({
            "cluster": row.cluster,
            "serviceName": service,
            "taskDefinition": service,
            "desiredCount": IDLE_COUNT,
            "launchType": "EC2",
        }),
    )
    .await;
}

/// Epoch seconds, for the window a statistics read asks about.
fn epoch_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// Every datapoint CloudWatch holds for the series `metric` of `cluster` (and `service`, for a
/// service-level one), folded by `statistic` — what a client watching that series reads.
async fn datapoints(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    service: Option<&str>,
    metric: &str,
    statistic: &str,
) -> Vec<Value> {
    let now = epoch_seconds();
    let answer = cw(
        router,
        case,
        REGION,
        "GetMetricStatistics",
        &json!({
            "Namespace": NAMESPACE,
            "MetricName": metric,
            "Dimensions": dimension_list(cluster, service),
            "StartTime": now - READ_BACK_SECS,
            "EndTime": now + READ_AHEAD_SECS,
            "Period": ALARM_PERIOD,
            "Statistics": [statistic],
        }),
    )
    .await;
    answer["Datapoints"].as_array().cloned().unwrap_or_default()
}

/// Assert that the series `row`'s alarm watches holds NO datapoint — the precondition the whole
/// suite rests on, re-read whenever the verdict has to be the missing-data treatment's own.
async fn assert_empty_series(router: &MultiServiceRouter, row: &Row, when: &str) {
    let points = datapoints(
        router,
        row.case,
        row.cluster,
        row.watched_service,
        row.metric,
        row.statistic,
    )
    .await;
    assert!(
        points.is_empty(),
        "case {:?}: {when}, the series {} of {} must hold no datapoint, got {points:?}",
        row.case,
        row.metric,
        row.dimensions()
    );
}

/// Look again until the cluster-level series `row` names as its witness holds a datapoint, so the
/// row's own empty series is known to be empty while the collection for that cluster is running.
async fn wait_for_the_witness_series(router: &MultiServiceRouter, row: &Row) {
    let Some(metric) = row.witness_metric else {
        return;
    };
    let case = row.case;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let points = datapoints(router, case, row.cluster, None, metric, row.statistic).await;
        if !points.is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the collecting cluster {} must publish its own {metric}, got \
             {points:?}",
            row.cluster
        );
        tokio::time::sleep(POLL).await;
    }
}

/// A topic named for `alarm`, with two queues of this emulator subscribed to it: one whose policy
/// grants Amazon SNS the send, and one carrying no policy at all.
async fn given_fan_out(router: &MultiServiceRouter, case: &str, alarm: &str) -> Wiring {
    let topic = element(
        &sns(router, case, REGION, "CreateTopic", &[("Name", alarm)]).await,
        "TopicArn",
    );
    let (granted, granted_arn) = given_queue(router, case, &format!("{alarm}-granted")).await;
    let (silent, silent_arn) = given_queue(router, case, &format!("{alarm}-silent")).await;
    for endpoint in [&granted_arn, &silent_arn] {
        sns(
            router,
            case,
            REGION,
            "Subscribe",
            &[
                ("TopicArn", &topic),
                ("Protocol", "sqs"),
                ("Endpoint", endpoint),
                ("ReturnSubscriptionArn", "true"),
            ],
        )
        .await;
    }
    grant_sns_delivery(router, case, &granted, &granted_arn, &topic).await;
    Wiring {
        topic,
        granted,
        silent,
        silent_arn,
    }
}

/// The alarm one row configures over its own empty series, aimed at its own topic.
fn alarm_of(row: &Row, topic: &str) -> Value {
    json!({
        "AlarmName": row.alarm,
        "Namespace": NAMESPACE,
        "MetricName": row.metric,
        "Dimensions": row.dimensions(),
        "Statistic": row.statistic,
        "Period": ALARM_PERIOD,
        "EvaluationPeriods": row.evaluation_periods,
        "Threshold": row.threshold,
        "ComparisonOperator": row.comparison,
        "TreatMissingData": TREAT_MISSING_BREACHING,
        "AlarmActions": [topic],
    })
}

/// Look again until `row`'s alarm REPORTS `ALARM`, and answer the alarm as `DescribeAlarms` last
/// reported it. NOTHING forces the state: the reads are reads, and what moves the alarm is the
/// evaluation the clock owes it over a window that holds nothing.
async fn settled_in_alarm(router: &MultiServiceRouter, row: &Row) -> Value {
    let case = row.case;
    let alarm = row.alarm;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = cw(
            router,
            case,
            REGION,
            "DescribeAlarms",
            &json!({"AlarmNames": [alarm], "AlarmTypes": [METRIC_ALARM_TYPE]}),
        )
        .await;
        let reported = described["MetricAlarms"][0].clone();
        if reported["StateValue"].as_str() == Some(ALARM_STATE) {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the alarm {alarm} must reach {ALARM_STATE} on its own evaluation of a \
             window holding no datapoint, got {described}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Assert the queue at `url` reports nothing waiting, nothing in flight and nothing delayed, and
/// that nothing arrives on it over several looks of its own long poll.
async fn assert_nothing_reached(router: &MultiServiceRouter, case: &str, url: &str, when: &str) {
    let arrived = what_arrived_over_several_looks(router, case, url).await;
    assert!(
        arrived.is_empty(),
        "case {case:?}: {when}, a subscribed queue granting Amazon SNS no {SEND_MESSAGE} must \
         receive nothing, got {arrived:?}"
    );
    let reported = depths(router, case, url).await;
    for (member, count) in &reported {
        assert_eq!(
            *count, 0,
            "case {case:?}: {when}, that queue must report 0 for {member}, got {count} in \
             {reported:?}"
        );
    }
}

/// Assert that every entry of `delivered` is a notification of a transition into `ALARM` of
/// `row`'s alarm, and that there is at least one.
///
/// At least one rather than exactly one: the series stays empty and its missing data stays
/// breaching, so the evaluation the clock owes can take the alarm back into `ALARM` itself after a
/// round forces it out — what the rule fixes about each transition is what every notification is
/// checked for here.
fn assert_alarm_notifications(case: &str, row: &Row, delivered: &[Value]) {
    assert!(
        !delivered.is_empty(),
        "case {case:?}: a transition into {ALARM_STATE} owes a notification, got none"
    );
    for notification in delivered {
        assert_eq!(
            notification["AlarmName"].as_str(),
            Some(row.alarm),
            "case {case:?}: the notification must name the alarm, got {notification}"
        );
        assert_eq!(
            notification["NewStateValue"].as_str(),
            Some(ALARM_STATE),
            "case {case:?}: the notification must carry the state moved to, got {notification}"
        );
        assert!(
            notification["NewStateReason"]
                .as_str()
                .is_some_and(|reason| !reason.trim().is_empty()),
            "case {case:?}: the notification must carry the reason for the state, got \
             {notification}"
        );
        assert_eq!(
            notification["Trigger"]["MetricName"].as_str(),
            Some(row.metric),
            "case {case:?}: the notification must name the metric watched, got {notification}"
        );
        assert_eq!(
            notification["Trigger"]["Namespace"].as_str(),
            Some(NAMESPACE),
            "case {case:?}: the notification must name the namespace watched, got {notification}"
        );
    }
}

/// Everything one row needs standing: the records, the fan-out and the alarm over the empty
/// series.
async fn given_wired_alarm(router: &MultiServiceRouter, row: &Row) -> Wiring {
    given_records(router, row).await;
    wait_for_the_witness_series(router, row).await;
    assert_empty_series(router, row, "before the alarm is written").await;
    let wiring = given_fan_out(router, row.case, row.alarm).await;
    cw(
        router,
        row.case,
        REGION,
        "PutMetricAlarm",
        &alarm_of(row, &wiring.topic),
    )
    .await;
    wiring
}

/// Move one alarm into `state`, which is what makes the next transition this test's own rather
/// than the clock's.
async fn force(router: &MultiServiceRouter, case: &str, alarm: &str, state: &str) {
    cw(
        router,
        case,
        REGION,
        "SetAlarmState",
        &json!({
            "AlarmName": alarm,
            "StateValue": state,
            "StateReason": "driven by the test",
        }),
    )
    .await;
}

/// RULE: every row's alarm settles in `ALARM` on its own evaluation of a window that holds no
/// datapoint, and the notification that transition fires reaches the subscribed queue whose policy
/// admits Amazon SNS and no other.
#[tokio::test]
async fn an_alarm_over_an_absent_insights_series_reaches_only_the_queue_its_policy_admits() {
    for row in ROWS {
        let case = row.case;
        let router = router();
        let wiring = given_wired_alarm(&router, row).await;

        // The state is the alarm's own: nothing above called `SetAlarmState`.
        let reported = settled_in_alarm(&router, row).await;
        assert!(
            reported["StateReason"]
                .as_str()
                .is_some_and(|reason| !reason.trim().is_empty()),
            "case {case:?}: the settled alarm must report why it is in {ALARM_STATE}, got \
             {reported}"
        );

        // And it was decided over nothing: the series the alarm watches still holds no datapoint,
        // so what put it in ALARM is the treatment its missing data was configured with.
        assert_empty_series(&router, row, "after the alarm settled").await;

        let delivered = delivered_to(&router, case, &wiring.granted).await;
        assert_alarm_notifications(case, row, &delivered);

        // The sibling subscribed to the very same topic, whose policy says nothing about the
        // delivery, holds nothing at all.
        assert_nothing_reached(&router, case, &wiring.silent, "after the transition").await;
    }
}

/// RULE, the other half: the queue-policy decision is taken when the delivery is MADE, so the
/// queue granted after a withheld transition receives the next one — while the granted sibling
/// receives every round's.
#[tokio::test]
async fn a_queue_granted_after_a_withheld_transition_receives_the_next_one() {
    let row = &ROWS[0];
    let case = row.case;
    let router = router();
    let wiring = given_wired_alarm(&router, row).await;

    // The transition the clock owes: the granted queue receives it, the queue with no policy does
    // not.
    settled_in_alarm(&router, row).await;
    let delivered = delivered_to(&router, case, &wiring.granted).await;
    assert_alarm_notifications(case, row, &delivered);
    assert_nothing_reached(&router, case, &wiring.silent, "while it grants nothing").await;

    // The grant is added, and the next transition is made: the queue that was silent now holds the
    // notification, and so does the sibling that held the first one.
    grant_sns_delivery(
        &router,
        case,
        &wiring.silent,
        &wiring.silent_arn,
        &wiring.topic,
    )
    .await;
    force(&router, case, row.alarm, OK_STATE).await;
    force(&router, case, row.alarm, ALARM_STATE).await;

    let repaired = delivered_to(&router, case, &wiring.silent).await;
    assert_alarm_notifications(case, row, &repaired);
    let delivered = delivered_to(&router, case, &wiring.granted).await;
    assert_alarm_notifications(case, row, &delivered);
}
