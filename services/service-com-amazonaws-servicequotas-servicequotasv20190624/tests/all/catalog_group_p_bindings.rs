// SPDX-License-Identifier: CC0-1.0

//! A published default-quota row is a SELF-CONSISTENT record of ONE quota, asserted over the
//! four catalogs this suite covers (`quicksight`, `rds`, `redshift` and `s3`).
//!
//! The rule: the row a catalog publishes under a `QuotaCode` carries the `QuotaName`,
//! `Value`, `Unit`, `Adjustable`, `Period`, `UsageMetric` and `Description` of the quota AWS
//! publishes UNDER THAT CODE — never a neighbouring quota's, never a sentence worded in this
//! emulator — and a code AWS publishes answers a row rather than nothing. So:
//!
//! * BINDING: each pinned code appears exactly once in its service's published catalog and
//!   reports its own quota's facts, through `ListAWSDefaultServiceQuotas` and through the
//!   single `GetAWSDefaultServiceQuota` read alike.
//! * SENTENCE: a row carries AWS's published text verbatim where this checkout can cite it
//!   and NO `Description` member at all where it cannot, so no client reads a sentence
//!   authored here.
//! * IDENTITY: within each catalog one code carries one quota and one quota is published
//!   under one code, so a plane whose code a sourced binding took answers that code no
//!   longer — it is published under the code AWS publishes it under, or under no row at all.
//!
//! SOURCE: AWS's published Service Quotas data for each of the four service codes (what
//! `aws service-quotas list-aws-default-service-quotas --service-code <code>` reports) and
//! the recorded default-quota listing of each code for which `QuotaCode` names which quota
//! and for the members it publishes under it, as `src/state/quota_rows/<code>.rs` carries
//! them. A member no source available here states is a choice of this catalog rather than a
//! published fact, so a row leaves it out of the pinning ([`Sentence::Unsourced`] for such a
//! sentence) and this suite asserts nothing about it.
//!
//! The table spans the class rather than one recording's row: four services; counted planes
//! beside planes measured in megabytes and gigabytes; `None` beside `Megabytes` and
//! `Gigabytes` units; adjustable beside fixed rows; limits from 5 to 60 000; the one-hour
//! window Amazon RDS publishes its resource counts over beside rows published over no window;
//! rows metered by an `AWS/Usage` resource count beside rows metered by nothing; and rows that
//! publish AWS's sentence beside rows that publish none.
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`, `resource_count`) is the one
//! `quota_workflow.rs` owns.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::quota_workflow::{
    client, default_quotas_by_code, emulator, resource_count, Client, Metric,
};

/// The four catalogs this suite covers.
const SERVICE_CODES: &[&str] = &["quicksight", "rds", "redshift", "s3"];

/// What a row publishes for `Description`.
enum Sentence {
    /// AWS's own published sentence, verbatim.
    Published(&'static str),
    /// AWS publishes NO sentence for this quota, so the row publishes no member at all.
    Unpublished,
    /// AWS publishes a sentence for this quota that no source available here states, so the
    /// row words one in its service's own voice: a choice of this catalog rather than a
    /// published fact, which this suite therefore does not pin.
    Unsourced,
}

/// One published row: the code, and the facts the service publishes under it.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    /// The published `Value`.
    value: f64,
    unit: &'static str,
    adjustable: bool,
    /// What the row publishes for `Description`.
    sentence: Sentence,
    /// `(PeriodValue, PeriodUnit)`, for a row published over a window.
    period: Option<(i32, &'static str)>,
    /// The `AWS/Usage` series the row is metered by, where it publishes one.
    metric: Option<Metric>,
}

/// The rows this suite pins, service by service.
fn rows() -> Vec<Row> {
    vec![
        // quicksight — the agent planes of the account and of one user, each a hard limit,
        // beside the two planes this service publishes no sentence for: the data capacity of
        // one index and the automation's credentials.
        Row {
            service_code: "quicksight",
            quota_code: "L-1389E97F",
            quota_name: "Maximum concurrent tool executions",
            value: 20.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum number of tool executions that can run concurrently within a \
                 conversation.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "quicksight",
            quota_code: "L-E653EE50",
            quota_name: "Maximum installed connectors",
            value: 100.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum number of connectors (A2A and MCP) a user can have installed.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "quicksight",
            quota_code: "L-CD711E4F",
            quota_name: "Maximum total artifact storage per user",
            value: 51_200.0,
            unit: "Megabytes",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum total size in megabytes (MBs) of all artifacts stored in a \
                 user's personal space.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "quicksight",
            quota_code: "L-2EDD261C",
            quota_name: "Maximum total data capacity of an index",
            value: 60_000.0,
            unit: "Megabytes",
            adjustable: false,
            sentence: Sentence::Unpublished,
            period: None,
            metric: None,
        },
        Row {
            service_code: "quicksight",
            quota_code: "L-29203CBA",
            quota_name: "Amazon Quick Automate Maximum Credentials",
            value: 200.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Unpublished,
            period: None,
            metric: None,
        },
        // rds — three resource planes metered over the one-hour window this service publishes
        // its counts over, the event subscriptions it publishes over none, and the Data API
        // plane whose sentence states what happens past the limit.
        Row {
            service_code: "rds",
            quota_code: "L-7B6409FD",
            quota_name: "DB instances",
            value: 40.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum number of DB instances allowed in this account in the current \
                 Region",
            ),
            period: Some((1, "HOUR")),
            metric: Some(resource_count("RDS", "DBInstances")),
        },
        Row {
            service_code: "rds",
            quota_code: "L-9B510759",
            quota_name: "Manual DB cluster snapshots",
            value: 100.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published("The maximum number of manual DB cluster snapshots"),
            period: Some((1, "HOUR")),
            metric: Some(resource_count("RDS", "ManualClusterSnapshots")),
        },
        Row {
            service_code: "rds",
            quota_code: "L-E094F43D",
            quota_name: "IAM roles per DB cluster",
            value: 5.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published("The maximum number of IAM roles associated with a DB cluster"),
            period: Some((1, "HOUR")),
            metric: Some(resource_count("RDS", "DBClusterRoles")),
        },
        Row {
            service_code: "rds",
            quota_code: "L-A59F4C87",
            quota_name: "Event subscriptions",
            value: 20.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published("The maximum number of event subscriptions"),
            period: None,
            metric: None,
        },
        Row {
            service_code: "rds",
            quota_code: "L-E79969BF",
            quota_name: "Data API maximum concurrent requests",
            value: 500.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum number of Data API requests to an Aurora Serverless v1 DB \
                 cluster that use the same secret and can be processed at the same time. \
                 Additional requests are queued and processed as in-process requests \
                 complete.",
            ),
            period: None,
            metric: None,
        },
        // redshift — two planes of the account, the subnets of one subnet group, the query
        // slots its manual queues share, the snapshot-sharing plane of one KMS key, and the
        // connection plane of the RA3 node type.
        Row {
            service_code: "redshift",
            quota_code: "L-890444C0",
            quota_name: "Security groups",
            value: 20.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum number of security groups for this account in the current AWS \
                 Region.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "redshift",
            quota_code: "L-A3830BB3",
            quota_name: "Parameter groups",
            value: 20.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum number of parameter groups for this account in the current AWS \
                 Region.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "redshift",
            quota_code: "L-6C6B6042",
            quota_name: "Subnets in a subnet group",
            value: 20.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published("The maximum number of subnets for a subnet group."),
            period: None,
            metric: None,
        },
        Row {
            service_code: "redshift",
            quota_code: "L-7CB1CC00",
            quota_name: "Maximum number of connections for RA3 nodes",
            value: 2000.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
        },
        Row {
            service_code: "redshift",
            quota_code: "L-24D7B305",
            quota_name: "Concurrency level (query slots) for all user-defined manual WLM queues",
            value: 50.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum query slots for all user-defined queues defined by manual \
                 workload management.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "redshift",
            quota_code: "L-7097B286",
            quota_name: "AWS accounts that you can authorize to restore a snapshot per AWS \
                         KMS key",
            value: 100.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum number of AWS accounts that you can authorize to restore a \
                 snapshot, per KMS key.",
            ),
            period: None,
            metric: None,
        },
        // s3 — the event-notification plane of one bucket and the tag planes of a bucket and
        // of an object, the two Multi-Region Access Point planes, and the maximum size a part
        // of a multipart upload may have.
        Row {
            service_code: "s3",
            quota_code: "L-3E24E5F9",
            quota_name: "Event notifications",
            value: 100.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published("The maximum number of event notifications per Amazon S3 bucket"),
            period: None,
            metric: None,
        },
        Row {
            service_code: "s3",
            quota_code: "L-55BA2C6C",
            quota_name: "Bucket tags",
            value: 50.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published("The maximum number of tags you can assign to an Amazon S3 bucket"),
            period: None,
            metric: None,
        },
        Row {
            service_code: "s3",
            quota_code: "L-6AF88990",
            quota_name: "Object tags",
            value: 10.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published("The maximum number of tags you can assign to an Amazon S3 object"),
            period: None,
            metric: None,
        },
        Row {
            service_code: "s3",
            quota_code: "L-881EA1F4",
            quota_name: "Multi-Region Access Points",
            value: 100.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published("Multi-Region Access Points per Account."),
            period: None,
            metric: None,
        },
        Row {
            service_code: "s3",
            quota_code: "L-2431D3AF",
            quota_name: "Multi-Region Access Point Regions",
            value: 20.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published("Maximum Regions per Multi-Region Access Point."),
            period: None,
            metric: None,
        },
        Row {
            service_code: "s3",
            quota_code: "L-2A85EAC1",
            quota_name: "Maximum part size",
            value: 5.0,
            unit: "Gigabytes",
            adjustable: false,
            sentence: Sentence::Published(
                " The maximum size (in GB) of an Amazon S3 object part in a Multipart upload \
                 using the API",
            ),
            period: None,
            metric: None,
        },
    ]
}

/// The sentences these catalogs MUST NOT publish: wordings that stood where AWS's own text
/// for that quota belongs, either authored in this emulator or taken from a NEIGHBOURING
/// quota's row.
///
/// SOURCE: the recorded default-quota listing of each of the four service codes, which
/// reports each of these as a mismatch against the sentence AWS publishes under that code.
const RE_WORDED_SENTENCES: &[&str] = &[
    // The tag plane of a RESOURCE, which stood under the code AWS publishes the
    // event-notification plane of a bucket under.
    "The number of tags that you can add to an Amazon S3 resource",
    "The number of tags that you can add to an Amazon S3 object",
    "The number of Regions that you can include in an Amazon S3 Multi-Region Access Point",
    "The number of Amazon S3 Multi-Region Access Points that you can create in an account",
    "The maximum size (in GB) of a part in an Amazon S3 Multipart upload",
    "The maximum number of requests to an Aurora Serverless v1 DB cluster that use the same \
     secret and can be processed at the same time.",
    "The maximum number of IAM roles per DB cluster",
    "The maximum concurrency level (query slots) for all user-defined queues defined by \
     manual workload management.",
    "The maximum number of AWS accounts that you can authorize to restore a snapshot, per \
     AWS KMS key.",
];

/// The facts of `record` this suite compares, in the shape [`expected_facts`] builds: the
/// members `row` names a published value for.
fn facts(record: &Value, row: &Row) -> Value {
    let mut facts = json!({
        "QuotaName": record["QuotaName"],
        "Value": record["Value"],
        "Unit": record["Unit"],
        "Adjustable": record["Adjustable"],
        "Period": record.get("Period").cloned().unwrap_or(Value::Null),
        "UsageMetric": record.get("UsageMetric").cloned().unwrap_or(Value::Null),
    });
    if !matches!(row.sentence, Sentence::Unsourced) {
        facts["Description"] = record.get("Description").cloned().unwrap_or(Value::Null);
    }
    facts
}

/// The facts a pinned row expects, in the same shape.
fn expected_facts(row: &Row) -> Value {
    let mut facts = json!({
        "QuotaName": row.quota_name,
        "Value": row.value,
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
    match row.sentence {
        Sentence::Published(text) => facts["Description"] = json!(text),
        Sentence::Unpublished => facts["Description"] = Value::Null,
        Sentence::Unsourced => {}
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

/// No row of these catalogs publishes a sentence that belongs to another quota or was worded
/// in this emulator, at a second Region's endpoint as at the first.
#[tokio::test]
async fn no_published_row_carries_a_sentence_that_is_not_its_own() {
    let engine = emulator();
    let caller = client(&engine, "ap-northeast-1");
    let catalogs = catalogs(&caller).await;

    let mut sentences = 0_usize;
    for service_code in SERVICE_CODES {
        for (code, quota) in &catalogs[service_code] {
            let served = quota["Description"].as_str().unwrap_or_default();
            if !served.is_empty() {
                sentences += 1;
            }
            for re_worded in RE_WORDED_SENTENCES {
                assert!(
                    served != *re_worded,
                    "case {service_code}/{code}: expected the text AWS publishes under this \
                     code, got the wording {re_worded:?} this catalog used to serve"
                );
            }
        }
    }

    assert!(
        sentences >= 40,
        "case catalog: the rule must be asserted over the sentences these catalogs publish, \
         got {sentences}"
    );
}

/// One code carries one quota and one quota is published under one code: the plane a sourced
/// binding displaced is published under the code AWS publishes it under or under no row at
/// all, and no catalog publishes one quota name twice.
#[tokio::test]
async fn a_displaced_plane_leaves_the_code_it_moved_off() {
    let engine = emulator();
    let caller = client(&engine, "eu-central-1");
    let catalogs = catalogs(&caller).await;

    // `(ServiceCode, the code a sourced binding took, the name of the plane it displaced)`:
    // the code reports its OWN quota, so the displaced plane's name is not what answers
    // there.
    const DISPLACED: &[(&str, &str, &str)] = &[("s3", "L-3E24E5F9", "Tags per resource")];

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
        // And a plane left with no code of its own is published under NO row, rather than
        // under a code AWS never assigned it.
        for (other, quota) in &catalogs[service_code] {
            assert_ne!(
                quota["QuotaName"].as_str(),
                Some(*displaced),
                "case {service_code}/{other}: a plane with no code of its own is published \
                 under no row, got {quota}"
            );
        }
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

/// The table spans the class it asserts: four services, several units, both adjustabilities,
/// both window shapes, metered and unmetered rows, and rows that publish AWS's sentence
/// beside rows that publish none — so the rule cannot pass by matching one row's shape.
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
        units.len() >= 3,
        "expected the table to span the units a measured plane is published in, got {units:?}"
    );

    let windows: BTreeSet<Option<(i32, &str)>> = rows.iter().map(|row| row.period).collect();
    assert!(
        windows.len() >= 2,
        "expected the table to span the windows a row is published over, got {windows:?}"
    );

    assert!(
        rows.iter().any(|row| row.adjustable) && rows.iter().any(|row| !row.adjustable),
        "expected the table to span both adjustabilities"
    );
    assert!(
        rows.iter().any(|row| row.metric.is_some()) && rows.iter().any(|row| row.metric.is_none()),
        "expected the table to span the metric shapes a row publishes"
    );
    assert!(
        rows.iter()
            .any(|row| matches!(row.sentence, Sentence::Published(_)))
            && rows
                .iter()
                .any(|row| matches!(row.sentence, Sentence::Unpublished)),
        "expected the table to span rows that publish a sentence and rows that publish none"
    );

    let limits: BTreeSet<u64> = rows.iter().map(|row| row.value as u64).collect();
    assert!(
        limits.len() >= 8 && limits.contains(&5) && limits.contains(&60_000),
        "expected the table to span the limits these catalogs publish, got {limits:?}"
    );
}
