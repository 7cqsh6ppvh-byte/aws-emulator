// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for what the account's EC2 Capacity Manager ENABLEMENT decides about the
//! two reads of it — `GetCapacityManagerAttributes` and `GetCapacityManagerMetricData` —
//! driven over the wire the service actually speaks (`ec2Query`, through
//! [`super::ec2_query`]).
//!
//! The rules under test:
//!
//! 1. OFF: while Capacity Manager is off for the account — one that never enabled it, and one
//!    that disabled it again — it has no configuration, status or data of the feature to
//!    retrieve, so BOTH reads are refused HTTP 400 `CapacityManager.Disabled` with EC2's own
//!    sentence for that condition, and neither reports a member of its result;
//! 2. ON: after `EnableCapacityManager` the attributes read is served, reporting
//!    `CapacityManagerStatus=enabled`, the `OrganizationsAccess` the enable asked for, an
//!    integer `DataExportCount` and an `IngestionStatus` out of the modelled catalog — the
//!    ingestion the enable started, which the clock completes;
//! 3. NO DATA: a metric read of an ENABLED account whose Capacity Manager has ingested no
//!    data for the window asked about is refused HTTP 400
//!    `CapacityManager.DataNotAvailable` with the fixed sentence "Capacity Manager data isn't
//!    available yet. Try again later.", and reports NO datapoint — never a 200 claiming the
//!    account has data of which none fell in that window. What data the account holds is the
//!    same fact the attributes read bounds with its datapoint timestamps, so the two agree:
//!    while it reports no earliest and no latest datapoint, no window holds one;
//! 4. PARAMETERS FIRST: the request's own members are read before the account's state, so a
//!    window that is no window, one that is not a whole number of periods, more metric names
//!    than the request admits, a page size outside the published range and a token this
//!    service did not mint are each refused for themselves — whatever state the account is in;
//! 5. `DryRun` is answered 412 `DryRunOperation` on both reads and changes nothing.
//!
//! Each table's rows differ along what its rule generalises over: the account's history, the
//! Region the read is signed for, the metrics named, the window and the granularity asked
//! about, the grouping and the filter conditions, and the page the request asks for. No row is
//! the specification.

use std::time::{Duration, Instant, SystemTime};

use ec2::ops::types::{INGESTION_STATUS_VALUES, METRIC_VALUES};
use ec2::state::{iso8601_utc, MAX_PAGE_SIZE};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message, indexed};

/// Regions spanning the partitions and the naming shapes a Region name takes: Capacity
/// Manager is enabled "for your account", so no assertion here is a property of one Region.
const REGIONS: [&str; 3] = ["us-west-2", "eu-central-1", "us-gov-west-1"];

/// The code and the whole sentence EC2 answers a read of a feature the account has off.
const DISABLED_CODE: &str = "CapacityManager.Disabled";
const DISABLED_MESSAGE: &str = "Capacity Manager isn't enabled for this account.";

/// The code and the whole sentence EC2 answers a metric read with no ingested data behind it.
/// The sentence interpolates nothing, so every refused window reads the same.
const NO_DATA_CODE: &str = "CapacityManager.DataNotAvailable";
const NO_DATA_MESSAGE: &str = "Capacity Manager data isn't available yet. Try again later.";

/// EC2's answer to an authorized dry run, the status it carries it on, and its whole sentence.
const DRY_RUN_CODE: &str = "DryRunOperation";
const DRY_RUN_STATUS: u16 = 412;
const DRY_RUN_MESSAGE: &str = "Request would have succeeded, but DryRun flag is set.";

/// The status every refusal in this suite is carried on.
const REFUSAL_STATUS: u16 = 400;

/// An hour in seconds — the shortest `Period` the model admits (`Period`, range 3600..) and
/// the unit every window below is written in.
const HOUR: i64 = 60 * 60;

/// The largest number of metric names one metric read admits: "Maximum of 10 metrics per
/// request" (`GetCapacityManagerMetricDataRequest$MetricNames`).
const MAX_METRIC_NAMES: usize = 10;

/// The published bounds of a metric read's page: "Valid range is 1 to 100,000"
/// (`GetCapacityManagerMetricDataRequest$MaxResults`).
const MAX_RESULTS_CEILING: i32 = 100_000;

/// One form field.
fn p(name: &str, value: impl Into<String>) -> (String, String) {
    (name.to_string(), value.into())
}

fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

