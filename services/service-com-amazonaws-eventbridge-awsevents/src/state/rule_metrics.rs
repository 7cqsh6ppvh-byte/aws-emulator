// SPDX-License-Identifier: CC0-1.0

//! What EventBridge METERS about a rule into CloudWatch: the counters a match and
//! a handover are reported on, the latency a started invocation reports, and the
//! series each of them is published as.
//!
//! Moved out of `crate::state` so one file holds one concern.
//!
//! Every one of these series lives in the `AWS/Events` namespace and is written
//! into the CloudWatch store of this same shared engine, never over
//! `PutMetricData`, which reserves that namespace space for the services that own
//! it ("you should not specify a namespace that begins with `AWS/`",
//! `PutMetricData$Namespace`). What is appended is therefore the very series
//! `ListMetrics`, `GetMetricStatistics` and `GetMetricData` answer from, so a
//! metric and its reader cannot disagree.

use super::*;

/// Count ONE undeliverable event on the rule's `FailedInvocations` metric.
///
/// "FailedInvocations: the number of invocations that failed permanently"
/// (EventBridge's published metrics).
pub fn count_failed_invocation(cloudwatch: &mut CloudWatchState, bus: &str, rule: &str) {
    count_handover(cloudwatch, FAILED_INVOCATIONS_METRIC, bus, rule);
}

/// Count ONE event a rule's failed target invocation sent to that target's
/// dead-letter queue, on the rule's `InvocationsSentToDlq` metric.
///
/// Counted where the dead letter was really WRITTEN: the metric is what tells a
/// client that an undeliverable event was parked rather than lost, so an event a
/// target carrying no dead-letter queue could not be delivered to counts here
/// not at all, and neither does one whose dead-letter queue refused the write.
/// It is a fact about a failed TARGET INVOCATION, which is why a handover that
/// never reached a target invocation does not count here even when its event
/// reached a dead-letter queue.
pub fn count_invocation_sent_to_dlq(cloudwatch: &mut CloudWatchState, bus: &str, rule: &str) {
    count_handover(cloudwatch, INVOCATIONS_SENT_TO_DLQ_METRIC, bus, rule);
}

/// Count ONE invocation a rule's target accepted, on both counters an accepted
/// handover is reported on: the rule's `Invocations` and its
/// `SuccessfulInvocationAttempts`.
///
/// "Invocations: the number of times a target is invoked for a rule in response
/// to an event" and "SuccessfulInvocationAttempts: the number of invocation
/// attempts that were successful" (EventBridge's published metrics) are both
/// facts about the SAME accepted handover — the target's API call was made and
/// the target took the event — so one acceptance counts once on each, and
/// neither is counted for a handover that was refused ([`count_failed_invocation`])
/// or never attempted. Counting both is what lets a client read delivery success
/// off either series rather than inferring it from the absence of a failure.
pub fn count_invocation(cloudwatch: &mut CloudWatchState, bus: &str, rule: &str) {
    count_handover(cloudwatch, INVOCATIONS_METRIC, bus, rule);
    count_handover(cloudwatch, SUCCESSFUL_INVOCATION_ATTEMPTS_METRIC, bus, rule);
}

/// Count ONE invocation EventBridge CREATED for a matched event, on the rule's
/// `InvocationsCreated` metric.
///
/// "InvocationsCreated: the number of invocations created in response to events"
/// (EventBridge's published metrics) — the invocation itself rather than what it
/// came to, so one is counted per handover EventBridge made for a matched event,
/// whether the target then accepted it or refused it, and however many attempts
/// that one invocation spent. A handover whose invocation was never made counts
/// nothing: there was no invocation to create.
pub fn count_invocation_created(cloudwatch: &mut CloudWatchState, bus: &str, rule: &str) {
    count_handover(cloudwatch, INVOCATIONS_CREATED_METRIC, bus, rule);
}

