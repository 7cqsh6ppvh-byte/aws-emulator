// SPDX-License-Identifier: CC0-1.0

//! The default-quota rows the `aoss`, `application-signals`, `aws-mcp`, `chime` and
//! `monitoring` catalogs publish for the capacity, policy-count, SLO, per-tool, per-API
//! and burst planes that had no row of their own, over the wire.
//!
//! THE RULE: for a `ServiceCode`, `ListAWSDefaultServiceQuotas` reports one row per quota
//! AWS publishes for that service, keyed on the `QuotaCode` AWS mints for the quota and
//! carrying every member published UNDER THAT CODE — the quota name as AWS words it, its
//! default value, its unit, its adjustability, whether it is counted account-wide, the
//! window it is measured over, the `AWS/Usage` series its usage is read from and its
//! published sentence — and `GetAWSDefaultServiceQuota` resolves exactly that record for
//! the pair. A quota AWS publishes is therefore discoverable, under its own code, through
//! the listing and through the single read alike.
//!
//! The table spans what the rule generalises over rather than one recorded row: five
//! service codes; `Unit` `Count/Second` beside the unitless `None`; default values from 10
//! to 1700; rows AWS publishes as adjustable beside rows it publishes as fixed; rows with a
//! one-second rate window and rows with no window at all; `AWS/Usage` `CallCount` rows
//! beside unmetered ones; and three classes of published name (a plane's own phrase, the
//! `Rate of <Api> requests` form and the SDK-prefixed `<plane> - <Api> API …` form). Two
//! rows (`aoss/L-92280D4D` and `monitoring/L-5E141212`) are quotas this suite's issue never
//! cited, so the rule is asserted past the cited cases, and two of the assertions below
//! walk the WHOLE catalog of each service rather than the table.
//!
//! SOURCE for every expectation: the recorded `ListAWSDefaultServiceQuotas` response of
//! each of these service codes — AWS's published default-quota data for the code (what
//! `aws service-quotas list-aws-default-service-quotas --service-code <code>` reports),
//! which is the source the row tables in `src/state/quota_rows/` carry and whose per-row
//! citations live in those modules' doc comments. Three expectations are CLASS-DERIVED
//! rather than recorded, and each says so where it is written: the value of
//! `aoss/L-B0736F4C` and of `chime/L-1AB05505` (the figure the sourced sibling of each
//! row's own plane publishes) and the sentence of `chime/L-AC1D2091` (the voice this
//! service words its concurrency planes with). They move with the row tables the day their
//! own figure is sourced.
//!
//! The harness (`client`, `emulator`, `default_quotas`, `walk_pages`) is the one
//! `quota_workflow.rs` owns.

use serde_json::{json, Value};

use crate::quota_workflow::{client, default_quotas as defaults, emulator, walk_pages};

