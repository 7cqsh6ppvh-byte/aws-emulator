// SPDX-License-Identifier: CC0-1.0

//! The default-quota rows the `aoss`, `application-signals`, `aws-mcp`, `chime` and
//! `monitoring` catalogs publish for the planes that had no row of their own, over the
//! wire.
//!
//! THE RULE: for a `ServiceCode`, `ListAWSDefaultServiceQuotas` reports one row per quota
//! AWS publishes for that service, keyed on the `QuotaCode` AWS mints for the quota and
//! carrying every member published UNDER THAT CODE — the quota name as AWS words it, its
//! default value, its unit, its adjustability, whether it is counted account-wide, the
//! window it is measured over, the `AWS/Usage` series its usage is read from and its
//! published description — and `GetAWSDefaultServiceQuota` resolves the same record for
//! the pair. A published quota is therefore DISCOVERABLE: nothing AWS publishes is absent
//! from the listing, and nothing in the listing is missing the sentence AWS words it with.
//!
//! The table spans what the rule generalises over rather than one recorded row: five
//! service codes; `Unit` `Bytes`, `Count/Second` and the unitless `None`; values from 1 to
//! 10240; rows AWS publishes as adjustable beside rows it publishes as fixed; a one-second
//! rate window, the five-minute window a resource count is published over and rows with no
//! window at all; and `AWS/Usage` `CallCount`, `ResourceCount` and unmetered rows. Four of
//! the rows (`aoss/L-2005AF7E`, `application-signals/L-A7EC90F1`, `aws-mcp/L-24E93970` and
//! `monitoring/L-6FCAAA2E`) are quotas this suite's issue never cited, so the rule is
//! asserted past the cited cases, and two of the assertions below walk the WHOLE catalog of
//! a service rather than the table.
//!
//! SOURCE for every expectation: the recorded `ListAWSDefaultServiceQuotas` response of
//! each of these service codes — AWS's published default-quota data for the code (what
//! `aws service-quotas list-aws-default-service-quotas --service-code <code>` reports),
//! which is the source the row tables in `src/state/quota_rows/` carry and whose per-row
//! citations live in those modules' doc comments. Three expectations are CLASS-DERIVED
//! rather than recorded, and each says so where it is written: the rate of
//! `aws-mcp/L-2765EEEC` (the rate every sourced tool row of that server publishes) and the
//! adjustability of `aoss/L-D5F2517B` and `aoss/L-F447691F` (the one this service publishes
//! its counted planes with). They move with the row tables the day their own figure is
//! sourced.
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
    // aoss — the two DOCUMENT-SIZE planes that had no row: one of a policy kind, one of an
    // IAM Identity Center security config, both measured in bytes and published as fixed,
    // beside the encryption-policy size this suite's issue never cited: three rows of one
    // class, each with the sentence that names its own kind of document.
    Row {
        service_code: "aoss",
        service_name: "Amazon OpenSearch Serverless",
        quota_code: "L-51EC5B57",
        quota_name: "IAM Identity Center security config size",
        value: 10_240.0,
        unit: "Bytes",
        adjustable: false,
        description: "The maximum size of a IAM Identity Center security config in bytes.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "aoss",
        service_name: "Amazon OpenSearch Serverless",
        quota_code: "L-7077B8EB",
        quota_name: "Retention policy size",
        value: 10_240.0,
        unit: "Bytes",
        adjustable: false,
        description: "The maximum size of a retention policy in bytes.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "aoss",
        service_name: "Amazon OpenSearch Serverless",
        quota_code: "L-2005AF7E",
        quota_name: "Encryption policy size per policy",
        value: 10_240.0,
        unit: "Bytes",
        adjustable: false,
        description: "The maximum size of an encryption policy in bytes.",
        period: None,
        metric: None,
    },
    // The same service's COUNT planes: the smallest published value of this table, the
    // account's retention policies, and the two policy/collection-group counts that were
    // being served with no sentence at all. CLASS-DERIVED: the `adjustable: false` of the
    // first two is the flag this service publishes its counted planes with, not a recorded
    // one (see `src/state/quota_rows/aoss.rs`).
    Row {
        service_code: "aoss",
        service_name: "Amazon OpenSearch Serverless",
        quota_code: "L-D5F2517B",
        quota_name: "IAM Identity Center applications",
        value: 1.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of IAM Identity Center applications managed by Amazon \
                      OpenSearch Serverless per account.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "aoss",
        service_name: "Amazon OpenSearch Serverless",
        quota_code: "L-F447691F",
        quota_name: "Retention policies",
        value: 500.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of retention policies per account.",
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
    Row {
        service_code: "aoss",
        service_name: "Amazon OpenSearch Serverless",
        quota_code: "L-993355FF",
        quota_name: "Maximum collection groups",
        value: 300.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of collection groups per account.",
        period: None,
        metric: None,
    },
    // application-signals — two per-API rates that had no row, beside one this suite's
    // issue never cited: a one-second window and the call count of the operation each row
    // throttles, at the rate published under its own code.
    Row {
        service_code: "application-signals",
        service_name: "Amazon CloudWatch Application Signals",
        quota_code: "L-B4EFDB9E",
        quota_name: "Rate of ListServiceLevelObjectives requests",
        value: 5.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of ListServiceLevelObjectives requests you can make per \
                      second in this Region.",
        period: Some((1, "SECOND")),
        metric: Some((
            "CallCount",
            "CloudWatch Application Signals",
            "ListServiceLevelObjectives",
            "API",
        )),
    },
    Row {
        service_code: "application-signals",
        service_name: "Amazon CloudWatch Application Signals",
        quota_code: "L-7AB759D6",
        quota_name: "Rate of UpdateServiceLevelObjective requests",
        value: 5.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of UpdateServiceLevelObjective requests you can make \
                      per second in this Region.",
        period: Some((1, "SECOND")),
        metric: Some((
            "CallCount",
            "CloudWatch Application Signals",
            "UpdateServiceLevelObjective",
            "API",
        )),
    },
    Row {
        service_code: "application-signals",
        service_name: "Amazon CloudWatch Application Signals",
        quota_code: "L-A7EC90F1",
        quota_name: "Rate of GetService requests",
        value: 10.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of GetService requests you can make per second in this \
                      Region.",
        period: Some((1, "SECOND")),
        metric: Some((
            "CallCount",
            "CloudWatch Application Signals",
            "GetService",
            "API",
        )),
    },
    // aws-mcp — the server's whole request rate, measured in calls per second and metered
    // by a call count with NO window, the per-user session plane, metered by a resource
    // count over the five-minute window those counts are published on, and one per-tool
    // rate this suite's issue never cited.
    Row {
        service_code: "aws-mcp",
        service_name: "AWS MCP",
        quota_code: "L-EC41BA48",
        quota_name: "Rate of requests",
        value: 10.0,
        unit: "Count/Second",
        adjustable: false,
        description: "The maximum number of requests per second that you can make to the AWS MCP \
                      server in this account in the current region.",
        period: None,
        metric: Some(("CallCount", "AWS MCP", "Request", "API")),
    },
    Row {
        service_code: "aws-mcp",
        service_name: "AWS MCP",
        quota_code: "L-74043736",
        quota_name: "Concurrent sessions per user",
        value: 90.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of concurrent active sessions per user in this AWS \
                      account in the current region.",
        period: Some((5, "MINUTE")),
        metric: Some((
            "ResourceCount",
            "AWS MCP",
            "UserSessionCount",
            "Resource",
        )),
    },
    Row {
        service_code: "aws-mcp",
        service_name: "AWS MCP",
        quota_code: "L-2765EEEC",
        quota_name: "Rate of get_presigned_url tool requests",
        // CLASS-DERIVED: the rate this server publishes its tool class at, since this
        // row's own figure is not among the recorded data (see
        // `src/state/quota_rows/aws_mcp.rs`).
        value: 10.0,
        unit: "Count/Second",
        adjustable: true,
        description: "The maximum number of requests per second that you can make to the \
                      get_presigned_url tool of the AWS MCP server in this account in the \
                      current region.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "aws-mcp",
        service_name: "AWS MCP",
        quota_code: "L-24E93970",
        quota_name: "Rate of call_aws tool requests",
        value: 10.0,
        unit: "Count/Second",
        adjustable: true,
        description: "The maximum number of requests per second that you can make to the \
                      call_aws tool of the AWS MCP server in this account in the current region.",
        period: None,
        metric: None,
    },
    // chime — the two media planes and the per-API meeting rate that had no row, beside
    // the all-management burst allowance that was being served with no sentence.
    Row {
        service_code: "chime",
        service_name: "Amazon Chime",
        quota_code: "L-DA073F3A",
        quota_name: "Amazon Chime SDK call analytics - Maximum pipelines",
        value: 20.0,
        unit: "None",
        adjustable: true,
        description: "Maximum number of call analytics media processing pipelines per Region for \
                      the specified account.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "chime",
        service_name: "Amazon Chime",
        quota_code: "L-7F583998",
        quota_name: "Amazon Chime SDK media pipeline - Maximum pipelines",
        value: 10.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of concurrent media pipelines that you can run for this \
                      account. Excludes media insights pipelines.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "chime",
        service_name: "Amazon Chime",
        quota_code: "L-3BB10AA7",
        quota_name: "Amazon Chime SDK meetings - TagResource API rate in requests per second",
        value: 10.0,
        unit: "None",
        adjustable: false,
        description: "The maximum rate of TagResource requests that you can send in this account \
                      in the current Region.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "chime",
        service_name: "Amazon Chime",
        quota_code: "L-63907FE3",
        quota_name: "Amazon Chime SDK meetings - All meeting management API burst rate in \
                     requests per second",
        value: 20.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of additional requests that you can send in one burst \
                      in this account in the current Region.",
        period: None,
        metric: None,
    },
    // monitoring — the heaviest published read rate, a rate published at ONE a second
    // whose sentence is its own rather than the class's, a plain resource count that is no
    // rate at all, and a rate this suite's issue never cited.
    Row {
        service_code: "monitoring",
        service_name: "Amazon CloudWatch",
        quota_code: "L-5E141212",
        quota_name: "Rate of GetMetricData requests",
        value: 500.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of GetMetricData requests that you can make, per \
                      second, in this account in the current region.",
        period: Some((1, "SECOND")),
        metric: Some(("CallCount", "CloudWatch", "GetMetricData", "API")),
    },
    Row {
        service_code: "monitoring",
        service_name: "Amazon CloudWatch",
        quota_code: "L-C234EDB6",
        quota_name: "Rate of DisableInsightRules requests",
        value: 1.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of DisableInsightRules requests you can make per second \
                      in this account.",
        period: Some((1, "SECOND")),
        metric: Some(("CallCount", "CloudWatch", "DisableInsightRules", "API")),
    },
    Row {
        service_code: "monitoring",
        service_name: "Amazon CloudWatch",
        quota_code: "L-C1FE0F5C",
        quota_name: "Canary limit",
        value: 500.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of canaries per account per region.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "monitoring",
        service_name: "Amazon CloudWatch",
        quota_code: "L-6FCAAA2E",
        quota_name: "Rate of GetMetricWidgetImage requests",
        value: 20.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of GetMetricWidgetImage requests that you can make, per \
                      second, in this account in the current region.",
        period: Some((1, "SECOND")),
        metric: Some(("CallCount", "CloudWatch", "GetMetricWidgetImage", "API")),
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

/// Each row is published with the facts AWS publishes under its own code, identically
/// through the listing and the single default read.
#[tokio::test]
async fn a_published_row_carries_every_member_aws_publishes_under_its_code() {
    let engine = emulator();
    let region = "eu-west-2";
    let caller = client(&engine, region);

    for row in ROWS {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let pair = json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code});
        let read = caller.ok("GetAWSDefaultServiceQuota", pair).await["Quota"].clone();
        let expected = expected_record(row, region);
        assert_eq!(
            read, expected,
            "case {case}: expected the record AWS publishes under this code, got {read}"
        );

        let listed = defaults(&caller, row.service_code).await;
        assert!(
            listed.contains(&expected),
            "case {case}: the listing must publish this quota as the single read does, got the \
             codes {:?}",
            codes_of(&listed)
        );
    }
}

