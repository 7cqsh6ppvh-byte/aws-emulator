// SPDX-License-Identifier: CC0-1.0

//! A published default-quota row is a SELF-CONSISTENT record of ONE quota, asserted over the
//! nine catalogs this suite covers (`cognito-idp`, `comprehend`, `directconnect`, `dms`,
//! `dynamodb`, `ebs`, `ecr`, `elasticfilesystem` and `elasticloadbalancing`).
//!
//! The rule: the row a catalog publishes under a `QuotaCode` carries the `QuotaName`,
//! `Value`, `Unit`, `Adjustable`, `Period`, `UsageMetric`, `QuotaContext` and `Description`
//! of the quota AWS publishes UNDER THAT CODE — never a neighbouring quota's, never a
//! sentence worded in this emulator — and a code AWS publishes answers a row rather than
//! nothing. So:
//!
//! * BINDING: each pinned code appears exactly once in its service's published catalog and
//!   reports its own quota's facts, through `ListAWSDefaultServiceQuotas` and through the
//!   single `GetAWSDefaultServiceQuota` read alike.
//! * SENTENCE: a row carries AWS's published text verbatim where this checkout can cite it,
//!   and the wording its own service publishes its class in where it cannot, so no row
//!   carries a NEIGHBOURING quota's sentence.
//! * IDENTITY: within each catalog one code carries one quota and one quota is published
//!   under one code, so a plane whose code a sourced binding took answers that code no
//!   longer — it is published under the code AWS publishes it under, or under no row at all.
//!
//! SOURCE: AWS's published Service Quotas data for each of the nine service codes (what
//! `aws service-quotas list-aws-default-service-quotas --service-code <code>` reports) and
//! the recorded default-quota listing of each code for which `QuotaCode` names which quota
//! and for the members it publishes under it, as `src/state/quota_rows/<code>.rs` carries
//! them. A member no source available here states is a choice of this catalog rather than a
//! published fact, so a row leaves it out of the pinning ([`Sentence::Unsourced`] for such a
//! sentence) and this suite asserts nothing about it.
//!
//! The table spans the class rather than one recording's row: nine services; per-second
//! rates beside counted planes and beside planes measured in TiB and in bytes; `None` beside
//! `Bytes` and `Terabytes` units; adjustable beside fixed rows; limits from 1 to 45 000; the
//! one-second window a rate is published over beside the five-minute window a resource count
//! is published over and beside rows published over no window; rows metered by an `AWS/Usage`
//! call count, rows metered by a resource count and rows metered by nothing; rows counted on
//! a RESOURCE plane with the whole `QuotaContext` that carries beside rows managed for the
//! account; and rows that publish AWS's own sentence beside rows that publish their class's.
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`, `call_count`,
//! `resource_count`) is the one `quota_workflow.rs` owns.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::quota_workflow::{
    call_count, client, default_quotas_by_code, emulator, resource_count, Client, Metric,
};

/// The nine catalogs this suite covers.
const SERVICE_CODES: &[&str] = &[
    "cognito-idp",
    "comprehend",
    "directconnect",
    "dms",
    "dynamodb",
    "ebs",
    "ecr",
    "elasticfilesystem",
    "elasticloadbalancing",
];

/// What a row publishes for `Description`.
enum Sentence {
    /// AWS's own published sentence, verbatim.
    Published(&'static str),
    /// AWS publishes a sentence for this quota that no source available here states, so the
    /// row words one in its service's own voice: a choice of this catalog rather than a
    /// published fact, which this suite therefore does not pin.
    Unsourced,
}

/// The `QuotaContext` a row counted on a RESOURCE plane publishes.
struct Context {
    scope_type: &'static str,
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
    /// The resource plane the quota is counted on, where it is counted on one.
    context: Option<Context>,
}

/// The sentence Amazon Cognito User Pools publishes for a category rate it serves as a FIXED
/// quota: the operations of the category share the one rate.
const COGNITO_SHARED_RATE: &str =
    "The maximum combined call rate (requests per second) for all API operations in the \
     ClientAuthentication category. All operations within a category share the same quota. \
     For the list of included operations, see \
     https://docs.aws.amazon.com/cognito/latest/developerguide/limits.html#category_operations.";

/// The same sentence for a category rate AWS lets an account PROVISION a rate limit within.
const COGNITO_PROVISIONABLE_RATE: &str =
    "The maximum combined call rate (requests per second) you can request for all API \
     operations in the UserAuthentication category. Provision your rate limit within this \
     quota from the Amazon Cognito console or APIs. For the list of included operations, see \
     https://docs.aws.amazon.com/cognito/latest/developerguide/limits.html#category_operations.";

/// The rows this suite pins, service by service.
fn rows() -> Vec<Row> {
    vec![
        // cognito-idp — the two AUTHENTICATION category rates: the one AWS serves for a
        // single user pool and lets an account provision a limit within, and the one it
        // serves for the whole account as a fixed rate the category's operations share.
        Row {
            service_code: "cognito-idp",
            quota_code: "L-026ADBA3",
            quota_name: "Rate of UserAuthentication requests",
            value: 120.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(COGNITO_PROVISIONABLE_RATE),
            period: Some((1, "SECOND")),
            metric: Some(call_count("Cognito User Pool", "UserAuthentication")),
            context: None,
        },
        Row {
            service_code: "cognito-idp",
            quota_code: "L-74D3DD04",
            quota_name: "Rate of ClientAuthentication requests per account",
            value: 150.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(COGNITO_SHARED_RATE),
            period: Some((1, "SECOND")),
            metric: Some(call_count("Cognito User Pool", "ClientAuthentication")),
            context: None,
        },
        // comprehend — three per-operation throttles in transactions per second, two of them
        // fixed, beside the concurrent flywheel ITERATIONS of an account.
        Row {
            service_code: "comprehend",
            quota_code: "L-13A0494F",
            quota_name: "DescribeTopicsDetectionJob throttle limit in transactions per second",
            value: 10.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum number of DescribeTopicsDetectionJob requests allowed per \
                 account per second, in the current Region",
            ),
            period: None,
            metric: None,
            context: None,
        },
        Row {
            service_code: "comprehend",
            quota_code: "L-243FFDDD",
            quota_name: "CreateDocumentClassifier throttle limit in transactions per second",
            value: 1.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum number of CreateDocumentClassifier requests allowed per account \
                 per second, in the current Region",
            ),
            period: None,
            metric: None,
            context: None,
        },
        Row {
            service_code: "comprehend",
            quota_code: "L-0B530363",
            quota_name: "StopEntitiesDetectionJob throttle limit in transactions per second",
            value: 1.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum number of StopEntitiesDetectionJob requests allowed per account \
                 per second, in the current Region",
            ),
            period: None,
            metric: None,
            context: None,
        },
        Row {
            service_code: "comprehend",
            quota_code: "L-C5F124CF",
            quota_name: "StartFlywheelIteration max concurrent flywheel iterations",
            value: 10.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum number of flywheel iterations that you can run concurrently per \
                 account, in the current Region",
            ),
            period: None,
            metric: None,
            context: None,
        },
        // directconnect — the two RESOURCE-scoped planes of the service: the routes of one
        // BGP session, published over no window, and the transit virtual interfaces of one
        // dedicated connection, metered by a resource count over the window those counts are
        // published over. Beside them the two virtual-interface planes whose sentence AWS
        // publishes.
        Row {
            service_code: "directconnect",
            quota_code: "L-3024BDA6",
            quota_name: "Routes per BGP session on private or transit virtual interfaces",
            value: 100.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
            context: Some(Context {
                scope_type: "AWS::DirectConnect::PrivateAndTransitVirtualInterfaces",
            }),
        },
        Row {
            service_code: "directconnect",
            quota_code: "L-7B428EA3",
            quota_name: "Transit virtual interfaces per dedicated connection",
            value: 4.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Unsourced,
            period: Some((5, "MINUTE")),
            metric: Some(resource_count(
                "Direct Connect",
                "TransitVIFsPerDedicatedConnection",
            )),
            context: Some(Context {
                scope_type: "AWS::DirectConnect::Connections",
            }),
        },
        Row {
            service_code: "directconnect",
            quota_code: "L-59AD3548",
            quota_name: "Virtual interfaces per LAG",
            value: 54.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum number of virtual interfaces for each Link Aggregation Group \
                 (LAG)",
            ),
            period: None,
            metric: None,
            context: Some(Context {
                scope_type: "AWS::DirectConnect::Lags",
            }),
        },
        Row {
            service_code: "directconnect",
            quota_code: "L-71C3BCCF",
            quota_name: "Virtual interfaces per Direct Connect gateway",
            value: 30.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum number of virtual interfaces per AWS Direct Connect gateway.",
            ),
            period: Some((5, "MINUTE")),
            metric: Some(resource_count(
                "Direct Connect",
                "VirtualInterfacesPerDirectConnectGateway",
            )),
            context: Some(Context {
                scope_type: "AWS::DirectConnect::Gateways",
            }),
        },
        // dms — the replication-instance plane with the sentence AWS publishes for it, and
        // three counted planes of the account whose sentence it does not state here.
        Row {
            service_code: "dms",
            quota_code: "L-C2341CDC",
            quota_name: "Replication instances",
            value: 60.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum number of replication instances allowed in this account in the \
                 current Region.",
            ),
            period: None,
            metric: None,
            context: None,
        },
        Row {
            service_code: "dms",
            quota_code: "L-27B24FAD",
            quota_name: "Subnet groups",
            value: 60.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
            context: None,
        },
        Row {
            service_code: "dms",
            quota_code: "L-D12045C2",
            quota_name: "Number of Instance Profiles",
            value: 60.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
            context: None,
        },
        Row {
            service_code: "dms",
            quota_code: "L-9A47CA81",
            quota_name: "Number of Data Providers",
            value: 1000.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
            context: None,
        },
        // dynamodb — the incremental-export plane measured in terabytes, whose sentence
        // limits the SIZE of the requests in flight and closes on the guide page that states
        // it.
        Row {
            service_code: "dynamodb",
            quota_code: "L-2A593B99",
            quota_name: "Maximum Incremental Export concurrent data size",
            value: 100.0,
            unit: "Terabytes",
            adjustable: true,
            sentence: Sentence::Published(
                "Maximum limit on size of in flight incremental export requests. For more \
                 information, see https://docs.aws.amazon.com/amazondynamodb/latest/\
                 developerguide/ServiceQuotas.html#limits-table-export",
            ),
            period: None,
            metric: None,
            context: None,
        },
        // ebs — the two storage planes whose codes the recorded listing states, the
        // block-read rate of the account and the pending snapshots of the direct
        // `StartSnapshot` API.
        Row {
            service_code: "ebs",
            quota_code: "L-651D1834",
            quota_name: "Storage modifications for Cold HDD (sc1) volumes, in TiB",
            value: 500.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum aggregated amount of storage, in TiB, that can be requested in \
                 volume modifications across Cold HDD (sc1) volumes in this Region.",
            ),
            period: None,
            metric: None,
            context: None,
        },
        Row {
            service_code: "ebs",
            quota_code: "L-9CF3C2EB",
            quota_name: "Storage for Magnetic (standard) volumes, in TiB",
            value: 50.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum aggregated amount of storage, in TiB, that can be provisioned \
                 across Magnetic (standard) volumes in this Region.",
            ),
            period: None,
            metric: None,
            context: None,
        },
        Row {
            service_code: "ebs",
            quota_code: "L-C125AE42",
            quota_name: "GetSnapshotBlock requests per account",
            value: 5000.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum number of GetSnapshotBlock requests allowed per account.",
            ),
            period: Some((1, "SECOND")),
            metric: None,
            context: None,
        },
        Row {
            service_code: "ebs",
            quota_code: "L-1D4D9345",
            quota_name: "CompleteSnapshot requests per account",
            value: 50.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum number of CompleteSnapshot requests allowed per account.",
            ),
            period: Some((1, "SECOND")),
            metric: Some(call_count("EBS", "CompleteSnapshot")),
            context: None,
        },
        Row {
            service_code: "ebs",
            quota_code: "L-94D7AB7D",
            quota_name: "StartSnapshot pending snapshots per account",
            value: 100.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum number of pending snapshots per account that can be created \
                 using the StartSnapshot API.",
            ),
            period: None,
            metric: None,
            context: None,
        },
        // ecr — the replication-rule FILTER plane, the image-scan rate of the registry, and
        // the policy-length plane in the bytes it is measured in.
        Row {
            service_code: "ecr",
            quota_code: "L-241DEEBA",
            quota_name: "Filters per rule in a replication configuration",
            value: 100.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
            context: None,
        },
        Row {
            service_code: "ecr",
            quota_code: "L-CB63E564",
            quota_name: "Rate of image scans",
            value: 1.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Unsourced,
            period: Some((1, "SECOND")),
            metric: None,
            context: None,
        },
        Row {
            service_code: "ecr",
            quota_code: "L-CFEB8E8D",
            quota_name: "Repository policy length",
            value: 10_240.0,
            unit: "Bytes",
            adjustable: false,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
            context: None,
        },
        // elasticfilesystem — the VPC and TAG planes of a file system, beside the
        // provisioned throughput its connected clients share, in megabytes over the
        // one-second window a throughput is counted in.
        Row {
            service_code: "elasticfilesystem",
            quota_code: "L-03A6A61D",
            quota_name: "VPCs per file system",
            value: 1.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
            context: None,
        },
        Row {
            service_code: "elasticfilesystem",
            quota_code: "L-29770CF9",
            quota_name: "Tags",
            value: 50.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
            context: None,
        },
        Row {
            service_code: "elasticfilesystem",
            quota_code: "L-BFB6FB19",
            quota_name: "Provisioned throughput",
            value: 3414.0,
            unit: "Megabytes",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum total provisioned throughput for all connected clients on an EFS \
                 file system",
            ),
            period: Some((1, "SECOND")),
            metric: None,
            context: None,
        },
        // elasticloadbalancing — the two CONDITION planes of a rule, both fixed and both
        // worded with the Rule they are counted on capitalised, the target groups of the
        // Region and the reserved capacity of one Network Load Balancer in one zone.
        Row {
            service_code: "elasticloadbalancing",
            quota_code: "L-EBC0C08B",
            quota_name: "Condition Values per Rule",
            value: 5.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published("The maximum number of condition values per Rule"),
            period: None,
            metric: Some(resource_count(
                "Elastic Load Balancing",
                "ConditionValuesPerRule",
            )),
            context: None,
        },
        Row {
            service_code: "elasticloadbalancing",
            quota_code: "L-A012D4E8",
            quota_name: "Condition Wildcards per Rule",
            value: 6.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published("The maximum number of condition wildcards per Rule"),
            period: None,
            metric: Some(resource_count(
                "Elastic Load Balancing",
                "ConditionWildcardsPerRule",
            )),
            context: None,
        },
        Row {
            service_code: "elasticloadbalancing",
            quota_code: "L-B22855CB",
            quota_name: "Target Groups per Region",
            value: 3000.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Unsourced,
            period: None,
            metric: Some(resource_count(
                "Elastic Load Balancing",
                "TargetGroupsPerRegion",
            )),
            context: None,
        },
        Row {
            service_code: "elasticloadbalancing",
            quota_code: "L-7C45F98A",
            quota_name: "Reserved Network Load Balancer Capacity Units (LCUs) per Network Load \
                         Balancer, per availability zone",
            value: 45_000.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
            context: None,
        },
    ]
}

/// The sentences these catalogs MUST NOT publish: wordings that stood where AWS's own text
/// for that quota belongs, either taken from a NEIGHBOURING quota's row or worded for a
/// plane AWS publishes under another code.
///
/// SOURCE: the recorded default-quota listing of each of the nine service codes, which
/// reports each of these as a mismatch against the sentence AWS publishes under that code.
const RE_WORDED_SENTENCES: &[&str] = &[
    // The provisionable category sentence, which stood under the code AWS publishes a FIXED
    // category rate under.
    "The maximum combined call rate (requests per second) you can request for all API \
     operations in the ClientAuthentication category. Provision your rate limit within this \
     quota from the Amazon Cognito console or APIs. For the list of included operations, see \
     https://docs.aws.amazon.com/cognito/latest/developerguide/limits.html#category_operations.",
    "Maximum limit on concurrent data size of in flight incremental export requests. For more \
     information, see https://docs.aws.amazon.com/amazondynamodb/latest/developerguide/\
     ServiceQuotas.html#limits-table-export",
    "The maximum number of StartSnapshot pending snapshots per account.",
    "The maximum number of DeleteAccessPoint requests you can make per second in this account \
     in the current Region.",
    "The maximum number of security groups per mount target",
    "The maximum throughput, in MiB/s, that can be provisioned across all of the file systems \
     in an account",
    "The maximum number of condition values per rule",
    "The maximum number of condition wildcards per rule",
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
        "ContextScopeType": record["QuotaContext"]["ContextScopeType"].clone(),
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
        "ContextScopeType": row
            .context
            .as_ref()
            .map_or(Value::Null, |context| json!(context.scope_type)),
    });
    if let Sentence::Published(text) = row.sentence {
        facts["Description"] = json!(text);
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
/// for a plane AWS publishes under another code, at a second Region's endpoint as at the
/// first — and every row of them publishes a sentence at all.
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
        sentences >= 150,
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
    // the code reports its OWN quota, and a plane left with no code of its own is published
    // under no row rather than under a code AWS never assigned it.
    const DISPLACED: &[(&str, &str, &str)] = &[
        ("ebs", "L-651D1834", "Rate of DetachVolume requests"),
        ("ebs", "L-1D4D9345", "Rate of CreateVolume requests"),
        ("ecr", "L-CB63E564", "Rate of ListImages requests"),
        (
            "elasticfilesystem",
            "L-03A6A61D",
            "Rate of DeleteAccessPoint requests",
        ),
        (
            "elasticfilesystem",
            "L-29770CF9",
            "Security groups per mount target",
        ),
        (
            "elasticloadbalancing",
            "L-7C45F98A",
            "Target groups per action per Application Load Balancer",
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
        for (other, quota) in &catalogs[service_code] {
            assert_ne!(
                quota["QuotaName"].as_str(),
                Some(*displaced),
                "case {service_code}/{other}: a plane with no code of its own is published \
                 under no row, got {quota}"
            );
        }
    }

    // A plane a sourced binding took the code of is published under the ONE code that
    // carries it now, never under two.
    const REBOUND: &[(&str, &str, &str)] = &[
        ("ebs", "Storage for Cold HDD (sc1) volumes, in TiB", "L-8D977E7E"),
        ("ebs", "Storage for Magnetic (standard) volumes, in TiB", "L-9CF3C2EB"),
        ("ecr", "Repository policy length", "L-CFEB8E8D"),
        (
            "elasticloadbalancing",
            "Load balancers per target group",
            "L-A8F7060B",
        ),
        ("elasticloadbalancing", "Target Groups per Region", "L-B22855CB"),
    ];
    for (service_code, quota_name, published_under) in REBOUND {
        let holders: Vec<&String> = catalogs[service_code]
            .iter()
            .filter(|(_, quota)| quota["QuotaName"].as_str() == Some(*quota_name))
            .map(|(code, _)| code)
            .collect();
        assert_eq!(
            holders,
            vec![published_under],
            "case {service_code} {quota_name:?}: expected the plane under exactly \
             {published_under}, got {holders:?}"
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
/// every window shape, all three metric shapes, both context shapes and both sentence
/// provenances — so the rule cannot pass by matching one recording's row shape.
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
        units.len() >= 4,
        "expected the table to span the units a measured plane is published in, got {units:?}"
    );

    let windows: BTreeSet<Option<(i32, &str)>> = rows.iter().map(|row| row.period).collect();
    assert!(
        windows.len() >= 3,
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
    assert!(
        rows.iter().any(|row| row.context.is_some())
            && rows.iter().any(|row| row.context.is_none()),
        "expected the table to span the planes a quota is counted on"
    );
    assert!(
        rows.iter()
            .any(|row| matches!(row.sentence, Sentence::Published(_)))
            && rows
                .iter()
                .any(|row| matches!(row.sentence, Sentence::Unsourced)),
        "expected the table to span rows that publish AWS's sentence and rows that publish \
         their class's"
    );

    let limits: BTreeSet<u64> = rows.iter().map(|row| row.value as u64).collect();
    assert!(
        limits.len() >= 10 && limits.contains(&1) && limits.contains(&45_000),
        "expected the table to span the limits these catalogs publish, got {limits:?}"
    );
}