/// Count what came of ONE handover on `metric` for the rule `rule` of `bus`.
///
/// The alarms watching the series this wrote are made due for evaluation, exactly
/// as they are for a datapoint a client published ([`made_due`]): an alarm cannot
/// tell a service's own metric from one `PutMetricData` ingested, so a rule that
/// started failing — or started delivering — is what takes such an alarm out of
/// `INSUFFICIENT_DATA`.
pub(super) fn count_handover(cloudwatch: &mut CloudWatchState, metric: &str, bus: &str, rule: &str) {
    let mut written = ::std::collections::BTreeSet::new();
    count_rule_metric(cloudwatch, metric, bus, rule, &mut written);
    made_due(cloudwatch, &written, METRIC_UNIT_COUNT);
}

/// Count ONE event a rule's `EventPattern` matched on that rule's own
/// `MatchedEvents` and `TriggeredRules` metrics.
///
/// The MATCH is what these two count, not what became of it: "MatchedEvents: the
/// number of events that matched with any rule" and "TriggeredRules: the number
/// of rules that have run" (EventBridge's published metrics) are both facts about
/// routing, so a rule carrying no target at all, and one whose every delivery was
/// refused, each count the events their pattern selected — which is what tells a
/// rule that stopped matching apart from a target that stopped accepting
/// ([`count_invocation`] / [`count_failed_invocation`]).
pub fn count_rule_match(
    cloudwatch: &mut CloudWatchState,
    bus: &str,
    rule: &str,
    written: &mut ::std::collections::BTreeSet<MetricSeriesKey>,
) {
    count_rule_metric(cloudwatch, MATCHED_EVENTS_METRIC, bus, rule, written);
    count_rule_metric(cloudwatch, TRIGGERED_RULES_METRIC, bus, rule, written);
}

/// Count every match the routing log `deliveries` records, on the metrics of the
/// rule each one matched ([`count_rule_match`]).
///
/// The one place routing becomes telemetry, so every path that publishes an event
/// onto a bus — a client's publication, a partner's, a forward onto another bus,
/// an archive replayed back onto one — counts its matches the same way and under
/// the bus the matched rule belongs to. `None` is a deployment with no CloudWatch
/// mounted, which is nothing to count on.
///
/// What one call does is bounded and interruptible, because the work is the
/// (events x matched rules) PRODUCT and both factors come from the request: at
/// most [`MAX_COUNTED_MATCHES_PER_REQUEST`] matches are counted, the CloudWatch
/// guard is taken and released per EVENT rather than held across the whole
/// product, and the loop yields between events so a cancellation or a shutdown
/// signal has somewhere to land — as the replay loop that calls this does for the
/// same reason. The alarms watching what was written are made due in ONE pass
/// over the DISTINCT series at the end, rather than once per datapoint: a series
/// is the same series however many events landed in it.
pub async fn count_rule_matches(
    cloudwatch: Option<&::engine::ServiceState<CloudWatchState>>,
    deliveries: &[DeliveredEvent],
) {
    let Some(cloudwatch) = cloudwatch else {
        return;
    };
    let mut written: ::std::collections::BTreeSet<MetricSeriesKey> =
        ::std::collections::BTreeSet::new();
    let mut budget = MAX_COUNTED_MATCHES_PER_REQUEST;
    for delivery in deliveries {
        if delivery.matched_rules.is_empty() {
            continue;
        }
        // One yield per event, so counting the matches of a whole batch stays
        // interruptible however many events and rules the request matched.
        ::tokio::task::yield_now().await;
        let counted = delivery.matched_rules.len().min(budget);
        // Said where the matches are DROPPED rather than on a later turn of this
        // loop, which an exhausted budget may never reach: a count nobody can see
        // is a count a client would read as a rule that did not match.
        if counted < delivery.matched_rules.len() {
            ::tracing::warn!(
                bus = %delivery.bus,
                event_id = %delivery.event_id,
                bound = MAX_COUNTED_MATCHES_PER_REQUEST,
                dropped = delivery.matched_rules.len() - counted,
                "this request reached the emulator's bound on the rule matches one \
                 request counts; the matches past it are not counted"
            );
        }
        if counted == 0 {
            break;
        }
        budget -= counted;
        let mut store = cloudwatch.lock();
        for rule in delivery.matched_rules.iter().take(counted) {
            count_rule_match(&mut store, &delivery.bus, rule, &mut written);
        }
        drop(store);
    }
    if written.is_empty() {
        return;
    }
    // An alarm watching one of these series is owed its evaluation from this
    // write on, exactly as it is for a datapoint a client published: an alarm
    // cannot tell a service's own metric from one `PutMetricData` ingested, so a
    // rule that stopped matching is what takes such an alarm out of
    // `INSUFFICIENT_DATA`. Asked for in ONE pass over the distinct series, at the
    // one seam every series this service appends to asks for it ([`made_due`]).
    made_due(&mut cloudwatch.lock(), &written, METRIC_UNIT_COUNT);
}

