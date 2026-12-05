// SPDX-License-Identifier: CC0-1.0

//! An alarm whose metric STOPS publishing is re-evaluated anyway, and the transition that
//! re-evaluation makes fires exactly the action list of the state it moved INTO — through the
//! whole mounted service set, the one `core/router/src/lib.rs` assembles for the binary.
//!
//! The RULE under test: **a metric alarm is evaluated on its own period schedule rather than on
//! the arrival of data ("the alarm still attempts to gather data at the period rate that you
//! specify", `PutMetricAlarmInput$Period`), so once its series falls silent the periods its
//! evaluation covers hold no datapoint and the alarm is decided by `TreatMissingData` ("Sets how
//! this alarm is to handle missing data points. If `TreatMissingData` is omitted, the default
//! behavior of `missing` is used. Valid Values: breaching | notBreaching | ignore | missing",
//! `PutMetricAlarmInput$TreatMissingData`) — `missing` leaving the evaluation too short of
//! datapoints to decide, which is `INSUFFICIENT_DATA`, `notBreaching` substituting a
//! non-breaching datapoint, which is `OK`, `breaching` substituting a breaching one, which is
//! `ALARM`, and `ignore` maintaining the state the alarm has — and the transition it makes
//! executes ONLY the list belonging to its new state: `OKActions` ("the actions to execute when
//! this alarm transitions to an OK state"), `AlarmActions` (… "to an ALARM state") or
//! `InsufficientDataActions` (… "to an INSUFFICIENT_DATA state"), each published to its own SNS
//! topic and so arriving on that topic's subscribed queue and on no other, while an arm that
//! moves the alarm nowhere delivers nothing at all.**
//!
//! Three services have to agree for that to hold — CloudWatch evaluates and publishes, SNS fans
//! out, SQS holds what arrived — and the publish CloudWatch makes is an in-process call addressed
//! the way a client's own `sns`-scoped call is addressed, so WHICH mounted model claims it is only
//! decidable with every service mounted.
//!
//! # Why this suite, beside the ones already here
//!
//! The sibling router suites drive an alarm over a series nothing EVER published into
//! (`cloudwatch_breaching_alarm_fires_through_the_whole_router.rs`), transitions a client FORCES
//! with `SetAlarmState` (`cloudwatch_alarm_action_reaches_its_subscribed_queue.rs`,
//! `cloudwatch_ops_item_action_fires_from_every_action_list.rs`) and an alarm settling over data
//! that keeps arriving (`ecs_container_insights_alarm_fans_out_to_its_granted_queues.rs`). What
//! only this one reaches is the move a STOPPED publisher owes: an alarm that real datapoints put
//! in one state, left behind by a series that then goes quiet, so what moves it is the absence of
//! data and nothing else — which is how a client's alerting notices a dead publisher, and which
//! list that notice arrives on.
//!
//! # What the rows span
//!
//! Every row seeds ONE datapoint near the far end of the span its alarm's evaluation reaches back
//! over, publishes nothing after it, and is read twice: once while that datapoint still decides
//! the alarm, and once after the period boundaries have carried it out of the range. The rows
//! differ along what the rule generalises over: the `TreatMissingData` arm (all four values the
//! member publishes), which side of the threshold the seeded datapoint falls on (so the state the
//! silence moves the alarm OFF is `ALARM` for some rows and `OK` for others), the comparison the
//! alarm is graded by, the statistic its windows are folded with, how its series is dimensioned
//! (two dimensions, one, none at all) and which action list the move fires. The recorded pair this
//! suite was filed for — an `ALARM` that must become `INSUFFICIENT_DATA` and notify only its
//! `InsufficientDataActions` topic, and two alarms over ONE series differing only in
//! `breaching` versus `notBreaching` — are two cells of it.
//!
//! Every wait polls the CONDITION rather than a span of the clock, with a generous deadline that
//! is there only so a state which never arrives fails on what was last read instead of hanging.
//! Nothing here asserts on elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The whole-emulator router and the CloudWatch, SNS and queue-reading doors the alarm fan-out
// suites of this crate already keep, rather than a second copy of each.
use crate::alarm_transition_rounds_reach_only_the_granted_queues::depths;
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::{
    cw, drain, drain_until, router, sns,
};
use crate::ecs_container_insights_alarm_fans_out_to_its_granted_queues::{
    given_queue, grant_sns_delivery,
};
use crate::query_wire::element;

