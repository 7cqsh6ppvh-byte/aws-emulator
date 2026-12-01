// SPDX-License-Identifier: CC0-1.0

//! WHEN an instance's `AWS/EC2` series becomes readable at all: the FIRST reading of it, and what
//! a termination and a monitoring switch then do to the two series a client compares.
//!
//! THE RULE: the window a series became MEASURABLE on an instance inside is a PARTIAL window of
//! that series — what there is to measure of it is what happened between the instant the series
//! became measurable and the instant the reading is taken — so the reading of it is owed as soon as
//! the series is measurable, stamped with that window's own start like every other reading ("The
//! time stamp used for the data point", `Datapoint$Timestamp`), rather than a whole period later. A
//! quantity measured ON the guest is measurable as soon as that guest is up, which the instance
//! reporting `running` is, while a status check is measurable only once it has reached a VERDICT —
//! "it can take a few minutes for the instance to pass its status checks" (Amazon EC2 User Guide,
//! status checks) — so each case waits for the CONDITION its series needs, asked of the service
//! itself, and then reads ONCE. A client that has just launched an instance can therefore read its
//! series at once, at whichever cadence the instance's monitoring state selects — one minute for the
//! status-check metrics in either state and for everything else while detailed monitoring is on
//! ("Detailed monitoring | You can get metrics in 1-minute periods"), five minutes for the guest
//! measurements while it is off ("All other metrics are available in 5-minute periods"; Amazon EC2
//! User Guide, instance monitoring). Every LATER window of the same series is whole, so from the
//! second reading on the series advances one window per period, one period behind the clock — which
//! the sibling suite [`super::instance_metric_elapsed_periods`] pins, and which this suite
//! therefore does not restate.
//!
//! Only a RUNNING instance is being measured, so an instance that has been taken away publishes
//! nothing further, while the readings taken before it went away stay readable: the metric history
//! of an instance outlives the instance.
//!
//! The rows span what the rule generalises over: the monitoring state (basic and detailed), the
//! cadence class (a guest measurement, whose period that state selects, and a status check, whose
//! period it does not), the metric and the unit each is measured in, and the period each is
//! published at. The second case spans the other half of the rule over the pair of instances a
//! client compares — one terminated, one switched to detailed monitoring — and asserts the refusal
//! the terminated one answers the switch with.
//!
//! The harness is the publication suite's ([`super::instance_metric_publication`]): Amazon
//! CloudWatch mounted BESIDE Amazon EC2 on one engine, as the assembled router mounts them, and
//! every datapoint read back through CloudWatch's own `GetMetricStatistics` at `Period=60`, so
//! each published window is visible on its own. Nothing here waits for a period to pass: the first
//! reading is owed at once, and the span after the monitoring switch is driven by advancing the
//! sampler's own clock.

use std::time::{Duration, Instant};

use super::ec2_query;
use super::instance_metric_publication::{
    datapoints, ec2_ok, emulator, launch, now_secs, p, poll_until_reported, sample_minutes,
    span_base, Datapoint, FIVE_MINUTES, MINUTE,
};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// How long a poll keeps asking for a condition before giving up.
///
/// Generous: every condition waited for here is owed within seconds of the launch, so this is many
/// times the work and still lets a broken case fail rather than hang.
const VERDICT_DEADLINE: Duration = Duration::from_secs(90);

/// The `SummaryStatus` values that ARE a verdict of a status check: a check reports `ok` for the
/// "0 (passed)" of "0 (passed) or 1 (failed)" and `impaired` for its "1 (failed)", while
/// `initializing` and `not-applicable` are no verdict at all (`DescribeInstanceStatus`'s
/// `SummaryStatus`, and Amazon EC2 User Guide, "Status check metrics").
const CHECK_VERDICTS: [&str; 2] = ["ok", "impaired"];

/// How long a poll waits between asks.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How far back of the current window every read opens, in seconds: several periods of the longest
/// cadence, so a reading stamped earlier than the rule allows is INSIDE the window a case reads and
/// is caught rather than hidden by it.
const READ_FROM: i64 = 6 * FIVE_MINUTES;

/// How far past the current instant every read closes, in seconds: past any stamp the publisher
/// could have reached, so a reading stamped in the future is caught too.
const READ_PAST: i64 = 2 * FIVE_MINUTES;

/// Which monitoring state a row's instance publishes under, which is what selects the period of its
/// guest measurements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Monitoring {
    /// Detailed monitoring off, which is what a launch that says nothing about it leaves.
    Basic,
    /// Detailed monitoring on, which is what `MonitorInstances` leaves.
    Detailed,
}