/// Append ONE occurrence — a single observation of the value 1, in `Count` — to
/// `metric` for the rule `rule` of the bus `bus`.
///
/// Every series the counter is published under is appended to
/// ([`append_rule_observation`]), so a client reads the same occurrence at the
/// account level, under the rule's name and under the rule's whole identity.
pub(super) fn count_rule_metric(
    cloudwatch: &mut CloudWatchState,
    metric: &str,
    bus: &str,
    rule: &str,
    written: &mut ::std::collections::BTreeSet<MetricSeriesKey>,
) {
    append_rule_observation(
        cloudwatch,
        metric,
        bus,
        rule,
        1.0,
        METRIC_UNIT_COUNT,
        written,
    );
}

/// The EventBridge metric counting the INVOCATIONS a matched event created, one
/// per handover EventBridge made for it.
///
/// The delivery counterpart of the routing counters: `MatchedEvents` says an
/// event was selected, this says an invocation of a target was created for it,
/// and `Invocations` says what became of that invocation.
pub const INVOCATIONS_CREATED_METRIC: &str = "InvocationsCreated";

/// The EventBridge metric reporting how long an event waited between EventBridge
/// receiving it and the invocation of a matched rule's target starting.
///
/// "IngestionToInvocationStartLatency: the time to process events, measured from
/// when an event is ingested by EventBridge to when the first invocation of a
/// target is made" (EventBridge's published metrics) — a LATENCY rather than a
/// tally, so each datapoint is the one span that one delivery took.
pub const INGESTION_TO_INVOCATION_START_LATENCY_METRIC: &str =
    "IngestionToInvocationStartLatency";

/// Its counterpart over the WHOLE delivery: how long the event waited between
/// EventBridge receiving it and the target's invocation being finished with.
///
/// "IngestionToInvocationCompleteLatency: the time to process events, measured
/// from when an event is ingested by EventBridge to when the invocation of a
/// target completes" (EventBridge's published metrics). The two are separate
/// facts about one delivery — when it started and when it was done — so a client
/// reads the wait before a delivery off the first and how long the delivery
/// itself took off the difference; the second is never the shorter of the two.
pub const INGESTION_TO_INVOCATION_COMPLETE_LATENCY_METRIC: &str =
    "IngestionToInvocationCompleteLatency";

/// The same span over a delivery that SUCCEEDED: how long the event waited
/// between EventBridge receiving it and the target's invocation succeeding.
///
/// "IngestionToInvocationSuccessLatency: the time to process events, measured
/// from when an event is ingested by EventBridge to when the invocation of a
/// target is successful" (EventBridge's published metrics). It is the span the
/// other two have for a delivery that WORKED, so a client reads "deliveries are
/// succeeding, and this is how long they are taking" off this series alone —
/// which is why an invocation the target refused, having a start and a completion
/// as much as an accepted one, reports nothing here.
pub const INGESTION_TO_INVOCATION_SUCCESS_LATENCY_METRIC: &str =
    "IngestionToInvocationSuccessLatency";

/// The `StandardUnit` a latency EventBridge publishes is measured in.
pub const METRIC_UNIT_MILLISECONDS: &str = "Milliseconds";