/// The Region the whole wiring lives in: the one the queue helpers this suite reuses are wired
/// for.
const REGION: &str = "us-west-2";

/// The namespace every row's series lives in.
const NAMESPACE: &str = "Custom/SilencedPublisher";

/// The three `StateValue`s a metric alarm reports
/// (`smithy_query(query="shape",shape="StateValue")`: `OK | ALARM | INSUFFICIENT_DATA`).
const OK: &str = "OK";
const ALARM: &str = "ALARM";
const INSUFFICIENT_DATA: &str = "INSUFFICIENT_DATA";

/// The three action lists a transition may fire, one per state it may move into
/// (`PutMetricAlarmInput$OKActions` / `$AlarmActions` / `$InsufficientDataActions`).
const OK_ACTIONS: &str = "OKActions";
const ALARM_ACTIONS: &str = "AlarmActions";
const INSUFFICIENT_DATA_ACTIONS: &str = "InsufficientDataActions";

/// Every list, in the order the wiring below creates a topic and a queue for each.
const ACTION_LISTS: [&str; 3] = [OK_ACTIONS, ALARM_ACTIONS, INSUFFICIENT_DATA_ACTIONS];

/// The period every row's alarm is graded on, in seconds: the shortest an alarm may be evaluated
/// at ("Valid values are 10, 20, 30, and any multiple of 60", `PutMetricAlarmInput$Period`), so
/// the boundaries that carry the seeded datapoint out of the evaluation range are seconds apart
/// rather than minutes. Every row shares it, so every row's series falls silent at the same
/// instant and one wait covers them all.
const PERIOD_SECS: f64 = 10.0;

/// The same period as `PutMetricAlarmInput$Period` takes it: an integer number of seconds.
#[allow(clippy::cast_possible_truncation)]
const PERIOD: i64 = PERIOD_SECS as i64;

/// The span of clock an evaluation reaches back over at the least, in seconds
/// (`crate::state::alarm_evaluation`'s `minimum_evaluation_range_span_secs`): the span every
/// alarm's range covers whatever its period and the resolution of its series, which is what these
/// rows' high-resolution series gets. A datapoint older than it decides nothing any more.
const EVALUATION_RANGE_SPAN_SECS: f64 = 90.0;

/// How far before the newest window an evaluation grades the seeded datapoint is stamped, in
/// seconds: it lands four and a half periods inside the oldest window the range still covers, so
/// the datapoint decides the alarm until five period boundaries have been crossed and is past the
/// range after them — far enough from either end that the row is read once with it inside the
/// range and once with it past it whatever the phase of the clock the suite starts on, and not on
/// a boundary itself.
const SEED_AGE_SECS: f64 = EVALUATION_RANGE_SPAN_SECS - 48.0;

/// How much of the current period a run needs ahead of it to stamp every row's datapoint in one
/// window, in seconds: the publishes are in-process calls, so this is room for all of them.
const ROOM_SECS: f64 = 5.0;

/// How long a wait for a state the clock owes keeps looking, and how long it leaves between
/// looks. The silence it waits for is owed once the boundaries have carried the seeded datapoint
/// out of the range, which is well inside this; the deadline is generous so a failure is a
/// failure rather than a hang.
const STATE_DEADLINE: Duration = Duration::from_secs(75);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// One row: the series it seeds, how its alarm grades it, and what the silence then owes.
#[derive(Debug, Clone, Copy)]
struct Row {
    /// What this row is about, named by every assertion it makes.
    case: &'static str,
    /// The alarm, and the name its three topics and queues are built from.
    alarm: &'static str,
    /// The series the alarm watches: the metric and the dimensions that key it.
    metric: &'static str,
    dimensions: &'static [(&'static str, &'static str)],
    /// How the windows of that series are folded, and the comparison the fold is graded by.
    statistic: &'static str,
    comparison: &'static str,
    threshold: f64,
    /// The one value this row publishes, which decides the alarm while it is in the range.
    seeded: f64,
    /// The alarm's `TreatMissingData`.
    treat_missing: &'static str,
    /// The state the seeded datapoint puts the alarm in, and the list the move into it fires.
    before: &'static str,
    before_list: &'static str,
    /// The state the SILENCE puts the alarm in, and the list that move fires — `None` where the
    /// arm moves the alarm nowhere, so nothing is fired at all.
    after: &'static str,
    after_list: Option<&'static str>,
    /// A fragment the explanation the alarm reports after the silence must carry.
    after_reason: &'static str,
}

