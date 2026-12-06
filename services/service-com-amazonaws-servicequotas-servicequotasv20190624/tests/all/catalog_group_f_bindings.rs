// SPDX-License-Identifier: CC0-1.0

//! A published default-quota row is a SELF-CONSISTENT record of ONE quota: the row a
//! catalog publishes under a `QuotaCode` carries the `QuotaName`, `Value`, `Unit`,
//! `Adjustable`, `Period`, `UsageMetric` and `Description` of the quota AWS publishes under
//! THAT code — never a neighbouring quota's — and a code AWS publishes answers a row rather
//! than nothing.
//!
//! The rule is asserted here over the eight catalogs whose bindings this suite covers
//! (`dynamodb`, `ebs`, `ecr`, `elasticfilesystem`, `elasticloadbalancing`, `rds`, `redshift`
//! and `s3`):
//!
//! * BINDING: each pinned code appears exactly once in its service's published catalog and
//!   reports its own quota's facts, through `ListAWSDefaultServiceQuotas` and through the
//!   single `GetAWSDefaultServiceQuota` read alike.
//! * IDENTITY: within each catalog one code carries one quota and one quota is published
//!   under one code, so a plane whose code a sourced binding took answers that code no
//!   longer — it is published under the code AWS publishes it under, or (where no source
//!   states which code that is) under no row at all.
//!
//! SOURCE: AWS's published Service Quotas data for each of the eight service codes (what
//! `aws service-quotas list-aws-default-service-quotas --service-code <code>` reports) and
//! the recorded default-quota listing of each code for which `QuotaCode` names which quota,
//! as `src/state/quota_rows/<code>.rs` carries them. A member no source available here
//! states is a choice of this catalog rather than a published fact, so a row leaves it out
//! of the pinning ([`Row::value`] and [`Row::description`] are `None` for such a member) and
//! this suite asserts nothing about it.
//!
//! The table spans the class rather than one recording's row: eight services; counted planes
//! beside per-API request rates, throughput and size planes and a wait measured in time;
//! `None` beside `Megabytes`, `Seconds`, `Terabytes` and `Gigabytes` units; adjustable
//! beside fixed rows; limits from 5 to 100 000; the one-second window beside the five-minute
//! window a resource count is published over, the one-hour window Amazon RDS publishes its
//! counts over and rows with no window at all; and rows metered by a `CallCount`, by a
//! `ResourceCount` and by nothing.
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`, `resource_count`,
//! `call_count`) is the one `quota_workflow.rs` owns.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::quota_workflow::{
    call_count, client, default_quotas_by_code, emulator, resource_count, Client, Metric,
};

/// The eight catalogs this suite covers.
const SERVICE_CODES: &[&str] = &[
    "dynamodb",
    "ebs",
    "ecr",
    "elasticfilesystem",
    "elasticloadbalancing",
    "rds",
    "redshift",
    "s3",
];

/// One published row: the code, and the facts the service publishes under it.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    /// The published `Value`, where a source available here states it; `None` for a row
    /// whose quota is sourced but whose limit is not, which this suite leaves unpinned.
    value: Option<f64>,
    unit: &'static str,
    adjustable: bool,
    /// The published `Description`, where a source available here states it; `None` for a
    /// row the catalog words in its service's own voice.
    description: Option<&'static str>,
    /// `(PeriodValue, PeriodUnit)`, for a row published over a window.
    period: Option<(i32, &'static str)>,
    /// The `AWS/Usage` series the row is metered by, where it publishes one.
    metric: Option<Metric>,
}

/// The page of the Amazon DynamoDB Developer Guide the incremental-export rows close on.
macro_rules! export_guide {
    () => {
        "https://docs.aws.amazon.com/amazondynamodb/latest/developerguide/ServiceQuotas.html\
         #limits-table-export"
    };
}

/// The rows this suite pins, service by service.
fn rows() -> Vec<Row> {
    vec![
        // dynamodb — the incremental-export family: the concurrent data size such exports
        // may hold together, the maximum and the minimum export period, and the requests of
        // theirs that may be in flight.
        Row {
            service_code: "dynamodb",
            quota_code: "L-2A593B99",
            quota_name: "Maximum Incremental Export concurrent data size",
            value: Some(100.0),
            unit: "Terabytes",
            adjustable: true,
            description: None,
            period: None,
            metric: None,
        },
        Row {
            service_code: "dynamodb",
            quota_code: "L-6F30DCE1",
            quota_name: "Maximum Incremental Export period window",
            value: Some(24.0),
            unit: "None",
            adjustable: false,
            description: Some(concat!(
                "The limit on the maximum export period (in hours) for an incremental \
                 export request. For more information, see ",
                export_guide!()
            )),
            period: None,
            metric: None,
        },
        Row {
            service_code: "dynamodb",
            quota_code: "L-C2098644",
            quota_name: "Minimum Incremental Export period window",
            value: Some(15.0),
            unit: "None",
            adjustable: false,
            description: Some(concat!(
                "The limit on the minimum export period (in minutes) for an incremental \
                 export request. For more information, see ",
                export_guide!()
            )),
            period: None,
            metric: None,
        },
        Row {
            service_code: "dynamodb",
            quota_code: "L-D98E8184",
            quota_name: "Maximum Incremental Export concurrent requests",
            value: Some(300.0),
            unit: "None",
            adjustable: true,
            description: Some(concat!(
                "Maximum limit on number of in flight incremental export requests. For \
                 more information, see ",
                export_guide!()
            )),
            period: None,
            metric: None,
        },
        // ebs — one plane counted for the account beside two of the EBS direct-API rates,
        // which carry the one-second window and no usage metric.
        Row {
            service_code: "ebs",
            quota_code: "L-07399329",
            quota_name: "In-progress snapshot restores from archive per account",
            value: Some(5.0),
            unit: "None",
            adjustable: true,
            description: Some(
                "The maximum number of in-progress snapshot restores from archive per \
                 account.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "ebs",
            quota_code: "L-94D7AB7D",
            quota_name: "StartSnapshot pending snapshots per account",
            value: Some(100.0),
            unit: "None",
            adjustable: false,
            description: None,
            period: None,
            metric: None,
        },
        Row {
            service_code: "ebs",
            quota_code: "L-C125AE42",
            quota_name: "GetSnapshotBlock requests per account",
            value: None,
            unit: "None",
            adjustable: true,
            description: Some(
                "The maximum number of GetSnapshotBlock requests allowed per account.",
            ),
            period: Some((1, "SECOND")),
            metric: None,
        },
        Row {
            service_code: "ebs",
            quota_code: "L-DB2FBAA1",
            quota_name: "ListChangedBlocks requests per account",
            value: Some(50.0),
            unit: "None",
            adjustable: false,
            description: Some(
                "The maximum number of ListChangedBlocks requests allowed per account.",
            ),
            period: Some((1, "SECOND")),
            metric: None,
        },
        // ecr — the image-scan plane of a rolling day beside the two push/pull-path rates,
        // each metered by its own API's call count.
        Row {
            service_code: "ecr",
            quota_code: "L-0A556EFC",
            quota_name: "Basic image scans per 24 hours",
            value: Some(100_000.0),
            unit: "None",
            adjustable: false,
            description: None,
            period: None,
            metric: None,
        },
        Row {
            service_code: "ecr",
            quota_code: "L-A1670B10",
            quota_name: "Rate of UploadLayerPart requests",
            value: Some(500.0),
            unit: "None",
            adjustable: true,
            description: Some(
                "The maximum number of UploadLayerPart requests that you can make per second \
                 in the current Region.",
            ),
            period: Some((1, "SECOND")),
            metric: Some(call_count("ECR", "UploadLayerPart")),
        },
        Row {
            service_code: "ecr",
            quota_code: "L-A60A366D",
            quota_name: "Rate of GetDownloadUrlForLayer requests",
            value: Some(3000.0),
            unit: "None",
            adjustable: true,
            description: Some(
                "The maximum number of GetDownloadUrlForLayer requests that you can make per \
                 second in the current Region. When an image is pulled, the \
                 GetDownloadUrlForLayer API is called once per image layer that is not \
                 already cached. If you request a quota increase for this API, review your \
                 BatchGetImage usage as well.",
            ),
            period: Some((1, "SECOND")),
            metric: Some(call_count("ECR", "GetDownloadUrlForLayer")),
        },
        // elasticfilesystem — a throughput plane in megabytes per second, a wait measured in
        // seconds, a counted plane and the file-operation rate of a file system.
        Row {
            service_code: "elasticfilesystem",
            quota_code: "L-BFB6FB19",
            quota_name: "Provisioned throughput",
            value: Some(3414.0),
            unit: "Megabytes",
            adjustable: false,
            description: None,
            period: Some((1, "SECOND")),
            metric: None,
        },
        Row {
            service_code: "elasticfilesystem",
            quota_code: "L-1E30FF38",
            quota_name: "Minimum wait time between Provisioned Throughput decreases",
            value: Some(86_400.0),
            unit: "Seconds",
            adjustable: false,
            description: None,
            period: None,
            metric: None,
        },
        Row {
            service_code: "elasticfilesystem",
            quota_code: "L-7391004C",
            quota_name: "Mount targets per VPC",
            value: Some(1400.0),
            unit: "None",
            adjustable: false,
            description: Some("The maximum number of EFS mount targets allowed for each VPC"),
            period: None,
            metric: None,
        },
        Row {
            service_code: "elasticfilesystem",
            quota_code: "L-336A920F",
            quota_name: "Rate of file system operations",
            value: Some(250_000.0),
            unit: "None",
            adjustable: false,
            description: Some(
                "The maximum number of file system operations per second for all connected \
                 clients for a file system using General Purpose performance mode. Data or \
                 metadata read operations consume one file operation, and data or metadata \
                 write operations consume five file operations.",
            ),
            period: None,
            metric: None,
        },
        // elasticloadbalancing — the target plane of one Network Load Balancer, the two
        // condition planes of a rule and the Classic plane of the Region, each metered by
        // the series its own plane's count is published under.
        Row {
            service_code: "elasticloadbalancing",
            quota_code: "L-EEF1AD04",
            quota_name: "Targets per Network Load Balancer",
            value: Some(3000.0),
            unit: "None",
            adjustable: true,
            description: None,
            period: None,
            metric: Some(resource_count(
                "Elastic Load Balancing",
                "TargetsPerNetworkLoadBalancer",
            )),
        },
        Row {
            service_code: "elasticloadbalancing",
            quota_code: "L-EBC0C08B",
            quota_name: "Condition Values per Rule",
            value: Some(5.0),
            unit: "None",
            adjustable: false,
            description: Some("The maximum number of condition values per Rule"),
            period: None,
            metric: Some(resource_count(
                "Elastic Load Balancing",
                "ConditionValuesPerRule",
            )),
        },
        Row {
            service_code: "elasticloadbalancing",
            quota_code: "L-A012D4E8",
            quota_name: "Condition Wildcards per Rule",
            value: Some(6.0),
            unit: "None",
            adjustable: false,
            description: Some("The maximum number of condition wildcards per Rule"),
            period: None,
            metric: Some(resource_count(
                "Elastic Load Balancing",
                "ConditionWildcardsPerRule",
            )),
        },
        Row {
            service_code: "elasticloadbalancing",
            quota_code: "L-E9E9831D",
            quota_name: "Classic Load Balancers per Region",
            value: Some(20.0),
            unit: "None",
            adjustable: true,
            description: Some("The maximum number of Classic Load Balancers per Region"),
            period: Some((5, "MINUTE")),
            metric: Some(resource_count(
                "Elastic Load Balancing",
                "ClassicLoadBalancersPerRegion",
            )),
        },
        // rds — two resource planes over the one-hour window this service publishes its
        // counts over, beside the two Data API planes it publishes with no window.
        Row {
            service_code: "rds",
            quota_code: "L-E094F43D",
            quota_name: "IAM roles per DB cluster",
            value: Some(5.0),
            unit: "None",
            adjustable: true,
            description: Some("The maximum number of IAM roles associated with a DB cluster"),
            period: Some((1, "HOUR")),
            metric: Some(resource_count("RDS", "DBClusterRoles")),
        },
        Row {
            service_code: "rds",
            quota_code: "L-48C6BF61",
            quota_name: "DB subnet groups",
            value: None,
            unit: "None",
            adjustable: true,
            description: None,
            period: Some((1, "HOUR")),
            metric: Some(resource_count("RDS", "DBSubnetGroups")),
        },
        Row {
            service_code: "rds",
            quota_code: "L-E79969BF",
            quota_name: "Data API maximum concurrent requests",
            value: Some(500.0),
            unit: "None",
            adjustable: false,
            description: Some(
                "The maximum number of Data API requests to an Aurora Serverless v1 DB \
                 cluster that use the same secret and can be processed at the same time. \
                 Additional requests are queued and processed as in-process requests \
                 complete.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "rds",
            quota_code: "L-BDB2F348",
            quota_name: "Data API maximum result set size",
            value: Some(1.0),
            unit: "Megabytes",
            adjustable: false,
            description: Some(
                "The maximum size of the database result set that can be returned by the \
                 Data API.",
            ),
            period: None,
            metric: None,
        },
        // redshift — three planes of the account and the snapshot-sharing plane of one AWS
        // KMS key, which the service publishes as fixed.
        Row {
            service_code: "redshift",
            quota_code: "L-58C8C0E8",
            quota_name: "Reserved nodes",
            value: Some(200.0),
            unit: "None",
            adjustable: true,
            description: None,
            period: None,
            metric: None,
        },
        Row {
            service_code: "redshift",
            quota_code: "L-2B30DCFE",
            quota_name: "Event subscriptions",
            value: Some(20.0),
            unit: "None",
            adjustable: true,
            description: None,
            period: None,
            metric: None,
        },
        Row {
            service_code: "redshift",
            quota_code: "L-BE12F428",
            quota_name: "Subnet groups",
            value: Some(50.0),
            unit: "None",
            adjustable: true,
            description: Some(
                "The maximum number of subnet groups for this account in the current AWS \
                 Region.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "redshift",
            quota_code: "L-7097B286",
            quota_name: "AWS accounts that you can authorize to restore a snapshot per AWS \
                         KMS key",
            value: Some(100.0),
            unit: "None",
            adjustable: false,
            description: Some(
                "The maximum number of AWS accounts that you can authorize to restore a \
                 snapshot, per KMS key.",
            ),
            period: None,
            metric: None,
        },
        // s3 — the tag plane of one OBJECT, the part planes of a multipart upload and the
        // two Multi-Region Access Point planes.
        Row {
            service_code: "s3",
            quota_code: "L-6AF88990",
            quota_name: "Object tags",
            value: Some(10.0),
            unit: "None",
            adjustable: false,
            description: Some("The maximum number of tags you can assign to an Amazon S3 object"),
            period: None,
            metric: None,
        },
        Row {
            service_code: "s3",
            quota_code: "L-DEBF781C",
            quota_name: "Parts",
            value: Some(10_000.0),
            unit: "None",
            adjustable: false,
            description: Some("The maximum number of Amazon S3 object parts per Multipart upload"),
            period: None,
            metric: None,
        },
        Row {
            service_code: "s3",
            quota_code: "L-2A85EAC1",
            quota_name: "Maximum part size",
            value: Some(5.0),
            unit: "Gigabytes",
            adjustable: false,
            description: Some(
                " The maximum size (in GB) of an Amazon S3 object part in a Multipart upload \
                 using the API",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "s3",
            quota_code: "L-2431D3AF",
            quota_name: "Multi-Region Access Point Regions",
            value: Some(20.0),
            unit: "None",
            adjustable: false,
            description: Some("Maximum Regions per Multi-Region Access Point."),
            period: None,
            metric: None,
        },
        Row {
            service_code: "s3",
            quota_code: "L-881EA1F4",
            quota_name: "Multi-Region Access Points",
            value: Some(100.0),
            unit: "None",
            adjustable: false,
            description: Some("Multi-Region Access Points per Account."),
            period: None,
            metric: None,
        },
    ]
}

/// The facts of `record` this suite compares, in the shape `expected_facts` builds: the
/// members `row` names a published value for.
fn facts(record: &Value, row: &Row) -> Value {
    let mut facts = json!({
        "QuotaName": record["QuotaName"],
        "Unit": record["Unit"],
        "Adjustable": record["Adjustable"],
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
        "Period": row.period.map_or(Value::Null, |(value, unit)| json!({
            "PeriodValue": value,
            "PeriodUnit": unit,
        })),
        "UsageMetric": row
            .metric
            .as_ref()
            .map_or(Value::Null, |metric| metric.published()),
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

    // `(ServiceCode, the code a sourced binding took, the name the plane it displaced is
    // published under)`: the code reports its OWN quota, so the displaced plane's name is
    // not what answers there.
    const DISPLACED: &[(&str, &str, &str)] = &[
        (
            "dynamodb",
            "L-D98E8184",
            "Table-level write throughput limit (On-demand mode)",
        ),
        ("ebs", "L-C125AE42", "Attachments per Multi-Attach enabled volume"),
        (
            "ebs",
            "L-DB2FBAA1",
            "Snapshots with fast snapshot restore enabled per Region",
        ),
        ("ecr", "L-0A556EFC", "Images per repository"),
        ("ecr", "L-A1670B10", "Rate of DeleteRepository requests"),
        (
            "elasticfilesystem",
            "L-1E30FF38",
            "Mount targets per file system per Availability Zone",
        ),
        (
            "elasticfilesystem",
            "L-BFB6FB19",
            "Rate of DescribeFileSystems requests",
        ),
        (
            "elasticloadbalancing",
            "L-EEF1AD04",
            "Security groups per load balancer",
        ),
        ("elasticloadbalancing", "L-EBC0C08B", "Target groups per Region"),
        (
            "elasticloadbalancing",
            "L-A012D4E8",
            "Targets per target group per Network Load Balancer",
        ),
        ("s3", "L-6AF88990", "Tags per resource"),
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

/// The table spans the class it asserts: eight services, several units, both
/// adjustabilities, every window shape and all three metric shapes — so the rule cannot
/// pass by matching one recording's row shape.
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
    assert!(
        units.len() >= 5,
        "expected the table to span the units a measured plane is published in, got {units:?}"
    );

    let windows: BTreeSet<Option<(i32, &str)>> = rows.iter().map(|row| row.period).collect();
    assert!(
        windows.len() >= 4,
        "expected the table to span the windows a row is published over, got {windows:?}"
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
            && rows.iter().any(|row| row
                .metric
                .as_ref()
                .is_some_and(|metric| metric.metric_name == "ResourceCount"))
            && rows.iter().any(|row| row.metric.is_none()),
        "expected the table to span the metric shapes a row publishes"
    );
}