/// `now` shifted by `seconds`, as the ISO 8601 UTC timestamp the wire carries a timestamp as,
/// measured from the instant `base` — so the two ends of one window are derived from ONE
/// reading of the clock and a case about their difference is never decided by the gap between
/// two readings.
fn timestamp_from(base: SystemTime, seconds: i64) -> String {
    let shift = Duration::from_secs(seconds.unsigned_abs());
    iso8601_utc(if seconds < 0 { base - shift } else { base + shift })
}

/// The form fields of one metric read: the metrics, the window and the granularity.
fn query(metrics: &[&str], start: i64, end: i64, period: i64) -> Vec<(String, String)> {
    let base = SystemTime::now();
    let mut params = indexed("MetricName", metrics);
    params.push(p("StartTime", timestamp_from(base, start)));
    params.push(p("EndTime", timestamp_from(base, end)));
    params.push(p("Period", period.to_string()));
    params
}

/// One `GetCapacityManagerMetricData` call in `region`.
async fn metric_data(
    router: &MultiServiceRouter,
    region: &str,
    params: &[(String, String)],
) -> (u16, String) {
    call(router, region, "GetCapacityManagerMetricData", params).await
}

/// One `GetCapacityManagerAttributes` call in `region`.
async fn attributes(router: &MultiServiceRouter, region: &str) -> (u16, String) {
    call(router, region, "GetCapacityManagerAttributes", &[]).await
}

/// Turn Capacity Manager on for the account in `region`, with whatever the row says about
/// `OrganizationsAccess`.
async fn enable(router: &MultiServiceRouter, case: &str, region: &str, access: Option<bool>) {
    let params: Vec<(String, String)> = access
        .map(|value| vec![p("OrganizationsAccess", if value { "true" } else { "false" })])
        .unwrap_or_default();
    let (status, body) = call(router, region, "EnableCapacityManager", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: EnableCapacityManager must answer HTTP 200, got {status} with body {body}"
    );
}

/// Turn it off again.
async fn disable(router: &MultiServiceRouter, case: &str, region: &str) {
    let (status, body) = call(router, region, "DisableCapacityManager", &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DisableCapacityManager must answer HTTP 200, got {status} with body \
         {body}"
    );
}

/// Assert `body` carries the refusal `code` and `message`, and none of the members either
/// result declares.
fn assert_refused(case: &str, status: u16, body: &str, code: &str, message: &str) {
    assert_eq!(
        status, REFUSAL_STATUS,
        "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
    );
    assert_eq!(
        error_code(body),
        code,
        "case {case:?}: expected {code}, got {body}"
    );
    assert_eq!(
        error_message(body),
        message,
        "case {case:?}: unexpected message in {body}"
    );
    for absent in [
        "capacityManagerStatus",
        "ingestionStatus",
        "earliestDatapointTimestamp",
        "latestDatapointTimestamp",
        "metricDataResultSet",
        "nextToken",
    ] {
        assert!(
            element(body, absent).is_none(),
            "case {case:?}: a refusal must report no {absent}, got {body}"
        );
    }
}

/// Look at the account's attributes again until `wanted` is the `IngestionStatus` it reports,
/// or a deadline far past the service's own transition span passes. Answers the status last
/// seen, so a failing case can name it.
///
/// A poll rather than a wait: it returns as soon as the condition holds, and all the deadline
/// bounds is a hang, so nothing here depends on how fast the host runs.
async fn poll_ingestion_status(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    wanted: &str,
) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut last = None;
    while Instant::now() < deadline {
        let (status, body) = attributes(router, region).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from the attributes read, got {status} with body \
             {body}"
        );
        last = element(&body, "ingestionStatus");
        if last.as_deref() == Some(wanted) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    last
}

// ---------------------------------------------------------------------------
// RULE 1: an account with Capacity Manager off has nothing of it to read
// ---------------------------------------------------------------------------