impl Row {
    /// The dimension list this row's series is identified by, as `PutMetricAlarm` and
    /// `PutMetricData` take it.
    fn dimension_list(self) -> Value {
        Value::Array(
            self.dimensions
                .iter()
                .map(|(name, value)| json!({"Name": name, "Value": value}))
                .collect(),
        )
    }
}

/// How the explanation of a state the alarm's own datapoints decided opens — "Threshold Crossed: 1
/// out of the last 1 datapoints […] was greater than the threshold" — of which this is the part
/// that is not the row's own numbers.
const OVER_REAL_DATAPOINTS: &str = "out of the last";

/// The table: one row per shape the rule generalises over.
///
/// The first row is the recorded shape — an alarm a breaching datapoint put in `ALARM`, whose
/// publisher then stops, under the default arm. The two `Latency` rows are the recorded
/// differential: ONE series, two alarms identical but for the arm.
const ROWS: &[Row] = &[
    Row {
        case: "a breach left behind by a stopped publisher, under the default missing arm",
        alarm: "silenced-missing",
        metric: "Errors",
        dimensions: &[("Service", "checkout")],
        statistic: "Maximum",
        comparison: "GreaterThanThreshold",
        threshold: 50.0,
        seeded: 173.0,
        treat_missing: "missing",
        before: ALARM,
        before_list: ALARM_ACTIONS,
        after: INSUFFICIENT_DATA,
        after_list: Some(INSUFFICIENT_DATA_ACTIONS),
        after_reason: "Insufficient Data: 1 datapoint was unknown.",
    },
    Row {
        case: "a breach left behind by a stopped publisher, under the notBreaching arm",
        alarm: "silenced-not-breaching",
        metric: "Faults",
        dimensions: &[("Service", "cart"), ("Stage", "prod")],
        statistic: "Sum",
        comparison: "GreaterThanOrEqualToThreshold",
        threshold: 100.0,
        seeded: 240.0,
        treat_missing: "notBreaching",
        before: ALARM,
        before_list: ALARM_ACTIONS,
        after: OK,
        after_list: Some(OK_ACTIONS),
        after_reason: "1 missing datapoint was treated as [NonBreaching].",
    },
    Row {
        case: "a quiet reading left behind by a stopped publisher, under the breaching arm",
        alarm: "silenced-breaching",
        metric: "Latency",
        dimensions: &[],
        statistic: "Average",
        comparison: "GreaterThanThreshold",
        threshold: 250.0,
        seeded: 12.5,
        treat_missing: "breaching",
        before: OK,
        before_list: OK_ACTIONS,
        after: ALARM,
        after_list: Some(ALARM_ACTIONS),
        after_reason: "1 missing datapoint was treated as [Breaching].",
    },
    Row {
        // The twin of the row above over the SAME series: the two alarms differ in nothing but
        // the arm, which is what makes the divergence the arm's own.
        case: "the notBreaching twin of that quiet reading, over the same series",
        alarm: "silenced-not-breaching-twin",
        metric: "Latency",
        dimensions: &[],
        statistic: "Average",
        comparison: "GreaterThanThreshold",
        threshold: 250.0,
        seeded: 12.5,
        treat_missing: "notBreaching",
        before: OK,
        before_list: OK_ACTIONS,
        // "notBreaching — Missing data points are treated as being within the threshold": the
        // silence computes the state the alarm already reports, so nothing transitions.
        after: OK,
        after_list: None,
        after_reason: OVER_REAL_DATAPOINTS,
    },
    Row {
        case: "a breach left behind by a stopped publisher, under the ignore arm",
        alarm: "silenced-ignore",
        metric: "Saturation",
        dimensions: &[("Queue", "orders")],
        statistic: "Minimum",
        comparison: "LessThanThreshold",
        threshold: 0.5,
        seeded: 0.1,
        treat_missing: "ignore",
        before: ALARM,
        before_list: ALARM_ACTIONS,
        // "ignore — the current alarm state is maintained": the one arm under which a silence
        // moves the alarm nowhere, which is why it is a row of the same table.
        after: ALARM,
        after_list: None,
        after_reason: OVER_REAL_DATAPOINTS,
    },
];

