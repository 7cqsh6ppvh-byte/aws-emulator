// SPDX-License-Identifier: CC0-1.0

//! A published default-quota row is a SELF-CONSISTENT record of ONE quota: the row a catalog
//! publishes under a `QuotaCode` carries the `QuotaName`, `Value`, `Unit`, `Adjustable`,
//! `Period`, `UsageMetric` and `Description` of the quota AWS publishes UNDER THAT CODE —
//! never a neighbouring quota's — and a code AWS publishes answers a row rather than
//! nothing.
//!
//! The rule is asserted here over the nine catalogs this suite covers (`aoss`,
//! `application-signals`, `cassandra`, `chime`, `cloudtrail`, `codeartifact`, `codedeploy`,
//! `codepipeline` and `monitoring`):
//!
//! * BINDING: each pinned code reports its own quota's facts, through
//!   `ListAWSDefaultServiceQuotas` and through the single `GetAWSDefaultServiceQuota` read
//!   alike.
//! * IDENTITY: within each catalog one code carries one quota and one quota is published
//!   under one code, so a plane whose code a sourced binding took answers that code no
//!   longer — it is published under the code AWS publishes it under, or (where no source
//!   states which code that is) under no row at all.
//!
//! SOURCE: AWS's published Service Quotas data for each of the nine service codes (what
//! `aws service-quotas list-aws-default-service-quotas --service-code <code>` reports) and
//! the recorded default-quota listing of each code for which `QuotaCode` names which quota,
//! as `src/state/quota_rows/<code>.rs` carries them. A published member no source available
//! here states is a choice of this catalog rather than a published fact, so a row leaves it
//! out of the pinning ([`Row::value`], [`Row::unit`] and [`Row::description`] are `None` for
//! such a member) and this suite asserts nothing about it.
//!
//! The table spans the class rather than one recording's row: nine services; counted planes
//! beside per-API request rates, document sizes, action timeouts and a restore volume;
//! `None` beside `Bytes`, `Seconds`, `Megabytes` and `Terabytes` units; adjustable beside
//! fixed rows; limits from 1 to 51 200; the one-second window beside a one-MINUTE throttle
//! window and rows with no window at all; and rows metered by a `CallCount` and by nothing.
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`, `call_count`) is the one
//! `quota_workflow.rs` owns.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::quota_workflow::{call_count, client, default_quotas_by_code, emulator, Client, Metric};

/// The nine catalogs this suite covers.
const SERVICE_CODES: &[&str] = &[
    "aoss",
    "application-signals",
    "cassandra",
    "chime",
    "cloudtrail",
    "codeartifact",
    "codedeploy",
    "codepipeline",
    "monitoring",
];

/// The `AWS/Usage` display name CloudWatch Application Signals publishes its call counts
/// under.
const APPLICATION_SIGNALS_USAGE: &str = "CloudWatch Application Signals";

/// One published row: the code, and the facts the service publishes under it.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    /// The published `Value`, where a source available here states it; `None` for a row
    /// whose quota is sourced but whose limit is not, which this suite leaves unpinned.
    value: Option<f64>,
    /// The published `Unit`, where a source available here states it; `None` for a row whose
    /// quota is sourced but whose unit is not.
    unit: Option<&'static str>,
    adjustable: bool,
    /// The published `Description`, where a source available here states it; `None` for a
    /// row the catalog words in its service's own voice.
    description: Option<&'static str>,
    /// `(PeriodValue, PeriodUnit)`, for a row published over a window.
    period: Option<(i32, &'static str)>,
    /// The `AWS/Usage` series the row is metered by, where it publishes one.
    metric: Option<Metric>,
}

/// The sentence CloudTrail publishes on every row of its per-API throttle class.
const CLOUDTRAIL_THROTTLE: &str =
    "The maximum number of operation requests you can make per second without being throttled.";

/// The sentence this service words a per-API request-rate row with, with the operation it
/// throttles named in it.
macro_rules! application_signals_rate {
    ($api:literal) => {
        concat!(
            "The maximum number of ",
            $api,
            " requests you can make per second in this Region."
        )
    };
}

/// The sentence CodeArtifact words a per-operation rate row with.
macro_rules! codeartifact_rate {
    ($api:literal) => {
        concat!(
            "The maximum number of calls that can be made to ",
            $api,
            " per second."
        )
    };
}

/// The rows this suite pins, service by service.
fn rows() -> Vec<Row> {
    vec![
        // aoss — the SAML-provider document size: a size measured in bytes, published as
        // one that cannot be raised.
        Row {
            service_code: "aoss",
            quota_code: "L-380319CD",
            quota_name: "SAML provider size per policy",
            value: Some(51_200.0),
            unit: Some("Bytes"),
            adjustable: false,
            description: Some("The maximum size of a SAML provider in bytes."),
            period: None,
            metric: None,
        },
        // application-signals — the per-API request rates: a one-second window and the
        // operation's own call-count series on each, at the rate its own code publishes.
        Row {
            service_code: "application-signals",
            quota_code: "L-A755C830",
            quota_name: "Rate of BatchUpdateExclusionWindows requests",
            value: Some(5.0),
            unit: Some("None"),
            adjustable: true,
            description: Some(application_signals_rate!("BatchUpdateExclusionWindows")),
            period: Some((1, "SECOND")),
            metric: Some(call_count(
                APPLICATION_SIGNALS_USAGE,
                "BatchUpdateExclusionWindows",
            )),
        },
        Row {
            service_code: "application-signals",
            quota_code: "L-6BBF1A92",
            quota_name: "Rate of ListServices requests",
            value: None,
            unit: Some("None"),
            adjustable: true,
            description: Some(application_signals_rate!("ListServices")),
            period: Some((1, "SECOND")),
            metric: Some(call_count(APPLICATION_SIGNALS_USAGE, "ListServices")),
        },
        Row {
            service_code: "application-signals",
            quota_code: "L-715DC88B",
            quota_name: "Rate of ListServiceStates requests",
            value: None,
            unit: Some("None"),
            adjustable: true,
            description: Some(application_signals_rate!("ListServiceStates")),
            period: Some((1, "SECOND")),
            metric: Some(call_count(APPLICATION_SIGNALS_USAGE, "ListServiceStates")),
        },
        Row {
            service_code: "application-signals",
            quota_code: "L-C48E6360",
            quota_name: "Rate of BatchGetServiceLevelObjectiveBudgetReport requests",
            value: None,
            unit: Some("None"),
            adjustable: true,
            description: Some(application_signals_rate!(
                "BatchGetServiceLevelObjectiveBudgetReport"
            )),
            period: Some((1, "SECOND")),
            metric: Some(call_count(
                APPLICATION_SIGNALS_USAGE,
                "BatchGetServiceLevelObjectiveBudgetReport",
            )),
        },
        // cassandra — a size in BYTES published as fixed, a restore volume in TERABYTES, a
        // concurrency count and a length counted in characters: four shapes under four
        // codes, none of them borrowing another row's name, unit or limit.
        Row {
            service_code: "cassandra",
            quota_code: "L-324B5396",
            quota_name: "Max partition key size",
            value: Some(2048.0),
            unit: Some("Bytes"),
            adjustable: false,
            description: Some("The maximum combined size of all partition key columns in a row."),
            period: None,
            metric: None,
        },
        Row {
            service_code: "cassandra",
            quota_code: "L-7F2EAE05",
            quota_name: "Max amount of data restored using add Region operations",
            value: Some(10.0),
            unit: Some("Terabytes"),
            adjustable: true,
            description: None,
            period: None,
            metric: None,
        },
        Row {
            service_code: "cassandra",
            quota_code: "L-FDBA801F",
            quota_name: "Max concurrent imports from Amazon S3",
            value: Some(10.0),
            unit: Some("None"),
            adjustable: true,
            description: Some(
                "The maximum number of concurrent import operations per account per region.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "cassandra",
            quota_code: "L-964C49BD",
            quota_name: "Max UDT name length",
            value: Some(48.0),
            unit: Some("None"),
            adjustable: true,
            description: Some("The maximum number of characters in the UDT name."),
            period: None,
            metric: None,
        },
        // chime — the per-meeting video plane with the sentence AWS publishes for it, the
        // meetings plane's DeleteAttendee rate, the media-pipeline stream pools and the
        // Voice Connectors of one Voice Connector group.
        Row {
            service_code: "chime",
            quota_code: "L-AC1D2091",
            quota_name: "Amazon Chime SDK meetings - Concurrent video streams published per meeting",
            value: Some(25.0),
            unit: Some("None"),
            adjustable: true,
            description: Some(
                "The maximum number of concurrent video streams published by attendees in a \
                 meeting.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "chime",
            quota_code: "L-2C15A6A8",
            quota_name: "Amazon Chime SDK meetings - DeleteAttendee API rate in requests per second",
            value: None,
            unit: Some("None"),
            adjustable: false,
            description: Some(
                "The maximum rate of DeleteAttendee requests that you can send in this account \
                 in the current Region.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "chime",
            quota_code: "L-83E6B280",
            quota_name: "Amazon Chime SDK media pipeline - Maximum Amazon Kinesis Video Stream pools",
            value: None,
            unit: Some("None"),
            adjustable: true,
            description: None,
            period: None,
            metric: None,
        },
        Row {
            service_code: "chime",
            quota_code: "L-FA2B043C",
            quota_name: "Amazon Chime SDK SIP trunking and voice - Voice Connectors per Voice \
                         Connector group",
            value: None,
            unit: Some("None"),
            adjustable: true,
            description: None,
            period: None,
            metric: None,
        },
        // cloudtrail — the two throttles AWS publishes at ONE transaction a second, and the
        // one it publishes per MINUTE: the window is a published fact of the row, so a
        // client can tell a per-second limit from a per-minute one.
        Row {
            service_code: "cloudtrail",
            quota_code: "L-C9DC023A",
            quota_name: "Transactions per second (TPS) for the CreateTrail API",
            value: Some(1.0),
            unit: Some("None"),
            adjustable: false,
            description: Some(CLOUDTRAIL_THROTTLE),
            period: Some((1, "SECOND")),
            metric: Some(call_count("CloudTrail", "CreateTrail")),
        },
        Row {
            service_code: "cloudtrail",
            quota_code: "L-46286FE1",
            quota_name: "Transactions per second (TPS) for the CreateEventDataStore API",
            value: Some(1.0),
            unit: Some("None"),
            adjustable: false,
            description: Some(CLOUDTRAIL_THROTTLE),
            period: Some((1, "SECOND")),
            metric: Some(call_count("CloudTrail", "CreateEventDataStore")),
        },
        Row {
            service_code: "cloudtrail",
            quota_code: "L-CA6CC904",
            quota_name: "Transactions per minute (TPM) for the GenerateQuery API",
            value: None,
            unit: Some("None"),
            adjustable: false,
            description: Some(CLOUDTRAIL_THROTTLE),
            period: Some((1, "MINUTE")),
            metric: Some(call_count("CloudTrail", "GenerateQuery")),
        },
        // codeartifact — three per-operation rates under the three codes AWS publishes them
        // under, each at its own figure rather than the neighbour's.
        Row {
            service_code: "codeartifact",
            quota_code: "L-0B362111",
            quota_name: "GetAuthorizationToken requests per second",
            value: Some(40.0),
            unit: Some("None"),
            adjustable: true,
            description: Some("The maximum number of authorization tokens retrieved per second."),
            period: Some((1, "SECOND")),
            metric: None,
        },
        Row {
            service_code: "codeartifact",
            quota_code: "L-3072382D",
            quota_name: "ListPackageVersionAssets requests per second",
            value: Some(200.0),
            unit: Some("None"),
            adjustable: true,
            description: Some(codeartifact_rate!("ListPackageVersionAssets")),
            period: Some((1, "SECOND")),
            metric: None,
        },
        Row {
            service_code: "codeartifact",
            quota_code: "L-6C12FB34",
            quota_name: "GetPackageVersionAsset requests per second",
            value: Some(50.0),
            unit: Some("None"),
            adjustable: true,
            description: Some(codeartifact_rate!("GetPackageVersionAsset")),
            period: Some((1, "SECOND")),
            metric: None,
        },
        // codedeploy — a count of connection tokens, a timeout measured in SECONDS (the one
        // span this service publishes with a unit of its own), the blue/green traffic-shift
        // wait counted in hours, and the size of a tag key.
        Row {
            service_code: "codedeploy",
            quota_code: "L-B0CB7B38",
            quota_name: "GitHub connection tokens per account",
            value: Some(25.0),
            unit: Some("None"),
            adjustable: false,
            description: None,
            period: None,
            metric: None,
        },
        Row {
            service_code: "codedeploy",
            quota_code: "L-BB837EF6",
            quota_name: "Seconds until a deployment lifecycle event fails if not completed",
            value: Some(3600.0),
            unit: Some("Seconds"),
            adjustable: false,
            description: None,
            period: None,
            metric: None,
        },
        Row {
            service_code: "codedeploy",
            quota_code: "L-B8C6A115",
            quota_name: "Hours between the deployment of a revision and when traffic shifts to \
                         the replacement instances during an EC2/On-Premises blue/green \
                         deployment",
            value: Some(48.0),
            unit: Some("None"),
            adjustable: false,
            description: None,
            period: None,
            metric: None,
        },
        Row {
            service_code: "codedeploy",
            quota_code: "L-696A9A65",
            quota_name: "Size of tag key",
            value: None,
            unit: Some("None"),
            adjustable: false,
            description: None,
            period: None,
            metric: None,
        },
        // codepipeline — the action timeouts, each counted in the unit its own sentence
        // names (hours, minutes, days) and published as a plain count, beside a source
        // artifact measured in MEGABYTES and the parameter-override object.
        Row {
            service_code: "codepipeline",
            quota_code: "L-F7192911",
            quota_name: "AWS CodeBuild action timeout",
            value: Some(36.0),
            unit: Some("None"),
            adjustable: false,
            description: None,
            period: None,
            metric: None,
        },
        Row {
            service_code: "codepipeline",
            quota_code: "L-ABB870A7",
            quota_name: "Amazon S3 deployment action timeout",
            value: Some(90.0),
            unit: Some("None"),
            adjustable: true,
            description: None,
            period: None,
            metric: None,
        },
        Row {
            service_code: "codepipeline",
            quota_code: "L-CE1F2EE9",
            quota_name: "AWS CodeDeploy action timeout",
            value: Some(5.0),
            unit: Some("None"),
            adjustable: true,
            description: None,
            period: None,
            metric: None,
        },
        Row {
            service_code: "codepipeline",
            quota_code: "L-F2AD11A6",
            quota_name: "Total source artifact size for Amazon EBS deployments",
            value: Some(512.0),
            unit: Some("Megabytes"),
            adjustable: false,
            description: None,
            period: None,
            metric: None,
        },
        Row {
            service_code: "codepipeline",
            quota_code: "L-F8F56C9F",
            quota_name: "Total JSON object size for Parameter Overrides",
            value: None,
            unit: None,
            adjustable: false,
            description: None,
            period: None,
            metric: None,
        },
        // monitoring — the two per-API rates and the two rows that bound what ONE
        // GetMetricData REQUEST may ask for rather than how often the API may be called, so
        // neither of those two publishes a call-count series.
        Row {
            service_code: "monitoring",
            quota_code: "L-6753900D",
            quota_name: "Rate of PutDashboard requests",
            value: None,
            unit: Some("None"),
            adjustable: true,
            description: Some(
                "The maximum number of PutDashboard requests that you can make, per second, in \
                 this account in the current region.",
            ),
            period: Some((1, "SECOND")),
            metric: Some(call_count("CloudWatch", "PutDashboard")),
        },
        Row {
            service_code: "monitoring",
            quota_code: "L-9FFA42D2",
            quota_name: "Rate of PutInsightRule requests",
            value: None,
            unit: Some("None"),
            adjustable: true,
            description: Some(
                "The maximum number of PutInsightRule requests that you can make, per second, \
                 in this account in the current region.",
            ),
            period: Some((1, "SECOND")),
            metric: Some(call_count("CloudWatch", "PutInsightRule")),
        },
        Row {
            service_code: "monitoring",
            quota_code: "L-A4883EA4",
            quota_name: "Rate of Metrics Insights usage in GetMetricData",
            value: None,
            unit: Some("None"),
            adjustable: false,
            description: None,
            period: Some((1, "SECOND")),
            metric: None,
        },
        Row {
            service_code: "monitoring",
            quota_code: "L-C1B4557E",
            quota_name: "Rate of GetMetricData datapoints for metrics older than three hours",
            value: None,
            unit: Some("None"),
            adjustable: true,
            description: None,
            period: Some((1, "SECOND")),
            metric: None,
        },
    ]
}

/// The facts of `record` this suite compares, in the shape [`expected_facts`] builds: the
/// members `row` names a published value for.
fn facts(record: &Value, row: &Row) -> Value {
    let mut facts = json!({
        "QuotaName": record["QuotaName"],
        "Adjustable": record["Adjustable"],
        "Period": record.get("Period").cloned().unwrap_or(Value::Null),
        "UsageMetric": record.get("UsageMetric").cloned().unwrap_or(Value::Null),
    });
    if row.unit.is_some() {
        facts["Unit"] = record["Unit"].clone();
    }
    if row.value.is_some() {
        facts["Value"] = record["Value"].clone();
    }
    if row.description.is_some() {
        facts["Description"] = record["Description"].clone();
    }
    facts
}

/// The facts a pinned row expects, in the same shape.
fn expected_facts(row: &Row) -> Value {
    let mut facts = json!({
        "QuotaName": row.quota_name,
        "Adjustable": row.adjustable,
        "Period": row.period.map_or(Value::Null, |(value, unit)| json!({
            "PeriodValue": value,
            "PeriodUnit": unit,
        })),
        "UsageMetric": row
            .metric
            .as_ref()
            .map_or(Value::Null, |metric| metric.published()),
    });
    if let Some(unit) = row.unit {
        facts["Unit"] = json!(unit);
    }
    if let Some(value) = row.value {
        facts["Value"] = json!(value);
    }
    if let Some(description) = row.description {
        facts["Description"] = json!(description);
    }
    facts
}

/// Every catalog this suite covers, each indexed by its rows' `QuotaCode`.
async fn catalogs(caller: &Client) -> BTreeMap<&'static str, BTreeMap<String, Value>> {
    let mut catalogs = BTreeMap::new();
    for service_code in SERVICE_CODES {
        catalogs.insert(*service_code, default_quotas_by_code(caller, service_code).await);
    }
    catalogs
}

/// A row published under a `QuotaCode` reports the facts of THAT code's quota, through the
/// listing and through the single default read alike.
#[tokio::test]
async fn a_published_code_reports_its_own_quotas_facts() {
    let engine = emulator();
    let caller = client(&engine, "us-west-2");
    let catalogs = catalogs(&caller).await;

    for row in &rows() {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let wanted = expected_facts(row);

        let listed = catalogs[row.service_code]
            .get(row.quota_code)
            .unwrap_or_else(|| panic!("case {case}: the published catalog must carry this code"));
        assert_eq!(
            facts(listed, row),
            wanted,
            "case {case} in ListAWSDefaultServiceQuotas: expected {wanted}, got {listed}"
        );

        let single = caller
            .ok(
                "GetAWSDefaultServiceQuota",
                json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code}),
            )
            .await["Quota"]
            .clone();
        assert_eq!(
            facts(&single, row),
            wanted,
            "case {case} in GetAWSDefaultServiceQuota: expected {wanted}, got {single}"
        );
    }
}

/// One code carries one quota and one quota is published under one code: a plane whose code
/// a sourced binding took answers that code no longer, and no catalog publishes one quota
/// name twice.
#[tokio::test]
async fn a_displaced_plane_leaves_the_code_it_moved_off() {
    let engine = emulator();
    let caller = client(&engine, "eu-central-1");
    let catalogs = catalogs(&caller).await;

    // `(ServiceCode, the code a sourced binding took, the name the plane it displaced had
    // been published under)`: the code reports its OWN quota, so the displaced plane's name
    // is not what answers there.
    const DISPLACED: &[(&str, &str, &str)] = &[
        ("cassandra", "L-324B5396", "Max number of tables per AWS Region"),
        ("cassandra", "L-7F2EAE05", "Max nested depth per UDT"),
        ("cassandra", "L-FDBA801F", "Max number of columns per partition key"),
        (
            "cloudtrail",
            "L-C9DC023A",
            "Transactions per second (TPS) for the GetResourcePolicy API",
        ),
        ("cloudtrail", "L-46286FE1", "Event selectors per trail"),
        ("cloudtrail", "L-CA6CC904", "Query results retention period"),
        (
            "codeartifact",
            "L-3072382D",
            "GetPackageVersionAsset requests per second",
        ),
        (
            "codeartifact",
            "L-6C12FB34",
            "DescribePackageVersion requests per second",
        ),
        (
            "codedeploy",
            "L-B0CB7B38",
            "Deployments in progress to a single instance",
        ),
        (
            "codedeploy",
            "L-BB837EF6",
            "Deployment groups an on-premises instance can be in",
        ),
        ("codedeploy", "L-B8C6A115", "Lifecycle event hooks in a deployment"),
        (
            "codedeploy",
            "L-696A9A65",
            "Amazon EC2 tag filters in a deployment group",
        ),
        ("codepipeline", "L-ABB870A7", "Maximum timeout for deploy actions"),
        ("codepipeline", "L-F2AD11A6", "Maximum timeout for source actions"),
        ("codepipeline", "L-CE1F2EE9", "Total tags per pipeline"),
        (
            "codepipeline",
            "L-F8F56C9F",
            "Months of pipeline execution history",
        ),
    ];

    for (service_code, code, displaced) in DISPLACED {
        let case = format!("{service_code}/{code}");
        let row = catalogs[service_code]
            .get(*code)
            .unwrap_or_else(|| panic!("case {case}: the published catalog must carry this code"));
        assert_ne!(
            row["QuotaName"].as_str(),
            Some(*displaced),
            "case {case}: expected the quota AWS publishes under this code rather than the \
             displaced {displaced:?}, got {row}"
        );
    }

    for service_code in SERVICE_CODES {
        let mut by_name: BTreeMap<&str, &str> = BTreeMap::new();
        for (code, quota) in &catalogs[service_code] {
            let name = quota["QuotaName"].as_str().unwrap_or_default();
            assert!(
                !name.is_empty(),
                "case {service_code}/{code}: expected the quota's own name, got {quota}"
            );
            if let Some(held) = by_name.insert(name, code) {
                panic!(
                    "case {service_code} {name:?}: one quota is published under one code, got \
                     both {held} and {code}"
                );
            }
        }
    }
}