/// Both reads are refused `CapacityManager.Disabled` while the account has the feature off —
/// whatever brought it there, and whichever Region the read is signed for.
#[tokio::test]
async fn both_capacity_manager_reads_are_refused_while_the_account_has_it_off() {
    // (case, the history behind the account)
    let histories: [(&str, &[Option<bool>], bool); 4] = [
        ("an account that never enabled Capacity Manager", &[], false),
        ("an account that enabled and disabled it", &[None], true),
        (
            "an account that enabled it for the organization and disabled it",
            &[Some(true)],
            true,
        ),
        (
            "an account that enabled it twice and disabled it",
            &[Some(true), Some(false)],
            true,
        ),
    ];

    for (case, enables, disabled) in histories {
        for region in REGIONS {
            let router = emulator();
            let case = format!("{case}, read in {region}");
            for access in enables {
                enable(&router, &case, REGIONS[0], *access).await;
            }
            if disabled {
                disable(&router, &case, REGIONS[0]).await;
            }

            let (status, body) = attributes(&router, region).await;
            assert_refused(&case, status, &body, DISABLED_CODE, DISABLED_MESSAGE);

            // The metric read is refused for the same condition rather than for its window:
            // there are no capacity analytics for the account at all.
            let (status, body) =
                metric_data(&router, region, &query(&[METRIC_VALUES[0]], -HOUR, 0, HOUR)).await;
            assert_refused(&case, status, &body, DISABLED_CODE, DISABLED_MESSAGE);

            // Reading twice is refused twice: neither read enables anything.
            let (status, body) = attributes(&router, region).await;
            assert_refused(&case, status, &body, DISABLED_CODE, DISABLED_MESSAGE);
        }
    }
}

// ---------------------------------------------------------------------------
// RULE 2: the enable is what the attributes read then reports
// ---------------------------------------------------------------------------