/// Wall-clock now as epoch seconds, the clock the evaluation windows are measured against.
fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64())
}

/// Wait until at least `ROOM_SECS` of the current period are left.
///
/// A metric is aggregated into periods anchored at multiples of the period, so the window a
/// datapoint belongs to is fixed by its own time stamp: a run that stamps every row's datapoint
/// off ONE base asks here for enough of the window that the base it computed is still the base
/// the rows are published against. The wait is the condition's, and it is an await, so the
/// emulator's own tasks run meanwhile.
async fn wait_for_period_room() {
    while PERIOD_SECS - now_secs().rem_euclid(PERIOD_SECS) < ROOM_SECS {
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// A time stamp `SEED_AGE_SECS` before the middle of the newest window an evaluation grades.
///
/// An alarm grades the periods that have CLOSED, so the newest window its evaluation covers is the
/// one before the period the clock is in; the middle of that window is what makes the placement
/// independent of where in a period the suite runs, and a boundary crossed later moves every row's
/// datapoint one window further back together.
fn seed_stamp() -> f64 {
    let newest_graded_start = (now_secs() / PERIOD_SECS).floor() * PERIOD_SECS - PERIOD_SECS;
    newest_graded_start + PERIOD_SECS / 2.0 - SEED_AGE_SECS
}

/// What one row's fan-out was wired to: the topic each of its action lists names, and the queue
/// subscribed to that topic.
struct Wiring {
    /// `(list, topic ARN, queue url)`, one entry per action list.
    per_list: Vec<(&'static str, String, String)>,
}

impl Wiring {
    /// The topic ARN this row's `list` names.
    fn topic(&self, list: &str) -> &str {
        &self
            .per_list
            .iter()
            .find(|(named, _, _)| *named == list)
            .expect("every action list was wired")
            .1
    }

    /// The url of the queue subscribed to the topic this row's `list` names.
    fn queue(&self, list: &str) -> &str {
        &self
            .per_list
            .iter()
            .find(|(named, _, _)| *named == list)
            .expect("every action list was wired")
            .2
    }
}

/// One topic per action list of `row`, each with a queue of this emulator subscribed to it and
/// granting Amazon SNS the delivery — so WHICH list fired is read off which queue received.
async fn given_fan_out(router: &MultiServiceRouter, row: &Row) -> Wiring {
    let case = row.case;
    let mut per_list = Vec::with_capacity(ACTION_LISTS.len());
    for list in ACTION_LISTS {
        let name = format!("{}-{}", row.alarm, list.to_lowercase());
        let topic = element(
            &sns(router, case, REGION, "CreateTopic", &[("Name", &name)]).await,
            "TopicArn",
        );
        let (url, queue_arn) = given_queue(router, case, &name).await;
        sns(
            router,
            case,
            REGION,
            "Subscribe",
            &[
                ("TopicArn", &topic),
                ("Protocol", "sqs"),
                ("Endpoint", &queue_arn),
            ],
        )
        .await;
        grant_sns_delivery(router, case, &url, &queue_arn, &topic).await;
        per_list.push((list, topic, url));
    }
    Wiring { per_list }
}

/// Publish the ONE datapoint this row seeds, stamped at `stamp`.
async fn seed(router: &MultiServiceRouter, row: &Row, stamp: f64) {
    cw(
        router,
        row.case,
        REGION,
        "PutMetricData",
        &json!({
            "Namespace": NAMESPACE,
            "MetricData": [{
                "MetricName": row.metric,
                "Dimensions": row.dimension_list(),
                "Value": row.seeded,
                // The finest resolution a datum may be stored at ("Setting this to 1 specifies
                // this metric as a high-resolution metric", `MetricDatum$StorageResolution`), so
                // the ten-second windows this suite grades each hold their own value.
                "StorageResolution": 1,
                "Timestamp": stamp,
            }],
        }),
    )
    .await;
}

/// Configure `row`'s alarm over its own series, with each of its three action lists aimed at its
/// own topic.
///
/// The three lists are named by the same constants the assertions read them back by, so the list
/// a transition is expected to fire and the list the alarm carries cannot drift apart.
async fn given_alarm(router: &MultiServiceRouter, row: &Row, wiring: &Wiring) {
    let mut request = json!({
        "AlarmName": row.alarm,
        "Namespace": NAMESPACE,
        "MetricName": row.metric,
        "Dimensions": row.dimension_list(),
        "Statistic": row.statistic,
        "Period": PERIOD,
        "EvaluationPeriods": 1,
        "DatapointsToAlarm": 1,
        "Threshold": row.threshold,
        "ComparisonOperator": row.comparison,
        "TreatMissingData": row.treat_missing,
        "ActionsEnabled": true,
    });
    for list in ACTION_LISTS {
        request[list] = json!([wiring.topic(list)]);
    }
    cw(router, row.case, REGION, "PutMetricAlarm", &request).await;
}

/// The alarm `name` as `DescribeAlarms` reports it.
async fn described(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let answer = cw(
        router,
        case,
        REGION,
        "DescribeAlarms",
        &json!({"AlarmNames": [name]}),
    )
    .await;
    answer["MetricAlarms"][0].clone()
}

/// The `StateValue` of an alarm `DescribeAlarms` reported.
fn state_of(reported: &Value) -> &str {
    reported["StateValue"].as_str().unwrap_or_default()
}

/// Look again at `name` until `DescribeAlarms` reports `wanted`, and answer the alarm as it was
/// last read. NOTHING forces the state: the reads are reads, and what moves the alarm is the
/// evaluation its own period schedule owes.
async fn awaited_state(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    wanted: &str,
) -> Value {
    let giving_up_at = Instant::now() + STATE_DEADLINE;
    loop {
        let reported = described(router, case, name).await;
        if state_of(&reported) == wanted {
            return reported;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: the alarm {name} must report {wanted} on its own evaluation, last read \
             {reported}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Assert that the transition of `row`'s alarm into `state` delivered exactly one notification to
/// the queue `list` names, and that the queues of the other two lists hold nothing at all.
async fn assert_only_that_list_fired(
    router: &MultiServiceRouter,
    row: &Row,
    wiring: &Wiring,
    state: &str,
    list: &str,
) {
    let case = row.case;
    let delivered = drain_until(router, case, REGION, wiring.queue(list), 1).await;
    assert_eq!(
        delivered.len(),
        1,
        "case {case:?}: the move into {state} owes exactly one notification on {list}, got \
         {delivered:?}"
    );
    let notification = &delivered[0];
    assert_eq!(
        notification["AlarmName"].as_str(),
        Some(row.alarm),
        "case {case:?}: the {list} notification must name the alarm, got {notification}"
    );
    assert_eq!(
        notification["NewStateValue"].as_str(),
        Some(state),
        "case {case:?}: the {list} notification must carry the state moved to, got {notification}"
    );
    for other in ACTION_LISTS.iter().filter(|other| **other != list) {
        assert_no_depth_on(
            router,
            case,
            wiring.queue(other),
            other,
            &format!("the move into {state}"),
        )
        .await;
    }
}

/// Assert the queue `list` names reports nothing waiting, nothing handed to a receiver and nothing
/// held back for its delay ("ApproximateNumberOfMessages",
/// "ApproximateNumberOfMessagesNotVisible", "ApproximateNumberOfMessagesDelayed",
/// `GetQueueAttributes$AttributeNames`) — the depths a client reads its own queue's emptiness off,
/// which is what shows a delivery was WITHHELD rather than merely slow: a message any of the three
/// counts, and it is read after the delivery the same settle owed has already arrived.
/// `when` names the moment the assertion is made at.
async fn assert_no_depth_on(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    list: &str,
    when: &str,
) {
    let reported = depths(router, case, url).await;
    for (member, count) in &reported {
        assert_eq!(
            *count, 0,
            "case {case:?}: {when} must fire no {list}, but its queue reports {count} for \
             {member} in {reported:?}"
        );
    }
}

/// Assert the queue `list` names holds nothing: the depths above report none, and a receive brings
/// nothing up either. `when` names the moment the assertion is made at.
async fn assert_nothing_on(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    list: &str,
    when: &str,
) {
    assert_no_depth_on(router, case, url, list, when).await;
    let arrived = drain(router, case, REGION, url).await;
    assert!(
        arrived.is_empty(),
        "case {case:?}: {when} must fire no {list}, got {arrived:?}"
    );
}

/// RULE: a series that stops publishing is still evaluated, each arm of `TreatMissingData`
/// decides the alarm over the empty periods, and the move it makes fires only the action list of
/// the state moved into.
#[tokio::test]
async fn a_silenced_series_moves_its_alarm_and_fires_only_the_new_states_action_list() {
    let router = router();

    // One emulator for the whole table: every row watches its own series (bar the twins, which
    // share one on purpose) and every row's datapoint is stamped off ONE base, so the silence
    // falls on all of them at the same instant and one wait covers the table.
    let mut wirings: Vec<Wiring> = Vec::with_capacity(ROWS.len());
    wait_for_period_room().await;
    let stamp = seed_stamp();
    for row in ROWS {
        let wiring = given_fan_out(&router, row).await;
        seed(&router, row, stamp).await;
        given_alarm(&router, row, &wiring).await;
        wirings.push(wiring);
    }

    // The first leg, while the seeded datapoint is still inside the range: it decides the alarm,
    // and the move out of the `INSUFFICIENT_DATA` a create sets ("When this operation creates an
    // alarm, the alarm state is immediately set to INSUFFICIENT_DATA", `PutMetricAlarm`) fires the
    // list of the state it decided — and no other, the create itself having fired nothing.
    for (row, wiring) in ROWS.iter().zip(&wirings) {
        let case = row.case;
        let reported = awaited_state(&router, case, row.alarm, row.before).await;
        let reason = reported["StateReason"].as_str().unwrap_or_default();
        assert!(
            reason.contains(OVER_REAL_DATAPOINTS),
            "case {case:?}: the state the seeded datapoint decided must be explained over the \
             datapoints graded, got {reason:?}"
        );
        assert_only_that_list_fired(&router, row, wiring, row.before, row.before_list).await;
    }

    // Nothing is published after it: the period boundaries carry that datapoint out of the
    // evaluation range, and each row is then decided by its own arm over periods that hold
    // nothing. The rows the arms MOVE are waited for first, because their move is what shows the
    // boundaries have been crossed and the evaluation has run — which is what makes the rows
    // below, whose arms move nothing, an assertion rather than a race.
    for (row, wiring) in ROWS.iter().zip(&wirings) {
        let Some(list) = row.after_list else {
            continue;
        };
        let case = row.case;
        let reported = awaited_state(&router, case, row.alarm, row.after).await;
        let reason = reported["StateReason"].as_str().unwrap_or_default();
        assert!(
            reason.contains(row.after_reason),
            "case {case:?}: expected the silence to be explained by {:?}, got {reason:?} in \
             {reported}",
            row.after_reason
        );
        assert_only_that_list_fired(&router, row, wiring, row.after, list).await;
    }

    // And the arms that stand in for nothing the alarm did not already report: the state is the
    // one the datapoint left, explained the way that datapoint explained it, and not one of the
    // three queues holds anything.
    for (row, wiring) in ROWS.iter().zip(&wirings) {
        if row.after_list.is_some() {
            continue;
        }
        let case = row.case;
        let reported = described(&router, case, row.alarm).await;
        let state = state_of(&reported);
        assert_eq!(
            state, row.after,
            "case {case:?}: the {} arm must leave the alarm in {}, got {state:?} in {reported}",
            row.treat_missing, row.after
        );
        let reason = reported["StateReason"].as_str().unwrap_or_default();
        assert!(
            reason.contains(row.after_reason),
            "case {case:?}: expected the explanation to stay {:?}, got {reason:?}",
            row.after_reason
        );
        for list in ACTION_LISTS {
            assert_nothing_on(
                &router,
                case,
                wiring.queue(list),
                list,
                "a silence that moves the alarm nowhere",
            )
            .await;
        }
    }
}