/// A published row is reachable: its code is in the service's listing however the caller
/// pages it, and with nothing applied over it the value in force is the published default.
#[tokio::test]
async fn a_published_row_is_reachable_through_the_listing_and_the_applied_read() {
    let engine = emulator();
    let caller = client(&engine, "ap-south-1");

    for service_code in SERVICE_CODES {
        let whole = codes_of(&defaults(&caller, service_code).await);
        for size in [1_i64, 3, 100] {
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

/// RULE over the WHOLE catalog, not just the table: every row these five services publish
/// carries the sentence AWS words it with, so no client reads a published limit it cannot
/// read a description for.
#[tokio::test]
async fn every_row_of_these_catalogs_publishes_its_own_sentence() {
    let engine = emulator();
    let caller = client(&engine, "us-east-2");

    for service_code in SERVICE_CODES {
        let listed = defaults(&caller, service_code).await;
        assert!(
            !listed.is_empty(),
            "case {service_code}: expected the service's published catalog, got no rows"
        );
        for quota in &listed {
            let code = quota["QuotaCode"].as_str().unwrap_or_default();
            let described = quota["Description"].as_str().unwrap_or_default();
            assert!(
                !described.is_empty(),
                "case {service_code}/{code}: a published row carries the sentence AWS words it \
                 with, got {quota}"
            );
        }
    }
}

/// RULE over the WHOLE catalog: a row metered by an `AWS/Usage` call count names the
/// resource that series counts in its own sentence, so no metered row is described by a
/// neighbour's text.
#[tokio::test]
async fn a_metered_row_names_the_resource_its_series_counts() {
    let engine = emulator();
    let caller = client(&engine, "ca-central-1");

    let mut metered = 0_usize;
    for service_code in SERVICE_CODES {
        for quota in defaults(&caller, service_code).await {
            let code = quota["QuotaCode"].as_str().unwrap_or_default();
            let metric = &quota["UsageMetric"];
            if metric["MetricName"] != json!("CallCount") {
                continue;
            }
            let resource = metric["MetricDimensions"]["Resource"]
                .as_str()
                .unwrap_or_default()
                .to_lowercase();
            let described = quota["Description"]
                .as_str()
                .unwrap_or_default()
                .to_lowercase();
            metered += 1;
            assert!(
                !resource.is_empty() && described.contains(&resource),
                "case {service_code}/{code}: a call-counted row names {resource:?} in its \
                 sentence, got {quota}"
            );
        }
    }
    assert!(
        metered >= 10,
        "case metered rows: the invariant must be asserted over the class, got {metered} rows"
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
            && units.len() >= 3
            && ROWS.iter().any(|row| row.adjustable)
            && ROWS.iter().any(|row| !row.adjustable)
            && ROWS.iter().any(|row| row.period == Some((1, "SECOND")))
            && ROWS.iter().any(|row| row.period == Some((5, "MINUTE")))
            && ROWS.iter().any(|row| row.period.is_none())
            && ROWS
                .iter()
                .any(|row| matches!(row.metric, Some(("CallCount", ..))))
            && ROWS
                .iter()
                .any(|row| matches!(row.metric, Some(("ResourceCount", ..))))
            && ROWS.iter().any(|row| row.metric.is_none())
            && ROWS.iter().any(|row| row.value <= 1.0)
            && ROWS.iter().any(|row| row.value >= 10_000.0),
        "case table: expected the table to span the row classes, got {} services and {} units \
         over {} rows",
        services.len(),
        units.len(),
        ROWS.len()
    );
}