/// After the enable the attributes read is SERVED, and every member it reports is the account's
/// own: the status, the flag the enable asked for, a count of the account's data exports and
/// the status of the ingestion the enable started.
#[tokio::test]
async fn the_enable_is_what_the_attributes_read_reports() {
    // (case, what the enable says about OrganizationsAccess, the flag it must record)
    let rows: [(&str, Option<bool>, &str); 3] = [
        ("an enable saying nothing about Organizations access", None, "false"),
        ("an enable asking against it", Some(false), "false"),
        ("an enable asking for it", Some(true), "true"),
    ];

    for (case, access, expected_access) in rows {
        for region in REGIONS {
            let router = emulator();
            let case = format!("{case}, read in {region}");
            enable(&router, &case, REGIONS[0], access).await;

            let (status, body) = attributes(&router, region).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 once the account has it on, got {status} with \
                 body {body}"
            );
            assert_eq!(
                element(&body, "capacityManagerStatus").as_deref(),
                Some("enabled"),
                "case {case:?}: expected the status enabled, got {body}"
            );
            assert_eq!(
                element(&body, "organizationsAccess").as_deref(),
                Some(expected_access),
                "case {case:?}: expected organizationsAccess {expected_access:?}, got {body}"
            );
            let count = element(&body, "dataExportCount");
            assert!(
                count
                    .as_deref()
                    .and_then(|text| text.parse::<i32>().ok())
                    .is_some_and(|count| count >= 0),
                "case {case:?}: expected dataExportCount as a non-negative integer, got {count:?}"
            );
            let ingestion = element(&body, "ingestionStatus");
            assert!(
                ingestion
                    .as_deref()
                    .is_some_and(|word| INGESTION_STATUS_VALUES.contains(&word)),
                "case {case:?}: expected an IngestionStatus out of {INGESTION_STATUS_VALUES:?}, \
                 got {ingestion:?}"
            );

            // The ingestion the enable started is the clock's to complete, and the status
            // settles there without anybody enabling anything again.
            let settled = poll_ingestion_status(&router, &case, region, "ingestion-complete").await;
            assert_eq!(
                settled.as_deref(),
                Some("ingestion-complete"),
                "case {case:?}: expected the ingestion to reach ingestion-complete, got \
                 {settled:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// RULE 3: an enabled account with no ingested data has no datapoint to report
// ---------------------------------------------------------------------------

/// A metric read of an enabled account is refused `CapacityManager.DataNotAvailable` and
/// reports no datapoint, whatever it asks about — and the attributes read agrees, naming no
/// earliest and no latest datapoint for the account.
#[tokio::test]
async fn a_metric_read_with_no_ingested_data_is_refused_and_reports_no_datapoint() {
    // The rows differ along everything the read can ask about: which metrics (one of each
    // subject the catalog measures, and the published maximum of them at once), the window
    // (the hour around now, a day in the past, a week), and the granularity.
    let many: Vec<&str> = METRIC_VALUES.iter().copied().take(MAX_METRIC_NAMES).collect();
    let rows: Vec<(&str, Vec<&str>, i64, i64, i64)> = vec![
        (
            "one reservation metric over the last hour",
            vec!["reservation-total-count"],
            -HOUR,
            0,
            HOUR,
        ),
        (
            "one Spot metric over the day before this one",
            vec!["spot-total-usage-hrs-inst"],
            -48 * HOUR,
            -24 * HOUR,
            24 * HOUR,
        ),
        (
            "two metrics of different subjects over a week, by the day",
            vec!["unreserved-total-usage-hrs-inst", "reserved-total-usage-hrs-inst"],
            -7 * 24 * HOUR,
            0,
            24 * HOUR,
        ),
        (
            "as many metrics as the request admits over two hours",
            many,
            -2 * HOUR,
            0,
            HOUR,
        ),
    ];

    for (case, metrics, start, end, period) in rows {
        // Grouped and filtered as well as plain: neither changes that the account has no data.
        for grouping in [Vec::new(), vec!["instance-family"], vec!["account-id", "instance-type"]] {
            let case = format!("{case}, grouped by {grouping:?}");
            let router = emulator();
            enable(&router, &case, REGIONS[0], None).await;

            let mut params = query(&metrics, start, end, period);
            params.extend(indexed("GroupBy", &grouping));
            params.push(p("FilterBy.1.DimensionCondition.Dimension", "instance-type"));
            params.push(p("FilterBy.1.DimensionCondition.Comparison", "equals"));
            params.push(p("FilterBy.1.DimensionCondition.Value.1", "m5.large"));

            let (status, body) = metric_data(&router, REGIONS[0], &params).await;
            assert_refused(&case, status, &body, NO_DATA_CODE, NO_DATA_MESSAGE);

            // The attributes read is the account's own account of what data it holds, and it
            // names no datapoint — which is exactly why the read above has none to report.
            let (status, body) = attributes(&router, REGIONS[0]).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from the attributes read, got {status} with \
                 body {body}"
            );
            for absent in ["earliestDatapointTimestamp", "latestDatapointTimestamp"] {
                assert!(
                    element(&body, absent).is_none(),
                    "case {case:?}: expected no {absent} while the account holds no datapoint, \
                     got {body}"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// RULE 4: the request's own members are read before the account's state
// ---------------------------------------------------------------------------

/// One row of the refusal table: the case, the form fields the request carries, and the code
/// it is refused with.
type RefusalRow = (&'static str, Vec<(String, String)>, &'static str);

/// Each row is a request whose own members cannot be served, refused for ITSELF — with the
/// account's Capacity Manager both off and on, so the order is an order and not a side effect
/// of the account's state.
#[tokio::test]
async fn a_request_that_cannot_be_served_is_refused_for_its_own_members() {
    // (case, the form fields, the code the refusal carries)
    let rows: Vec<RefusalRow> = vec![
        (
            "a window whose end does not follow its start",
            query(&["reservation-total-count"], 0, -HOUR, HOUR),
            "InvalidParameterValue",
        ),
        (
            "a window of no length at all",
            query(&["reservation-total-count"], 0, 0, HOUR),
            "InvalidParameterValue",
        ),
        (
            "a window that is not a whole number of periods",
            query(&["reservation-total-count"], -(HOUR + 60), 0, HOUR),
            "InvalidParameterValue",
        ),
        (
            "no metric at all",
            {
                let mut params = query(&[], -HOUR, 0, HOUR);
                params.retain(|(name, _)| !name.starts_with("MetricName"));
                params
            },
            "MissingParameter",
        ),
        (
            "one metric more than the request admits",
            {
                let named: Vec<&str> = METRIC_VALUES
                    .iter()
                    .copied()
                    .take(MAX_METRIC_NAMES + 1)
                    .collect();
                query(&named, -HOUR, 0, HOUR)
            },
            "InvalidParameterValue",
        ),
        (
            "a page of no results",
            {
                let mut params = query(&["reservation-total-count"], -HOUR, 0, HOUR);
                params.push(p("MaxResults", "0"));
                params
            },
            "InvalidParameterValue",
        ),
        (
            "a page past the published ceiling",
            {
                let mut params = query(&["reservation-total-count"], -HOUR, 0, HOUR);
                params.push(p("MaxResults", (MAX_RESULTS_CEILING + 1).to_string()));
                params
            },
            "InvalidParameterValue",
        ),
        (
            "a token this service did not mint",
            {
                let mut params = query(&["reservation-total-count"], -HOUR, 0, HOUR);
                params.push(p("NextToken", "not-a-token-of-this-service"));
                params
            },
            "InvalidPaginationToken",
        ),
        (
            "a filter condition naming no dimension",
            {
                let mut params = query(&["reservation-total-count"], -HOUR, 0, HOUR);
                params.push(p("FilterBy.1.DimensionCondition.Comparison", "equals"));
                params.push(p("FilterBy.1.DimensionCondition.Value.1", "m5.large"));
                params
            },
            "MissingParameter",
        ),
        (
            "a filter condition naming no value to compare against",
            {
                let mut params = query(&["reservation-total-count"], -HOUR, 0, HOUR);
                params.push(p("FilterBy.1.DimensionCondition.Dimension", "instance-type"));
                params.push(p("FilterBy.1.DimensionCondition.Comparison", "equals"));
                params
            },
            "MissingParameter",
        ),
    ];

    for (case, params, code) in rows {
        for enabled in [false, true] {
            let case = format!("{case}, Capacity Manager enabled={enabled}");
            let router = emulator();
            if enabled {
                enable(&router, &case, REGIONS[0], None).await;
            }
            let (status, body) = metric_data(&router, REGIONS[0], &params).await;
            assert_eq!(
                status, REFUSAL_STATUS,
                "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
            );
            assert_eq!(
                error_code(&body),
                code,
                "case {case:?}: expected {code}, got {body}"
            );
            assert!(
                element(&body, "metricDataResultSet").is_none(),
                "case {case:?}: a refusal must report no datapoint, got {body}"
            );
        }
    }

    // A page size INSIDE the published range is not what the read is refused for: with the
    // account enabled it reaches the data gate and is answered for the data instead.
    let router = emulator();
    enable(&router, "a page size inside the range", REGIONS[0], None).await;
    for max_results in [1, i32::try_from(MAX_PAGE_SIZE).unwrap_or(i32::MAX), MAX_RESULTS_CEILING] {
        let case = format!("a page of {max_results} results");
        let mut params = query(&["reservation-total-count"], -HOUR, 0, HOUR);
        params.push(p("MaxResults", max_results.to_string()));
        let (status, body) = metric_data(&router, REGIONS[0], &params).await;
        assert_refused(&case, status, &body, NO_DATA_CODE, NO_DATA_MESSAGE);
    }
}

// ---------------------------------------------------------------------------
// RULE 5: a dry run of either read performs nothing
// ---------------------------------------------------------------------------

/// A `DryRun` of either read is answered `DryRunOperation` whatever state the account is in,
/// and leaves that state exactly where it was.
#[tokio::test]
async fn a_dry_run_of_either_read_changes_nothing() {
    for enabled in [false, true] {
        let case = format!("a dry run with Capacity Manager enabled={enabled}");
        let router = emulator();
        if enabled {
            enable(&router, &case, REGIONS[0], Some(true)).await;
        }

        let mut metric_params = query(&["reservation-total-count"], -HOUR, 0, HOUR);
        metric_params.push(p("DryRun", "true"));
        for (action, params) in [
            ("GetCapacityManagerAttributes", vec![p("DryRun", "true")]),
            ("GetCapacityManagerMetricData", metric_params),
        ] {
            let case = format!("{case}, {action}");
            let (status, body) = call(&router, REGIONS[0], action, &params).await;
            assert_eq!(
                status, DRY_RUN_STATUS,
                "case {case:?}: expected HTTP {DRY_RUN_STATUS}, got {status} with body {body}"
            );
            assert_eq!(
                error_code(&body),
                DRY_RUN_CODE,
                "case {case:?}: expected {DRY_RUN_CODE}, got {body}"
            );
            assert_eq!(
                error_message(&body),
                DRY_RUN_MESSAGE,
                "case {case:?}: unexpected message in {body}"
            );
        }

        // The account is where it was: a dry run neither enables the feature nor turns it off.
        let (status, body) = attributes(&router, REGIONS[0]).await;
        if enabled {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the enabled account still readable, got {status} with \
                 body {body}"
            );
            assert_eq!(
                element(&body, "capacityManagerStatus").as_deref(),
                Some("enabled"),
                "case {case:?}: expected the status still enabled, got {body}"
            );
        } else {
            assert_refused(&case, status, &body, DISABLED_CODE, DISABLED_MESSAGE);
        }
    }
}