/// The table spans the class it asserts: nine services, several units, both adjustabilities,
/// every window shape and both metric shapes — so the rule cannot pass by matching one
/// recording's row shape.
#[test]
fn the_pinned_table_spans_the_class() {
    let rows = rows();
    let services: BTreeSet<&str> = rows.iter().map(|row| row.service_code).collect();
    assert_eq!(
        services.len(),
        SERVICE_CODES.len(),
        "expected a row from each covered catalog, got {services:?}"
    );

    let units: BTreeSet<Option<&str>> = rows.iter().map(|row| row.unit).collect();
    assert!(
        units.len() >= 5,
        "expected the table to span the units a measured plane is published in, got {units:?}"
    );

    let windows: BTreeSet<Option<(i32, &str)>> = rows.iter().map(|row| row.period).collect();
    assert_eq!(
        windows.len(),
        3,
        "expected the table to span the one-second window, the one-minute window and no \
         window at all, got {windows:?}"
    );

    assert!(
        rows.iter().any(|row| row.adjustable) && rows.iter().any(|row| !row.adjustable),
        "expected the table to span both adjustabilities"
    );
    assert!(
        rows.iter().any(|row| row
            .metric
            .as_ref()
            .is_some_and(|metric| metric.metric_name == "CallCount"))
            && rows.iter().any(|row| row.metric.is_none()),
        "expected the table to span the metric shapes a row publishes"
    );

    let limits: BTreeSet<u64> = rows
        .iter()
        .filter_map(|row| row.value.map(|value| value as u64))
        .collect();
    assert!(
        limits.len() >= 8 && limits.contains(&1) && limits.contains(&51_200),
        "expected the table to span the magnitudes a published limit takes, got {limits:?}"
    );
}