/// One quota AWS publishes, with every member published under its code.
struct Row {
    service_code: &'static str,
    /// The display name the inventory gives the code, which every row of the service
    /// repeats as its `ServiceName`.
    service_name: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    description: &'static str,
    /// `(PeriodValue, PeriodUnit)` where AWS publishes a window for the quota; `None`
    /// where it publishes none.
    period: Option<(i64, &'static str)>,
    /// `(MetricName, Service, Resource, Type)` of the `AWS/Usage` series the quota's usage
    /// is read from, for a metered row; `None` for a row AWS publishes no series for.
    metric: Option<(&'static str, &'static str, &'static str, &'static str)>,
}

/// The rows this suite pins.
const ROWS: &[Row] = &[
    // aoss — the ACCOUNT capacity planes: the default ceiling one workload starts at and
    // the maximum the same workload may be raised to, both measured in OpenSearch Compute
    // Units and published as fixed, which is what keeps the two classes' sentences apart.
    Row {
        service_code: "aoss",
        service_name: "Amazon OpenSearch Serverless",
        quota_code: "L-4E98D4EB",
        quota_name: "Default search MAX OCU setting",
        value: 10.0,
        unit: "None",
        adjustable: false,
        description: "The default search capacity per account, in OpenSearch Compute Units \
                      (OCUs).",
        period: None,
        metric: None,
    },
    Row {
        service_code: "aoss",
        service_name: "Amazon OpenSearch Serverless",
        quota_code: "L-B813BFF3",
        quota_name: "Maximum indexing capacity (OCUs)",
        value: 1_700.0,
        unit: "None",
        adjustable: false,
        description: "The maximum indexing capacity per account, in OpenSearch Compute Units \
                      (OCUs).",
        period: None,
        metric: None,
    },
    // CLASS-DERIVED: the 1700 of this row is the sourced indexing ceiling of the same
    // account plane, not a recorded figure of its own (see `src/state/quota_rows/aoss.rs`).
    Row {
        service_code: "aoss",
        service_name: "Amazon OpenSearch Serverless",
        quota_code: "L-B0736F4C",
        quota_name: "Maximum search capacity (OCUs)",
        value: 1_700.0,
        unit: "None",
        adjustable: false,
        description: "The maximum search capacity per account, in OpenSearch Compute Units \
                      (OCUs).",
        period: None,
        metric: None,
    },
    // The same service's POLICY-COUNT planes, one row per kind of policy: three rows of one
    // class whose limits differ per kind, the network-policy row being one this suite's
    // issue never cited.
    Row {
        service_code: "aoss",
        service_name: "Amazon OpenSearch Serverless",
        quota_code: "L-3EDA8079",
        quota_name: "Encryption policies per region",
        value: 150.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of encryption policies per account per region.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "aoss",
        service_name: "Amazon OpenSearch Serverless",
        quota_code: "L-C3AEE11F",
        quota_name: "Data access policies per region",
        value: 500.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of data access policies per account per region.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "aoss",
        service_name: "Amazon OpenSearch Serverless",
        quota_code: "L-92280D4D",
        quota_name: "Network policies per region",
        value: 500.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of network policies per account per region.",
        period: None,
        metric: None,
    },
    // application-signals — the SLO plane of one service: a plain count, published as
    // adjustable and with neither a window nor a series, beside two per-API rates of the
    // same catalog that carry both.
    Row {
        service_code: "application-signals",
        service_name: "Amazon CloudWatch Application Signals",
        quota_code: "L-660777C0",
        quota_name: "Number of SLOs per Service",
        value: 100.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of SLOs that you can have per service in the current \
                      region.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "application-signals",
        service_name: "Amazon CloudWatch Application Signals",
        quota_code: "L-7A03F44C",
        quota_name: "Rate of ListGroupingAttributeDefinitions requests",
        value: 10.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of ListGroupingAttributeDefinitions requests you can \
                      make per second in this Region.",
        period: Some((1, "SECOND")),
        metric: Some((
            "CallCount",
            "CloudWatch Application Signals",
            "ListGroupingAttributeDefinitions",
            "API",
        )),
    },
    Row {
        service_code: "application-signals",
        service_name: "Amazon CloudWatch Application Signals",
        quota_code: "L-A755C830",
        quota_name: "Rate of BatchUpdateExclusionWindows requests",
        value: 10.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of BatchUpdateExclusionWindows requests you can make \
                      per second in this Region.",
        period: Some((1, "SECOND")),
        metric: Some((
            "CallCount",
            "CloudWatch Application Signals",
            "BatchUpdateExclusionWindows",
            "API",
        )),
    },
    // aws-mcp — the per-tool rates, the one class of this table measured in calls per
    // second rather than unitless, and published with no window and no series at all.
    Row {
        service_code: "aws-mcp",
        service_name: "AWS MCP",
        quota_code: "L-75B52672",
        quota_name: "Rate of run_script tool requests",
        value: 10.0,
        unit: "Count/Second",
        adjustable: true,
        description: "The maximum number of requests per second that you can make to the \
                      run_script tool of the AWS MCP server in this account in the current \
                      region.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "aws-mcp",
        service_name: "AWS MCP",
        quota_code: "L-C8B14E7E",
        quota_name: "Rate of read_documentation tool requests",
        value: 10.0,
        unit: "Count/Second",
        adjustable: true,
        description: "The maximum number of requests per second that you can make to the \
                      read_documentation tool of the AWS MCP server in this account in the \
                      current region.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "aws-mcp",
        service_name: "AWS MCP",
        quota_code: "L-6A20922D",
        quota_name: "Rate of list_regions tool requests",
        value: 10.0,
        unit: "Count/Second",
        adjustable: true,
        description: "The maximum number of requests per second that you can make to the \
                      list_regions tool of the AWS MCP server in this account in the current \
                      region.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "aws-mcp",
        service_name: "AWS MCP",
        quota_code: "L-63C418A4",
        quota_name: "Rate of get_tasks tool requests",
        value: 10.0,
        unit: "Count/Second",
        adjustable: true,
        description: "The maximum number of requests per second that you can make to the \
                      get_tasks tool of the AWS MCP server in this account in the current \
                      region.",
        period: None,
        metric: None,
    },
    // chime — the meetings plane's burst allowances and steady rates, published under the
    // SDK-prefixed name and as fixed, beside the per-meeting concurrency plane this service
    // publishes as adjustable.
    Row {
        service_code: "chime",
        service_name: "Amazon Chime",
        quota_code: "L-6B38EB2F",
        quota_name: "Amazon Chime SDK meetings - CreateAttendee API burst rate in requests per \
                     second",
        value: 20.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of additional CreateAttendee requests that you can send \
                      in one burst in this account in the current Region.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "chime",
        service_name: "Amazon Chime",
        quota_code: "L-C875D9AA",
        quota_name: "Amazon Chime SDK meetings - ListAttendees API burst rate in requests per \
                     second",
        value: 20.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of additional ListAttendees requests that you can send \
                      in one burst in this account in the current Region.",
        period: None,
        metric: None,
    },
    // CLASS-DERIVED: the 10 of this row is the sourced `TagResource` rate of the same
    // tagging pair, not a recorded figure of its own.
    Row {
        service_code: "chime",
        service_name: "Amazon Chime",
        quota_code: "L-1AB05505",
        quota_name: "Amazon Chime SDK meetings - UnTagResource API rate in requests per second",
        value: 10.0,
        unit: "None",
        adjustable: false,
        description: "The maximum rate of UnTagResource requests that you can send in this \
                      account in the current Region.",
        period: None,
        metric: None,
    },
    // CLASS-DERIVED: the sentence of this row is the voice this service words its
    // concurrency planes with, not a recorded one.
    Row {
        service_code: "chime",
        service_name: "Amazon Chime",
        quota_code: "L-AC1D2091",
        quota_name: "Amazon Chime SDK meetings - Concurrent video streams published per meeting",
        value: 25.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of concurrent video streams that you can publish per \
                      meeting in this account in the current Region.",
        period: None,
        metric: None,
    },
    // monitoring — the per-API rates of the metric-stream and metric-read planes: one
    // window, one series per operation, and a value published per quota rather than per
    // class (10 for the stream controls, 400 and 500 for the metric reads).
    Row {
        service_code: "monitoring",
        service_name: "Amazon CloudWatch",
        quota_code: "L-787E531D",
        quota_name: "Rate of StartMetricStreams requests",
        value: 10.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of StartMetricStreams requests that you can make, per \
                      second, in this account in the current region.",
        period: Some((1, "SECOND")),
        metric: Some(("CallCount", "CloudWatch", "StartMetricStreams", "API")),
    },
    Row {
        service_code: "monitoring",
        service_name: "Amazon CloudWatch",
        quota_code: "L-A64F5500",
        quota_name: "Rate of StopMetricStreams requests",
        value: 10.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of StopMetricStreams requests that you can make, per \
                      second, in this account in the current region.",
        period: Some((1, "SECOND")),
        metric: Some(("CallCount", "CloudWatch", "StopMetricStreams", "API")),
    },
    Row {
        service_code: "monitoring",
        service_name: "Amazon CloudWatch",
        quota_code: "L-EE839489",
        quota_name: "Rate of GetMetricStatistics requests",
        value: 400.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of GetMetricStatistics requests that you can make, per \
                      second, in this account in the current region.",
        period: Some((1, "SECOND")),
        metric: Some(("CallCount", "CloudWatch", "GetMetricStatistics", "API")),
    },
    Row {
        service_code: "monitoring",
        service_name: "Amazon CloudWatch",
        quota_code: "L-5E141212",
        quota_name: "Rate of GetMetricData requests",
        value: 500.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of GetMetricData requests that you can make, per second, \
                      in this account in the current region.",
        period: Some((1, "SECOND")),
        metric: Some(("CallCount", "CloudWatch", "GetMetricData", "API")),
    },
];

/// The service codes whose whole published catalog the invariants below walk.
const SERVICE_CODES: &[&str] = &[
    "aoss",
    "application-signals",
    "aws-mcp",
    "chime",
    "monitoring",
];

/// The whole `ServiceQuota` record `row` is published as at `region`.
fn expected_record(row: &Row, region: &str) -> Value {
    let mut record = json!({
        "ServiceCode": row.service_code,
        "ServiceName": row.service_name,
        // An AWS DEFAULT quota belongs to no account, so its ARN carries an empty account
        // segment and the Region of the endpoint the catalog was read at.
        "QuotaArn": format!(
            "arn:aws:servicequotas:{region}::{}/{}",
            row.service_code, row.quota_code
        ),
        "QuotaCode": row.quota_code,
        "QuotaName": row.quota_name,
        "Value": row.value,
        "Unit": row.unit,
        "Adjustable": row.adjustable,
        "GlobalQuota": false,
        "Description": row.description,
    });
    if let Some((value, unit)) = row.period {
        record["Period"] = json!({"PeriodValue": value, "PeriodUnit": unit});
    }
    if let Some((metric_name, service, resource, usage_type)) = row.metric {
        record["UsageMetric"] = json!({
            "MetricNamespace": "AWS/Usage",
            "MetricName": metric_name,
            "MetricStatisticRecommendation": if metric_name == "CallCount" {
                "Sum"
            } else {
                "Maximum"
            },
            "MetricDimensions": {
                "Class": "None",
                "Resource": resource,
                "Service": service,
                "Type": usage_type,
            },
        });
    }
    record
}

/// Every `QuotaCode` a catalog reports, in listing order.
fn codes_of(rows: &[Value]) -> Vec<String> {
    rows.iter()
        .filter_map(|quota| quota["QuotaCode"].as_str().map(str::to_string))
        .collect()
}

/// Each row is published with every member AWS publishes under its own code, identically
/// through the listing and the single default read.
#[tokio::test]
async fn a_published_row_carries_every_member_aws_publishes_under_its_code() {
    let engine = emulator();
    let region = "eu-central-1";
    let caller = client(&engine, region);

    // One listing per service code, read before the row loop: the assertions below are
    // about the rows, so the catalog is walked once per service rather than once per row.
    let mut listings: Vec<(&str, Vec<Value>)> = Vec::new();
    for service_code in SERVICE_CODES {
        listings.push((service_code, defaults(&caller, service_code).await));
    }

    for row in ROWS {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let pair = json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code});
        let read = caller.ok("GetAWSDefaultServiceQuota", pair).await["Quota"].clone();
        let expected = expected_record(row, region);
        assert_eq!(
            read, expected,
            "case {case}: expected the record AWS publishes under this code, got {read}"
        );