/// Milliseconds in a second, which is what a measured span is reported in.
const MILLISECONDS_PER_SECOND: f64 = 1_000.0;

/// Report the spans one target invocation of the rule `rule` of `bus` waited
/// since its event was ingested: `to_start` until the invocation was made,
/// `to_complete` until it was finished with, and `to_success` until it SUCCEEDED,
/// `None` for an invocation that did not.
///
/// The first two are reported for a handover whose target INVOCATION was MADE,
/// whatever the target then answered: those series are about when a delivery
/// started and when it was done, which an attempt the target refused has as much
/// as one it took, so a handover nothing was invoked for has no span to report
/// and nothing is published for it. The third is reported only where the
/// invocation SUCCEEDED, because that is the event it measures the wait to; an
/// invocation that was refused leaves its series untouched rather than reporting
/// a zero into it, so the series holds the waits of the deliveries that worked
/// and nothing else. Every span is a measured difference between the instant this
/// service received the event and an instant of the delivery itself, never a
/// figure chosen for it.
///
/// One observation of each per delivery, in `Milliseconds`, on each series the
/// namespace is published under ([`dimension_sets`]): a reader asks for the
/// `Average` of the window to see how long deliveries are taking and for the
/// `Maximum` to see the worst one, which is what a per-delivery observation
/// answers.
pub fn count_ingestion_to_invocation_latency(
    cloudwatch: &mut CloudWatchState,
    bus: &str,
    rule: &str,
    to_start: ::std::time::Duration,
    to_complete: ::std::time::Duration,
    to_success: Option<::std::time::Duration>,
) {
    let mut written = ::std::collections::BTreeSet::new();
    for (metric, span) in [
        (INGESTION_TO_INVOCATION_START_LATENCY_METRIC, Some(to_start)),
        (
            INGESTION_TO_INVOCATION_COMPLETE_LATENCY_METRIC,
            Some(to_complete),
        ),
        (INGESTION_TO_INVOCATION_SUCCESS_LATENCY_METRIC, to_success),
    ] {
        let Some(span) = span else {
            continue;
        };
        append_rule_observation(
            cloudwatch,
            metric,
            bus,
            rule,
            span.as_secs_f64() * MILLISECONDS_PER_SECOND,
            METRIC_UNIT_MILLISECONDS,
            &mut written,
        );
    }
    made_due(cloudwatch, &written, METRIC_UNIT_MILLISECONDS);
}

/// Make the alarms watching the series `written` — each of them holding a
/// datapoint in `unit` — DUE for evaluation, as an ingested datapoint does.
///
/// The one place this service asks CloudWatch for that, so every series it
/// appends to owes the alarms over it the same evaluation: "an alarm cannot tell a
/// service's own metric from one `PutMetricData` ingested", which is what takes an
/// alarm over an `AWS/Events` series out of `INSUFFICIENT_DATA`. One pass over the
/// DISTINCT series rather than one per datapoint: a series is the same series
/// however many observations landed in it.
fn made_due(
    cloudwatch: &mut CloudWatchState,
    written: &::std::collections::BTreeSet<MetricSeriesKey>,
    unit: &str,
) {
    if written.is_empty() {
        return;
    }
    let watched: Vec<_> = written
        .iter()
        .map(
            |key| ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state::WrittenSeries {
                key: key.clone(),
                units: vec![unit.to_string()],
            },
        )
        .collect();
    let at_secs =
        ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state::now_secs();
    cloudwatch.make_alarms_due(&watched, at_secs);
}