/// One row of the table: a metric, the unit it is measured in, the twin it is read of and the
/// period one of its readings measures under that twin's monitoring state.
///
/// The catalog, the units and the two cadences come from the metrics Amazon EC2 documents for one
/// INSTANCE (Amazon EC2 User Guide, "Instance metrics" and "Status check metrics") and from the
/// monitoring sentences the module docs quote; they are documented metrics rather than Smithy
/// shapes, so there is no model member to read them from.
struct Row {
    /// What the row is called in a failure.
    case: &'static str,
    /// Which twin the series is read of.
    monitoring: Monitoring,
    /// The `MetricName` the series is published under.
    metric: &'static str,
    /// The `StandardUnit` its datapoints must carry.
    unit: &'static str,
    /// The period one of its readings measures, in seconds.
    period: i64,
}

/// The rows this suite drives: the CPU series a client sizes an alarm off under both monitoring
/// states, three more guest measurements in the other units of the catalog, and a status check of
/// each twin, whose minute period the monitoring state does not select.
const ROWS: &[Row] = &[
    Row {
        case: "the CPU series of the basic twin",
        monitoring: Monitoring::Basic,
        metric: "CPUUtilization",
        unit: "Percent",
        period: FIVE_MINUTES,
    },
    Row {
        case: "the CPU series of the detailed twin",
        monitoring: Monitoring::Detailed,
        metric: "CPUUtilization",
        unit: "Percent",
        period: MINUTE,
    },
    Row {
        case: "a byte count of the basic twin",
        monitoring: Monitoring::Basic,
        metric: "NetworkIn",
        unit: "Bytes",
        period: FIVE_MINUTES,
    },
    Row {
        case: "an operation count of the basic twin",
        monitoring: Monitoring::Basic,
        metric: "DiskWriteOps",
        unit: "Count",
        period: FIVE_MINUTES,
    },
    Row {
        case: "a byte count of the detailed twin",
        monitoring: Monitoring::Detailed,
        metric: "DiskWriteBytes",
        unit: "Bytes",
        period: MINUTE,
    },
    Row {
        case: "a status check of the basic twin",
        monitoring: Monitoring::Basic,
        metric: "StatusCheckFailed_System",
        unit: "Count",
        period: MINUTE,
    },
    Row {
        case: "a status check of the detailed twin",
        monitoring: Monitoring::Detailed,
        metric: "StatusCheckFailed_Instance",
        unit: "Count",
        period: MINUTE,
    },
];

/// The metric the cadence comparison of the second case is made on, with its unit.
const COMPARED: (&str, &str) = ("CPUUtilization", "Percent");

/// How many minutes of the sampler's clock the span after the monitoring switch covers.
const SPAN_MINUTES: i64 = 8;

/// The fewest readings the switched twin must carry over that span for a client to call it
/// detailed monitoring: more than the one a 5-minute period would owe over the same minutes.
const DETAILED_MINIMUM: usize = 3;

/// The start of the `period`-wide window `at` falls in, computed here rather than imported so the
/// expected grid is this suite's own.
fn window_start(at: i64, period: i64) -> i64 {
    at - at.rem_euclid(period)
}

/// Every datapoint of `metric` for `instance_id` around the wall clock, oldest first.
async fn series(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    instance_id: &str,
    metric: &str,
) -> Vec<Datapoint> {
    let now = now_secs();
    datapoints(router, case, instance_id, metric, now - READ_FROM, now + READ_PAST).await
}

/// The `(system status, instance status)` `DescribeInstanceStatus` reports for one instance, each
/// as its `SummaryStatus`, or empty strings for an instance the answer carries no status for.
///
/// The same read the sibling suite [`super::instance_metric_series_window`] waits on a verdict
/// through, asked here of the two twins this suite launches.
async fn reported_check_statuses(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    instance_id: &str,
) -> (String, String) {
    let body = ec2_ok(
        router,
        case,
        "DescribeInstanceStatus",
        &[p("InstanceId.1", instance_id)],
    )
    .await;
    let parsed = super::wire::document(case, &body);
    let Some(item) = parsed.descendants().find(|node| {
        node.is_element()
            && super::wire::child_text(*node, "instanceId").as_deref() == Some(instance_id)
    }) else {
        return (String::new(), String::new());
    };
    let summary_status = |name: &str| {
        super::wire::child(item, name)
            .and_then(|summary| super::wire::child_text(summary, "status"))
            .unwrap_or_default()
    };
    (
        summary_status("systemStatus"),
        summary_status("instanceStatus"),
    )
}