        let listed = &listings
            .iter()
            .find(|(service_code, _)| *service_code == row.service_code)
            .unwrap_or_else(|| panic!("case {case}: the suite must list this service's catalog"))
            .1;
        assert!(
            listed.contains(&expected),
            "case {case}: the listing must publish this quota as the single read does, got the \
             codes {:?}",
            codes_of(listed)
        );
    }
}

/// A published row is reachable however the catalog is read: its code is in the service's
/// listing at every page size, and with nothing applied over it the value in force is the
/// published default.
#[tokio::test]
async fn a_published_row_is_reachable_through_the_listing_and_the_applied_read() {
    let engine = emulator();
    let caller = client(&engine, "ap-south-1");

    for service_code in SERVICE_CODES {
        let whole = codes_of(&defaults(&caller, service_code).await);
        for size in [1_i64, 4, 100] {
            let paged = codes_of(
                &walk_pages(
                    &caller,
                    "ListAWSDefaultServiceQuotas",
                    &json!({"ServiceCode": service_code}),
                    "Quotas",
                    Some(size),
                )
                .await,
            );
            assert_eq!(
                paged, whole,
                "case {service_code} MaxResults={size}: paging must report the one published set \
                 of {} codes, got {}",
                whole.len(),
                paged.len()
            );
        }
        for row in ROWS.iter().filter(|row| row.service_code == *service_code) {
            assert!(
                whole.contains(&row.quota_code.to_string()),
                "case {service_code}/{}: the published catalog must carry this code, got {whole:?}",
                row.quota_code
            );
        }
    }

    for row in ROWS {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let applied = caller
            .ok(
                "GetServiceQuota",
                json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code}),
            )
            .await["Quota"]
            .clone();
        assert_eq!(
            (
                applied["QuotaName"].as_str(),
                applied["Value"].as_f64(),
                applied["Unit"].as_str(),
                applied["Adjustable"].as_bool(),
            ),
            (
                Some(row.quota_name),
                Some(row.value),
                Some(row.unit),
                Some(row.adjustable),
            ),
            "case {case}: with nothing applied the value in force is the published default, got \
             {applied}"
        );
    }
}