/// Append ONE observation of `value` in `unit` to `metric` for the rule `rule` of
/// the bus `bus`.
///
/// The observation is appended to EACH of the dimension sets the namespace is
/// published under ([`dimension_sets`]), because "CloudWatch treats each unique
/// combination of dimensions as a separate metric"
/// (`GetMetricStatistics$Dimensions`): a dimension set nothing is appended to is
/// a series a reader finds no datapoint for at all rather than a zero one.
///
/// The datapoint is appended to the CloudWatch store directly rather than sent
/// through `PutMetricData`: CloudWatch reserves the `AWS/` namespaces for the
/// services that own them ("you should not specify a namespace that begins with
/// `AWS/`", `PutMetricData$Namespace`), so a service's own metric never travels
/// over that API. It goes into the very store `ListMetrics` and
/// `GetMetricStatistics` read, through CloudWatch's own bounded append, so one
/// metric and its reader cannot disagree.
///
/// Every series this appended to is collected into `written` — the identity only,
/// so one series the whole request wrote is one entry — which is what lets a
/// caller make the alarms watching them due in one pass instead of per datapoint.
fn append_rule_observation(
    cloudwatch: &mut CloudWatchState,
    metric: &str,
    bus: &str,
    rule: &str,
    value: f64,
    unit: &str,
    written: &mut ::std::collections::BTreeSet<MetricSeriesKey>,
) {
    use ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state as metrics;

    if !value.is_finite() {
        // An observation that is not a number is said where it is dropped, the
        // way the capacity path below says so: a reading nobody can see reads to
        // a client as a delivery that made none.
        ::tracing::warn!(
            %bus,
            %rule,
            "an EventBridge observation of {metric} was not a finite number, so it was \
             not published"
        );
        return;
    }
    for dimensions in dimension_sets(bus, rule) {
        let key = metrics::MetricKey {
            namespace: METRIC_NAMESPACE.to_string(),
            metric_name: metric.to_string(),
            dimensions,
        };
        // ONE observation, at standard (60-second) storage resolution: a `Sum`
        // over a window is what that window's observations came to and an
        // `Average` is their mean, exactly as a published datapoint of the same
        // series is.
        let datum = metrics::StoredDatum {
            timestamp_secs: metrics::now_secs(),
            sample_count: 1.0,
            sum: value,
            minimum: value,
            maximum: value,
            unit: Some(unit.to_string()),
            storage_resolution: STANDARD_STORAGE_RESOLUTION_SECONDS,
        };
        if cloudwatch.append_datapoints(key.clone(), vec![datum]).is_err() {
            ::tracing::warn!(
                %bus,
                %rule,
                "the CloudWatch store is at capacity; an EventBridge observation \
                 could not be published on {metric}"
            );
            continue;
        }
        written.insert(key);
    }
}

/// The dimension sets EVERY per-rule observation of `AWS/Events` is published
/// under, which is a property of the namespace rather than of one counter.
///
/// Three series, one per level the account's telemetry is read at, because
/// "CloudWatch treats each unique combination of dimensions as a separate metric"
/// (`GetMetricStatistics$Dimensions`) — so a dimension set nothing is appended to
/// is one a reader finds no datapoint for at all, not a zero:
///
/// * no dimension at all, the ACCOUNT level: what every rule of the account came
///   to together, which is the series a dashboard watching "is EventBridge
///   routing and delivering" is built on;
/// * the rule's NAME on its own: that rule wherever it lives, which is the series
///   an alarm on one rule is built on;
/// * the rule's WHOLE identity, the event bus it belongs to together with its
///   name: a rule's identity is its bus plus its name ([`rule_arn`]), so this is
///   what tells two buses' rules of the same name apart.
///
/// They are separate metrics, so one observation is appended to each of them
/// rather than one standing in for the others.
pub(super) fn dimension_sets(
    bus: &str,
    rule: &str,
) -> Vec<::service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state::DimensionSet> {
    let account_level = ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state::DimensionSet::new();
    let by_rule_name = [(RULE_NAME_DIMENSION.to_string(), rule.to_string())]
        .into_iter()
        .collect();
    let whole_identity = [
        (EVENT_BUS_NAME_DIMENSION.to_string(), bus.to_string()),
        (RULE_NAME_DIMENSION.to_string(), rule.to_string()),
    ]
    .into_iter()
    .collect();
    vec![account_level, by_rule_name, whole_identity]
}
