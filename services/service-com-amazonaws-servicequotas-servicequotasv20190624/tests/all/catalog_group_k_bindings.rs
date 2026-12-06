// SPDX-License-Identifier: CC0-1.0

//! A `ServiceCode` Service Quotas publishes default quotas for answers
//! `ListAWSDefaultServiceQuotas` with a NON-EMPTY `Quotas` list, one record per published
//! default quota, and the record published under a `QuotaCode` carries the `QuotaName`,
//! `Value`, `Unit`, `Adjustable`, `GlobalQuota`, `Period` and `UsageMetric` of the quota AWS
//! publishes UNDER THAT CODE — never a neighbouring quota's, and never nothing.
//!
//! The rule is asserted here over the ten catalogs this suite covers (`codeguru-reviewer`,
//! `docdb-elastic`, `eks-mcp`, `elemental-inference`, `emr-containers`, `entityresolution`,
//! `evidently`, `fargate`, `frauddetector` and `gameliftstreams`):
//!
//! * COVERAGE: each of the ten resolves with rows rather than with the empty list a code
//!   whose published rows no source states falls back to.
//! * BINDING: each pinned code reports its own quota's facts, through
//!   `ListAWSDefaultServiceQuotas`, through the single `GetAWSDefaultServiceQuota` read and
//!   through the applied `GetServiceQuota` read alike.
//! * IDENTITY: within each catalog one code carries one quota and one quota is published
//!   under one code.
//!
//! SOURCE: AWS's published Service Quotas data for each of the ten service codes (what
//! `aws service-quotas list-aws-default-service-quotas --service-code <code>` reports) and
//! the recorded default-quota listing of each code for which `QuotaCode` names which quota,
//! as `src/state/quota_rows/<code>.rs` carries them. A published member no source available
//! here states is a choice of this catalog rather than a published fact, so a row leaves it
//! out of the pinning ([`Row::value`] and [`Row::description`] are `None` for such a member)
//! and this suite asserts nothing about it.
//!
//! The table spans the class rather than one recording's row: ten services; counted account
//! planes beside per-operation throttle rates, burst allowances, launch rates, per-parent
//! counts and per-location capacity; the `None` unit beside `Count`; adjustable beside fixed
//! rows; limits from 0 to 100 000 000; the five-minute resource-count window beside rows
//! with no window at all; and rows metered by a `ResourceCount`, by a `CallCount` and by
//! nothing.
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`, `call_count`,
//! `resource_count`) is the one `quota_workflow.rs` owns.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::quota_workflow::{
    call_count, client, default_quotas_by_code, emulator, resource_count, Client, Metric,
};

/// The ten catalogs this suite covers.
const SERVICE_CODES: &[&str] = &[
    "codeguru-reviewer",
    "docdb-elastic",
    "eks-mcp",
    "elemental-inference",
    "emr-containers",
    "entityresolution",
    "evidently",
    "fargate",
    "frauddetector",
    "gameliftstreams",
];

/// The `AWS/Usage` display name Amazon EMR on EKS publishes its call counts under.
const EMR_CONTAINERS_USAGE: &str = "EMR Containers";

/// The `AWS/Usage` display name Amazon GameLift Streams publishes its GPU counts under.
const GAMELIFTSTREAMS_USAGE: &str = "GameLift Streams";

/// The window CloudWatch publishes an `AWS/Usage` resource count over, which is the `Period`
/// a row metered by one carries.
const RESOURCE_COUNT_WINDOW: (i32, &str) = (5, "MINUTE");

/// One published row: the code, and the facts the service publishes under it.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    /// The published `Value`, where a source available here states it; `None` for a row
    /// whose quota is sourced but whose limit is not, which this suite leaves unpinned.
    value: Option<f64>,
    /// The published `Unit`: `None` for a counted plane, and the unit a service words its
    /// counts with where it words them its own way.
    unit: &'static str,
    adjustable: bool,
    /// The published `Description`, where a source available here states it.
    description: Option<&'static str>,
    /// `(PeriodValue, PeriodUnit)`, for a row published over a window.
    period: Option<(i32, &'static str)>,
    /// The `AWS/Usage` series the row is metered by, where it publishes one.
    metric: Option<Metric>,
}

/// A counted plane with nothing else published about it: the shape most of these rows take,
/// so the rows that differ state only what differs.
fn counted(
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
) -> Row {
    Row {
        service_code,
        quota_code,
        quota_name,
        value: Some(value),
        unit: "None",
        adjustable: true,
        description: None,
        period: None,
        metric: None,
    }
}

/// The rows this suite pins, service by service.
fn rows() -> Vec<Row> {
    vec![
        // codeguru-reviewer — the account's code-review plane, the one row this catalog
        // cites for the service, published with the sentence that states the month the
        // reviews are counted over.
        Row {
            description: Some(
                "The maximum number of code reviews per account per month in the current \
                 region.",
            ),
            ..counted("codeguru-reviewer", "L-F5129FC6", "Allowed Code Reviews", 5000.0)
        },
        // docdb-elastic — the account's cluster planes, its manual snapshots and the vCPUs
        // the clusters may add up to, all published as adjustable.
        counted(
            "docdb-elastic",
            "L-00CE4D32",
            "Manual cluster snapshots",
            20.0,
        ),
        counted("docdb-elastic", "L-B3699347", "Elastic clusters", 20.0),
        counted(
            "docdb-elastic",
            "L-BA054AA8",
            "Elastic clusters vCPU limit",
            1024.0,
        ),
        // The two planes of this service published as ones that cannot be raised: the
        // shards of ONE cluster, and the tags of one resource.
        Row {
            adjustable: false,
            ..counted(
                "docdb-elastic",
                "L-5CF76496",
                "Shards per elastic cluster",
                32.0,
            )
        },
        Row {
            adjustable: false,
            ..counted("docdb-elastic", "L-A5B61A35", "Tags per resource", 50.0)
        },
        // eks-mcp — the request rate a caller may keep up and the burst beside it, both
        // published as quotas that cannot be raised.
        Row {
            adjustable: false,
            ..counted("eks-mcp", "L-87AD797A", "Rate of EKS MCP requests", 2.0)
        },
        Row {
            adjustable: false,
            ..counted(
                "eks-mcp",
                "L-C59CF311",
                "Burst rate of EKS MCP requests",
                10.0,
            )
        },
        // elemental-inference — the burst rate of each operation this service throttles,
        // published as quotas that cannot be raised, beside the account's adjustable
        // dictionary count; all of them in this service's `Count` unit rather than under
        // the `None` most services publish a count with.
        Row {
            unit: "Count",
            adjustable: false,
            ..counted(
                "elemental-inference",
                "L-108A9B78",
                "Request rate for CreateFeed, in a burst",
                30.0,
            )
        },
        Row {
            unit: "Count",
            ..counted(
                "elemental-inference",
                "L-6FCCF60B",
                "Total dictionaries per account",
                10.0,
            )
        },
        Row {
            unit: "Count",
            adjustable: false,
            ..counted(
                "elemental-inference",
                "L-311DEE9A",
                "Request rate for PutMedia, in a burst",
                5.0,
            )
        },
        Row {
            unit: "Count",
            adjustable: false,
            ..counted(
                "elemental-inference",
                "L-F477E895",
                "Request rate for DeleteFeed, in a burst",
                30.0,
            )
        },
        // emr-containers — the sustained rate of one control-plane operation and the burst
        // allowance of two others, each metered by ITS OWN operation's `AWS/Usage` call
        // count, so a client that wires up a throttle alarm reads the right series.
        Row {
            metric: Some(call_count(EMR_CONTAINERS_USAGE, "DeleteVirtualCluster")),
            ..counted(
                "emr-containers",
                "L-A95AA2BC",
                "DeleteVirtualCluster API throttle rate quota",
                1.0,
            )
        },
        Row {
            metric: Some(call_count(EMR_CONTAINERS_USAGE, "CancelJobRun")),
            ..counted(
                "emr-containers",
                "L-752AC3ED",
                "CancelJobRun API throttle burst quota",
                25.0,
            )
        },
        Row {
            metric: Some(call_count(
                EMR_CONTAINERS_USAGE,
                "DescribeSecurityConfiguration",
            )),
            ..counted(
                "emr-containers",
                "L-6DDC2BC3",
                "DescribeSecurityConfiguration API throttle burst quota",
                25.0,
            )
        },
        // entityresolution — the concurrency of each kind of job, published as quotas that
        // cannot be raised, beside the adjustable schema-mapping and per-workflow record
        // planes.
        Row {
            adjustable: false,
            ..counted(
                "entityresolution",
                "L-6FC8FD6D",
                "Concurrent matching jobs",
                1.0,
            )
        },
        Row {
            adjustable: false,
            ..counted(
                "entityresolution",
                "L-0A2F654F",
                "Concurrent ID mapping jobs",
                1.0,
            )
        },
        counted("entityresolution", "L-00E43259", "Schema mappings", 50.0),
        counted(
            "entityresolution",
            "L-C5007B10",
            "Records per rule-based matching workflow",
            100_000_000.0,
        ),
        // evidently — the account's event-ingestion rate, the per-project launch and
        // experiment planes, and the account's project count.
        counted(
            "evidently",
            "L-2992F357",
            "Rate of PostProjectEvents requests",
            1000.0,
        ),
        counted(
            "evidently",
            "L-63083ACB",
            "Total launches per project",
            500.0,
        ),
        counted(
            "evidently",
            "L-E477E349",
            "Total experiments per project",
            500.0,
        ),
        counted("evidently", "L-B63A538F", "Projects per AWS account", 50.0),
        // fargate — the launch-rate planes of the two capacity models, sustained and burst,
        // all published as adjustable.
        counted(
            "fargate",
            "L-FAA52651",
            "Fargate Spot Sustained Launch Rate",
            20.0,
        ),
        counted(
            "fargate",
            "L-6BAD92DD",
            "Fargate On-Demand Burst Launch Rate",
            100.0,
        ),
        counted(
            "fargate",
            "L-F6E37E82",
            "Fargate Spot Burst Launch Rate",
            100.0,
        ),
        // The On-Demand sustained plane, whose own published figure no source available
        // here states: the catalog carries the figure of its CLASS, so this suite pins the
        // quota the code publishes and leaves the limit unpinned.
        Row {
            value: None,
            ..counted(
                "fargate",
                "L-551A4E9D",
                "Fargate On-Demand Sustained Launch Rate",
                0.0,
            )
        },
        // frauddetector — the rule-engine, model-version and training planes, every one of
        // which this service publishes as a quota that cannot be raised.
        Row {
            adjustable: false,
            ..counted("frauddetector", "L-A8E1A12A", "Outcomes per account", 5000.0)
        },
        Row {
            adjustable: false,
            ..counted("frauddetector", "L-EB925C6F", "Detectors per account", 100.0)
        },
        Row {
            adjustable: false,
            ..counted("frauddetector", "L-17F80A78", "Versions per model", 200.0)
        },
        Row {
            adjustable: false,
            ..counted("frauddetector", "L-4CB84A5D", "Rules per account", 5000.0)
        },
        Row {
            adjustable: false,
            ..counted(
                "frauddetector",
                "L-9729D5BB",
                "Total concurrent training jobs",
                3.0,
            )
        },
        // gameliftstreams — the per-location GPU capacity of each stream class: a capacity
        // that starts at none, metered by THAT location's own `AWS/Usage` resource count and
        // published over the window those counts are reported on.
        Row {
            period: Some(RESOURCE_COUNT_WINDOW),
            metric: Some(resource_count(GAMELIFTSTREAMS_USAGE, "Gen6nGPU-AP-South-1")),
            ..counted("gameliftstreams", "L-71AE9182", "Gen6n GPUs, ap-south-1", 0.0)
        },
        Row {
            period: Some(RESOURCE_COUNT_WINDOW),
            metric: Some(resource_count(GAMELIFTSTREAMS_USAGE, "Gen5nGPU-EU-West-1")),
            ..counted("gameliftstreams", "L-9DE2CD9C", "Gen5n GPUs, eu-west-1", 0.0)
        },
    ]
}

/// The facts of `record` this suite compares, in the shape [`expected_facts`] builds: the
/// members `row` names a published value for.
fn facts(record: &Value, row: &Row) -> Value {
    let mut facts = json!({
        "QuotaName": record["QuotaName"],
        "Unit": record["Unit"],
        "Adjustable": record["Adjustable"],
        "GlobalQuota": record["GlobalQuota"],
        "Period": record.get("Period").cloned().unwrap_or(Value::Null),
        "UsageMetric": record.get("UsageMetric").cloned().unwrap_or(Value::Null),
    });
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
        "Unit": row.unit,
        "Adjustable": row.adjustable,
        // A published default quota of these services is counted per Region, never
        // account-wide.
        "GlobalQuota": false,
        "Period": row.period.map_or(Value::Null, |(value, unit)| json!({
            "PeriodValue": value,
            "PeriodUnit": unit,
        })),
        "UsageMetric": row
            .metric
            .as_ref()
            .map_or(Value::Null, Metric::published),
    });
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
        catalogs.insert(
            *service_code,
            default_quotas_by_code(caller, service_code).await,
        );
    }
    catalogs
}

/// RULE: a `ServiceCode` the catalog publishes quotas for answers with ROWS, and the row
/// published under a `QuotaCode` reports the facts of THAT code's quota — through the
/// listing, the single default read and the applied read alike.
#[tokio::test]
async fn a_published_code_reports_its_own_quotas_facts() {
    let engine = emulator();
    let caller = client(&engine, "us-west-2");
    let catalogs = catalogs(&caller).await;

    for row in &rows() {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let wanted = expected_facts(row);
        let pair = json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code});

        let listed = catalogs[row.service_code]
            .get(row.quota_code)
            .unwrap_or_else(|| panic!("case {case}: the published catalog must carry this code"));
        assert_eq!(
            facts(listed, row),
            wanted,
            "case {case} in ListAWSDefaultServiceQuotas: expected {wanted}, got {listed}"
        );

        let single = caller.ok("GetAWSDefaultServiceQuota", pair.clone()).await["Quota"].clone();
        assert_eq!(
            facts(&single, row),
            wanted,
            "case {case} in GetAWSDefaultServiceQuota: expected {wanted}, got {single}"
        );

        // The applied plane is keyed on the same code: nothing has been applied, so the
        // value in force is the published default and the quota resolved is the same one.
        let applied = caller.ok("GetServiceQuota", pair).await["Quota"].clone();
        assert_eq!(
            (
                applied["QuotaName"].clone(),
                applied["Value"].clone(),
                applied["Unit"].clone(),
            ),
            (
                listed["QuotaName"].clone(),
                listed["Value"].clone(),
                listed["Unit"].clone(),
            ),
            "case {case} in GetServiceQuota: expected the same quota's record, got {applied}"
        );
    }
}

/// RULE: within one catalog a code carries one quota and a quota is published under one
/// code, and every row sits in AWS's minted `L-` namespace under the service's own code,
/// with the ARN form an AWS default carries.
#[tokio::test]
async fn each_catalog_publishes_one_row_per_code_and_quota() {
    let engine = emulator();
    let region = "eu-central-1";
    let caller = client(&engine, region);
    let catalogs = catalogs(&caller).await;

    for service_code in SERVICE_CODES {
        let mut by_name: BTreeMap<&str, &str> = BTreeMap::new();
        for (code, quota) in &catalogs[service_code] {
            let case = format!("{service_code}/{code}");
            assert!(
                code.starts_with("L-"),
                "case {case}: every published row is keyed on the code AWS assigns the quota, \
                 got {code:?}"
            );
            assert_eq!(
                quota["QuotaArn"],
                json!(format!(
                    "arn:aws:servicequotas:{region}::{service_code}/{code}"
                )),
                "case {case}: a default quota's ARN names the Region and no account, got {quota}"
            );
            assert_eq!(
                quota["ServiceCode"],
                json!(service_code),
                "case {case}: expected the service's own code, got {quota}"
            );
            let name = quota["QuotaName"].as_str().unwrap_or_default();
            assert!(
                !name.is_empty(),
                "case {case}: expected the quota's own name, got {quota}"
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

/// The table spans the class it asserts: ten services, both units, both adjustabilities,
/// both window shapes and every metric shape — so the rule cannot pass by matching one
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

    let units: BTreeSet<&str> = rows.iter().map(|row| row.unit).collect();
    assert_eq!(
        units,
        BTreeSet::from(["None", "Count"]),
        "expected the table to span the units these catalogs publish a count in, got {units:?}"
    );

    let windows: BTreeSet<Option<(i32, &str)>> = rows.iter().map(|row| row.period).collect();
    assert_eq!(
        windows.len(),
        2,
        "expected the table to span the resource-count window and no window at all, got \
         {windows:?}"
    );

    assert!(
        rows.iter().any(|row| row.adjustable) && rows.iter().any(|row| !row.adjustable),
        "expected the table to span both adjustabilities"
    );

    let metrics: BTreeSet<Option<&str>> = rows
        .iter()
        .map(|row| row.metric.as_ref().map(|metric| metric.metric_name))
        .collect();
    assert_eq!(
        metrics,
        BTreeSet::from([None, Some("CallCount"), Some("ResourceCount")]),
        "expected the table to span the metric shapes a row publishes, got {metrics:?}"
    );

    let limits: BTreeSet<u64> = rows
        .iter()
        .filter_map(|row| row.value.map(|value| value as u64))
        .collect();
    assert!(
        limits.len() >= 8 && limits.contains(&0) && limits.contains(&100_000_000),
        "expected the table to span the magnitudes a published limit takes, got {limits:?}"
    );
}