/// Look again until `instance_id` reports a VERDICT for both of its status checks, or
/// [`VERDICT_DEADLINE`] has passed — waiting for the CONDITION a status-check series needs to be
/// measurable at all rather than for a span of time.
async fn poll_until_a_verdict(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    instance_id: &str,
) {
    let deadline = Instant::now() + VERDICT_DEADLINE;
    loop {
        let (system, instance) = reported_check_statuses(router, case, instance_id).await;
        if CHECK_VERDICTS.contains(&system.as_str()) && CHECK_VERDICTS.contains(&instance.as_str())
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: waited for the status checks of {instance_id} to reach a verdict and \
             they reported ({system:?}, {instance:?})"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Rule: the first reading of an instance's series is owed as soon as that series is measurable on
/// it — so every metric of the catalog is readable straight after the launch, stamped on the grid of
/// the period the instance's monitoring state selects for it and never with an instant the clock has
/// not reached.
#[tokio::test]
async fn the_first_reading_of_a_series_is_owed_as_soon_as_it_is_measurable() {
    let case = "two instances from one launch, one of them monitored";
    let (router, _engine) = emulator();
    let ids = launch(&router, case, 2).await;
    let (basic, detailed) = (ids[0].clone(), ids[1].clone());
    ec2_ok(
        &router,
        case,
        "MonitorInstances",
        &[p("InstanceId.1", detailed.clone())],
    )
    .await;
    // Both twins are RUNNING and settled in the monitoring state they publish under before
    // anything is read, so each row's cadence is the one its own state selects.
    poll_until_reported(&router, case, &basic, "running", "disabled").await;
    poll_until_reported(&router, case, &detailed, "running", "enabled").await;
    // A status check is measurable only once it has reached a verdict, which is a condition of the
    // instance rather than of the series: it is waited for HERE, so that every row below is one
    // single read of a series that is already measurable.
    poll_until_a_verdict(&router, case, &basic).await;
    poll_until_a_verdict(&router, case, &detailed).await;

    for row in ROWS {
        let instance_id = match row.monitoring {
            Monitoring::Basic => &basic,
            Monitoring::Detailed => &detailed,
        };
        let case = format!("{} read straight after the launch", row.case);
        // ONE read, whichever cadence class the row is: the reading of the window this series
        // became measurable inside is owed by the time this read is served, so one look is the
        // whole assertion and no case waits for a window to close.
        let readings = series(&router, &case, instance_id, row.metric).await;
        assert!(
            !readings.is_empty(),
            "case {case:?}: the window this series became measurable on {instance_id} inside owes \
             its reading as soon as the series is measurable, so {} carries one by the time this \
             read is served",
            row.metric
        );
        let now = now_secs();
        for reading in &readings {
            assert_eq!(
                reading.at.rem_euclid(row.period),
                0,
                "case {case:?}: a reading is of one whole {}-second window, so it is stamped on \
                 that period's own grid, got {reading:?}",
                row.period
            );
            assert!(
                reading.at <= now,
                "case {case:?}: a reading is stamped with the instant its window begins, so that \
                 instant has passed by now ({now}), got {reading:?}"
            );
            assert_eq!(
                reading.unit, row.unit,
                "case {case:?}: expected the unit {:?}, got {reading:?}",
                row.unit
            );
            assert_eq!(
                reading.sample_count, 1.0,
                "case {case:?}: one reading is taken of one instance per window, got {reading:?}"
            );
        }
        // The reading the rule owes is of a window the series is measurable IN or was just
        // measurable in, not of one a whole period back: the series reaches the clock rather than
        // trailing a period of its own cadence behind where the launch left it.
        let newest = readings
            .last()
            .expect("a non-empty series has a newest reading")
            .at;
        let earliest_allowed = window_start(now, row.period) - row.period;
        assert!(
            newest >= earliest_allowed,
            "case {case:?}: the first reading is of the window this series became measurable \
             inside, so at {now} the newest stamp is no older than {earliest_allowed}, got \
             {readings:?}"
        );
    }
}

/// Rule, over the pair a client compares: the instance that has been taken away publishes nothing
/// further while every reading taken before it went away stays readable, and the switch it refuses
/// (`InvalidState`, with the fixed sentence that names nothing of the request) leaves its monitoring
/// state where it was — while the identical call on its running twin is served and shortens that
/// twin's publication period to one minute, stamps off the 5-minute grid included.
#[tokio::test]
async fn a_terminated_instance_keeps_its_readings_while_its_twin_switches_cadence() {
    let case = "twins from one launch, one terminated and one monitored";
    let (metric, unit) = COMPARED;
    let (router, engine) = emulator();
    let ids = launch(&router, case, 2).await;
    let (doomed, live) = (ids[0].clone(), ids[1].clone());
    poll_until_reported(&router, case, &doomed, "running", "disabled").await;
    poll_until_reported(&router, case, &live, "running", "disabled").await;

    // The series of the instance about to be taken away, which exists before anything is taken
    // away: the readings that must outlive it.
    let before = series(&router, case, &doomed, metric).await;
    assert!(
        !before.is_empty(),
        "case {case:?}: the window {doomed} came up inside owes its reading as soon as the guest \
         is up, so {metric} carries one before the instance is terminated"
    );

    ec2_ok(
        &router,
        case,
        "TerminateInstances",
        &[p("InstanceId.1", doomed.clone())],
    )
    .await;
    poll_until_reported(&router, case, &doomed, "terminated", "disabled").await;
    let terminated_at = now_secs();

    // The refusal: an instance whose lifecycle state has nothing running to monitor is refused
    // `InvalidState` with the sentence that interpolates nothing at all.
    let (status, body) = ec2_query::call(
        &router,
        REGION,
        "MonitorInstances",
        &[p("InstanceId.1", doomed.clone())],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 from MonitorInstances on a terminated instance, got \
         {status} with body {body}"
    );
    let code = ec2_query::error_code(&body);
    assert_eq!(
        code, "InvalidState",
        "case {case:?}: expected the code InvalidState, got {code:?} in {body}"
    );
    let message = ec2_query::error_message(&body);
    assert_eq!(
        message, "Instance is not in a supported state.",
        "case {case:?}: expected the fixed sentence, got {message:?}"
    );
    // And the refusal moved nothing: the instance it named still reports the monitoring state it
    // had, as does the twin the call did not name.
    poll_until_reported(&router, case, &doomed, "terminated", "disabled").await;
    poll_until_reported(&router, case, &live, "running", "disabled").await;

    // The positive control, which is the same request on the twin that is up.
    let served = ec2_ok(
        &router,
        case,
        "MonitorInstances",
        &[p("InstanceId.1", live.clone())],
    )
    .await;
    let reported = ec2_query::elements(&served, "state");
    assert_eq!(
        reported,
        vec!["pending".to_string()],
        "case {case:?}: MonitorInstances reports the transient state of the instance it acted on, \
         got {reported:?} in {served}"
    );
    poll_until_reported(&router, case, &live, "running", "enabled").await;

    // A span of minutes after the switch, driven by advancing the sampler's own clock rather than
    // by waiting for them to pass.
    let base = span_base(0);
    sample_minutes(&engine, base, 0..SPAN_MINUTES);
    let span_end = base + SPAN_MINUTES * MINUTE;
    let switched = datapoints(&router, case, &live, metric, base, span_end).await;
    assert!(
        switched.len() >= DETAILED_MINIMUM,
        "case {case:?}: detailed monitoring publishes every minute, so the span [{base}, \
         {span_end}) holds at least {DETAILED_MINIMUM} readings of {live}, got {switched:?}"
    );
    assert!(
        switched
            .iter()
            .any(|reading| reading.at.rem_euclid(FIVE_MINUTES) != 0),
        "case {case:?}: a 1-minute window begins off the {FIVE_MINUTES}-second grid, so some stamp \
         of {live} is off it, got {switched:?}"
    );
    for reading in &switched {
        assert_eq!(
            reading.at.rem_euclid(MINUTE),
            0,
            "case {case:?}: a 1-minute window begins on a whole minute, got {reading:?}"
        );
        assert_eq!(
            reading.unit, unit,
            "case {case:?}: expected the unit {unit:?}, got {reading:?}"
        );
    }

    // The instance that was taken away is measured by nothing: not one reading of the same span,
    // however often the sampler looked at the store.
    let gone = datapoints(&router, case, &doomed, metric, base, span_end).await;
    assert!(
        gone.is_empty(),
        "case {case:?}: a terminated instance publishes nothing further, so the span [{base}, \
         {span_end}) holds no reading of {doomed}, got {gone:?}"
    );

    // And its own history outlived it: every reading it had taken is still readable, and none of
    // them is of a window that begins at or after the instant it was taken away.
    let after = series(&router, case, &doomed, metric).await;
    for reading in &before {
        assert!(
            after.contains(reading),
            "case {case:?}: the readings taken before {doomed} was terminated stay readable, and \
             {reading:?} is not in {after:?}"
        );
    }
    for reading in &after {
        assert!(
            reading.at < terminated_at,
            "case {case:?}: no window beginning at or after the termination ({terminated_at}) is a \
             reading of {doomed}, got {reading:?}"
        );
    }
}