/// RULE over the WHOLE catalog, not just the table: a row these services publish as a
/// per-second RATE carries the one-second window and the `AWS/Usage` call count of the
/// operation it throttles, or no window at all where AWS publishes none — never a window
/// that contradicts the rate its name states.
#[tokio::test]
async fn a_rate_row_of_these_catalogs_publishes_a_per_second_window_or_none() {
    let engine = emulator();
    let caller = client(&engine, "us-east-2");

    let mut rates = 0_usize;
    for service_code in SERVICE_CODES {
        let listed = defaults(&caller, service_code).await;
        assert!(
            !listed.is_empty(),
            "case {service_code}: expected the service's published catalog, got no rows"
        );
        for quota in &listed {
            let code = quota["QuotaCode"].as_str().unwrap_or_default();
            let name = quota["QuotaName"].as_str().unwrap_or_default();
            if !name.starts_with("Rate of") {
                continue;
            }
            rates += 1;
            let period = &quota["Period"];
            assert!(
                period.is_null() || *period == json!({"PeriodValue": 1, "PeriodUnit": "SECOND"}),
                "case {service_code}/{code}: a per-second rate publishes the one-second window or \
                 none, got {quota}"
            );
            if let Some(metric_name) = quota["UsageMetric"]["MetricName"].as_str() {
                assert_eq!(
                    metric_name, "CallCount",
                    "case {service_code}/{code}: a throttled operation's usage is read from its \
                     call count, got {quota}"
                );
            }
        }
    }
    assert!(
        rates >= 15,
        "case rate rows: the invariant must be asserted over the class, got {rates} rows"
    );
}

/// A guard on the TABLE above, not on the emulator: the rows must span the members the
/// rule generalises over, or the assertions would be one shape of row repeated. It fails
/// only if a later edit narrows the table.
#[test]
fn the_table_spans_the_published_row_classes() {
    let services: Vec<&str> = {
        let mut seen: Vec<&str> = ROWS.iter().map(|row| row.service_code).collect();
        seen.sort_unstable();
        seen.dedup();
        seen
    };
    let units: Vec<&str> = {
        let mut seen: Vec<&str> = ROWS.iter().map(|row| row.unit).collect();
        seen.sort_unstable();
        seen.dedup();
        seen
    };

    assert!(
        services.len() == SERVICE_CODES.len()
            && units.len() >= 2
            && ROWS.iter().any(|row| row.adjustable)
            && ROWS.iter().any(|row| !row.adjustable)
            && ROWS.iter().any(|row| row.period == Some((1, "SECOND")))
            && ROWS.iter().any(|row| row.period.is_none())
            && ROWS
                .iter()
                .any(|row| matches!(row.metric, Some(("CallCount", ..))))
            && ROWS.iter().any(|row| row.metric.is_none())
            && ROWS.iter().any(|row| row.value <= 10.0)
            && ROWS.iter().any(|row| row.value >= 1_000.0),
        "case table: expected the table to span the row classes, got {} services and {} units \
         over {} rows",
        services.len(),
        units.len(),
        ROWS.len()
    );
}
