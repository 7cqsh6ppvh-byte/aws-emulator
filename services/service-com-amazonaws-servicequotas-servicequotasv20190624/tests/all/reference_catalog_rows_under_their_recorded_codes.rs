// SPDX-License-Identifier: CC0-1.0

//! The reference catalog's rows sit under the `QuotaCode` their own service publishes them
//! under, and its service inventory under the `ServiceCode` AWS lists each name for.
//!
//! THE RULE: a row published under a `QuotaCode` carries the `QuotaName`, `Value`, `Unit`,
//! `Adjustable`, `GlobalQuota`, `Period`, `UsageMetric` and `Description` of the quota the
//! service publishes UNDER THAT CODE — the text as the service words it, never a paraphrase
//! and never a neighbouring quota's — and a quota whose own code no source states is
//! published under NO code at all. The same rule for the service inventory: every
//! `ServiceCode` AWS lists carries the `ServiceName` AWS lists FOR THAT CODE.
//!
//! SOURCE for every expectation: the recorded `ListAWSDefaultServiceQuotas` response of each
//! `ServiceCode` and the recorded `ListServices` inventory, which are the only statements of
//! per-code and per-service CONTENT (the Smithy model fixes the row SHAPE and nothing else).
//! The row tables live in `src/state/quota_rows.rs` and `src/state/quota_rows/kms.rs`, the
//! inventory in `src/state.rs::SEED_SERVICE_CATALOG`.
//!
//! The table below spans what the rule generalises over rather than repeating one shape of
//! row: seven `ServiceCode`s; counted resource planes, per-second RATES, a measured capacity
//! and a per-resource ceiling; values from 1 to 2,000,000; rows AWS publishes as adjustable
//! and rows it publishes as fixed; rows whose sentence the recording states and rows whose
//! sentence it does not (which therefore publish none); and codes whose row the recording
//! carries where this catalog published none at all. It includes rows no report cited
//! (`kms`/`L-FB6513A2`, `glue`/`L-5E4153CA`, `fsx`/`L-C28C1403`) so the rule is asserted past
//! the cited cases.
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`, `service_inventory`) is the
//! one `quota_workflow.rs` owns.

use std::collections::BTreeSet;

use serde_json::json;

use crate::quota_workflow::{
    client, default_quotas, default_quotas_by_code, emulator, service_inventory, Client,
};

/// One row of a reference catalog, as the recording publishes it under its own code.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    adjustable: bool,
    /// The sentence the service publishes for the quota, or `None` for a row whose sentence
    /// the recording does not state — which publishes none rather than a neighbour's.
    description: Option<&'static str>,
    /// The window a RATE quota is published over, as `(PeriodValue, PeriodUnit)`; `None` for
    /// a row that counts or measures a plane instead.
    period: Option<(i64, &'static str)>,
}

/// The rows pinned here, each under the `QuotaCode` its service publishes it as.
const ROWS: &[Row] = &[
    // events — the two version 2 INGESTION rates, published per second, where this catalog
    // had served the `PutTargets` and `ListRules` API rates.
    Row {
        service_code: "events",
        quota_code: "L-8331B29E",
        quota_name: "[EventsV2] Events per second per custom event bus",
        value: 500_000.0,
        adjustable: false,
        description: Some(
            "The maximum number of events per second ingested per custom event bus, counted \
             across all event sources and all accounts the bus is shared with.",
        ),
        period: Some((1, "SECOND")),
    },
    Row {
        service_code: "events",
        quota_code: "L-E2110C81",
        quota_name: "[EventsV2] Combined ingestion throughput and count per Event Group per second",
        value: 1500.0,
        adjustable: false,
        description: Some(
            "The maximum event throughput per Event Group per Second. Counted as the sum of \
             (number of events) + (total size of those events in KB) delivered to a given \
             event group within any one-second window.",
        ),
        period: Some((1, "SECOND")),
    },
    // events — a counted version 2 plane, with the sentence the recording words it with.
    Row {
        service_code: "events",
        quota_code: "L-D082A4F6",
        quota_name: "[EventsV2] Event Sources",
        value: 200.0,
        adjustable: true,
        description: Some("The maximum number of Event Sources owned by this account per Region."),
        period: Some((5, "MINUTE")),
    },
    // fms — two capacity planes the recording states no sentence for, one per-policy count
    // with the sentence this service words every per-policy count with, and the remediation
    // plane whose sentence the recording states.
    Row {
        service_code: "fms",
        quota_code: "L-450C679C",
        quota_name: "Accounts per Firewall Manager admin",
        value: 10_000.0,
        adjustable: true,
        description: None,
        period: None,
    },
    Row {
        service_code: "fms",
        quota_code: "L-98694ACE",
        quota_name: "Explicitly included or excluded accounts per policy per Region",
        value: 200.0,
        adjustable: true,
        description: None,
        period: None,
    },
    Row {
        service_code: "fms",
        quota_code: "L-CA0A307F",
        quota_name: "Rule groups per AWS WAF policy",
        value: 50.0,
        adjustable: true,
        description: Some(
            "The maximum number of rule groups that you can use in a Firewall Manager AWS WAF \
             policy.",
        ),
        period: None,
    },
    Row {
        service_code: "fms",
        quota_code: "L-BCA8AD34",
        quota_name: "VPCs that a single Network Firewall policy can automatically remediate",
        value: 1000.0,
        adjustable: false,
        description: Some(
            "The maximum number of VPCs that a single Firewall Manager Network Firewall policy \
             can automatically remediate.",
        ),
        period: None,
    },
    // fsx — the per-family planes of four file-system families, spanning a count, two
    // capacities and an IOPS ceiling, beside a row this change did not touch.
    Row {
        service_code: "fsx",
        quota_code: "L-DD0F7417",
        quota_name: "OpenZFS backups",
        value: 10_000.0,
        adjustable: true,
        description: None,
        period: None,
    },
    Row {
        service_code: "fsx",
        quota_code: "L-84EAF187",
        quota_name: "Windows HDD storage capacity",
        value: 524_288.0,
        adjustable: true,
        description: None,
        period: None,
    },
    Row {
        service_code: "fsx",
        quota_code: "L-C5F860DD",
        quota_name: "ONTAP throughput capacity",
        value: 10_240.0,
        adjustable: true,
        description: None,
        period: None,
    },
    Row {
        service_code: "fsx",
        quota_code: "L-57578687",
        quota_name: "ONTAP SSD IOPS",
        value: 2_000_000.0,
        adjustable: true,
        description: None,
        period: None,
    },
    Row {
        service_code: "fsx",
        quota_code: "L-C28C1403",
        quota_name: "ONTAP file systems",
        value: 100.0,
        adjustable: true,
        description: Some(
            "The maximum number of Amazon FSx for NetApp ONTAP file systems that you can create \
             in this account.",
        ),
        period: None,
    },
    // gamelift — a Region plane, two per-resource ceilings and the per-fleet location plane
    // whose sentence the recording states.
    Row {
        service_code: "gamelift",
        quota_code: "L-FDDD1260",
        quota_name: "Managed EC2 fleets per region",
        value: 20.0,
        adjustable: true,
        description: None,
        period: None,
    },
    Row {
        service_code: "gamelift",
        quota_code: "L-CCBBB4DA",
        quota_name: "Player attributes per matchmaking player",
        value: 10.0,
        adjustable: false,
        description: None,
        period: None,
    },
    Row {
        service_code: "gamelift",
        quota_code: "L-9F9DE0B2",
        quota_name: "Maximum PolicyPeriodInMinutes per fleet configuration",
        value: 60.0,
        adjustable: true,
        description: None,
        period: None,
    },
    Row {
        service_code: "gamelift",
        quota_code: "L-55650DB7",
        quota_name: "Locations in a fleet per region",
        value: 10.0,
        adjustable: true,
        description: Some(
            "The maximum number of locations allowed (in any status) in a fleet per region.",
        ),
        period: None,
    },
    // glue — the two concurrency planes and the per-table version plane, each under its own
    // code; the account-wide one is a row no report cited.
    Row {
        service_code: "glue",
        quota_code: "L-F574AED9",
        quota_name: "Max concurrent job runs per job",
        value: 4000.0,
        adjustable: true,
        description: Some("The maximum number of concurrent job runs for a job."),
        period: None,
    },
    Row {
        service_code: "glue",
        quota_code: "L-5E4153CA",
        quota_name: "Max concurrent job runs per account",
        value: 2000.0,
        adjustable: true,
        description: Some("The maximum number of concurrent job runs in your account."),
        period: None,
    },
    Row {
        service_code: "glue",
        quota_code: "L-071ABE08",
        quota_name: "Max table versions per table",
        value: 100_000.0,
        adjustable: true,
        description: Some("The maximum number of table versions per table."),
        period: None,
    },
    // imagebuilder — the two per-parent planes and the AMI-copy ceiling at the limit the
    // recording publishes under its code.
    Row {
        service_code: "imagebuilder",
        quota_code: "L-D9E1BB3C",
        quota_name: "Steps per image workflow",
        value: 15.0,
        adjustable: true,
        description: Some(
            "The maximum number of steps that a single image workflow can contain.",
        ),
        period: None,
    },
    Row {
        service_code: "imagebuilder",
        quota_code: "L-31E5726E",
        quota_name: "Image workflows per image",
        value: 10.0,
        adjustable: true,
        description: Some(
            "The maximum number of image workflows that can be associated with a single \
             image.",
        ),
        period: None,
    },
    Row {
        service_code: "imagebuilder",
        quota_code: "L-69312229",
        quota_name: "Concurrent AMI copies per distribution configuration",
        value: 50.0,
        adjustable: true,
        description: Some(
            "The maximum number of target accounts that can be defined for a single distribution \
             configuration.",
        ),
        period: None,
    },
    // kms — the counted rotation plane at the limit its code publishes, three per-operation
    // rates the catalog published no row for at all, and one rate no report cited.
    Row {
        service_code: "kms",
        quota_code: "L-0E66C9C0",
        quota_name: "On-demand rotations per CMK",
        value: 25.0,
        adjustable: false,
        description: Some(
            "The maximum number of on-demand rotations permitted for each customer managed key. \
             This quota does not apply to AWS managed keys.",
        ),
        period: None,
    },
    Row {
        service_code: "kms",
        quota_code: "L-515A0541",
        quota_name: "GetParametersForImport request rate",
        value: 1.0,
        adjustable: true,
        description: Some(
            "Maximum GetParametersForImport requests per second. When you reach this quota, KMS \
             rejects requests for this operation for the remainder of the interval.",
        ),
        period: Some((1, "SECOND")),
    },
    Row {
        service_code: "kms",
        quota_code: "L-E4FBCA5E",
        quota_name: "GetPublicKey request rate",
        value: 2000.0,
        adjustable: true,
        description: Some(
            "Maximum GetPublicKey requests per second. When you reach this quota, KMS rejects \
             requests for this operation for the remainder of the interval.",
        ),
        period: Some((1, "SECOND")),
    },
    Row {
        service_code: "kms",
        quota_code: "L-FB1A2EEA",
        quota_name: "RotateKeyOnDemand request rate",
        value: 5.0,
        adjustable: false,
        description: Some(
            "Maximum RotateKeyOnDemand requests per second. When you reach this quota, KMS \
             rejects requests for this operation for the remainder of the interval.",
        ),
        period: Some((1, "SECOND")),
    },
    Row {
        service_code: "kms",
        quota_code: "L-FB6513A2",
        quota_name: "ListResourceTags request rate",
        value: 2000.0,
        adjustable: true,
        description: Some(
            "Maximum ListResourceTags requests per second. When you reach this quota, KMS rejects \
             requests for this operation for the remainder of the interval.",
        ),
        period: Some((1, "SECOND")),
    },
];

/// The quota NAMES these bindings displaced: each is a quota this catalog used to publish
/// under a code the recording binds to another quota, and no source available here states
/// the code its own service publishes it under — so it is published under NO code rather
/// than under a neighbour's.
const DISPLACED: &[(&str, &[&str])] = &[
    (
        "events",
        &[
            "PutTargets throttle limit in transactions per second",
            "ListRules throttle limit in transactions per second",
        ],
    ),
    (
        "fms",
        &[
            "Rate of DeletePolicy requests",
            "Rate of GetViolationDetails requests",
            "Rate of ListProtocolsLists requests",
        ],
    ),
    (
        "fsx",
        &[
            "File caches",
            "ONTAP total SSD storage capacity",
            "OpenZFS volumes per file system",
            "Windows File Server backups per file system",
        ],
    ),
    (
        "gamelift",
        &[
            "Rate of CreateGameSessionQueue requests",
            "Rate of UpdateFleetCapacity requests",
            "Rate of StartGameSessionPlacement requests",
            "Instances per fleet",
        ],
    ),
    (
        "imagebuilder",
        &["Rate of ListComponents requests", "Images"],
    ),
];

/// The `(ServiceCode, ServiceName)` pairs the recorded `ListServices` inventory reports for
/// the codes this change re-labelled, plus `kms` — a code the report did not cite — so the
/// rule is asserted on an entry outside the cited set too.
const INVENTORY: &[(&str, &str)] = &[
    ("kms", "AWS Key Management Service (AWS KMS)"),
    ("pca-connector-ad", "Private CA Connector for Active Directory"),
    (
        "pca-connector-scep",
        "Private CA Connector for Simple Certificate Enrollment Protocol",
    ),
    (
        "route53-recovery-control-config",
        "Amazon Route 53 Recovery Control Configuration",
    ),
    (
        "route53-recovery-readiness",
        "Amazon Route 53 Recovery Readiness",
    ),
    ("route53profiles", "Route 53 Profiles"),
    ("rtbfabric", "RTB Fabric"),
    ("s3-outposts", "AWS S3 Outposts"),
    ("s3files", "Amazon S3 Files"),
    ("sagemaker", "Amazon SageMaker"),
    ("schemas", "Amazon EventBridge Schema Registry"),
];

/// Every catalog these rows belong to, keyed by `QuotaCode`, read over the wire.
async fn catalogs(
    caller: &Client,
) -> std::collections::BTreeMap<&'static str, std::collections::BTreeMap<String, serde_json::Value>>
{
    let mut catalogs = std::collections::BTreeMap::new();
    for row in ROWS {
        if !catalogs.contains_key(row.service_code) {
            catalogs.insert(
                row.service_code,
                default_quotas_by_code(caller, row.service_code).await,
            );
        }
    }
    catalogs
}

/// A pinned row is published under its OWN code, with the members the recording states for
/// that code and no sentence where it states none.
#[tokio::test]
async fn a_reference_row_carries_the_quota_published_under_its_code() {
    let engine = emulator();
    let caller = client(&engine, "eu-west-2");
    let catalogs = catalogs(&caller).await;

    for row in ROWS {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let served = catalogs[row.service_code]
            .get(row.quota_code)
            .unwrap_or_else(|| {
                panic!("case {case}: every code the service publishes answers a row, got none")
            });

        assert_eq!(
            served["QuotaName"],
            json!(row.quota_name),
            "case {case}: expected the name published under this code, {:?}, got {:?}",
            row.quota_name,
            served["QuotaName"]
        );
        assert_eq!(
            served["Value"].as_f64(),
            Some(row.value),
            "case {case}: expected the limit published under this code, {}, got {:?}",
            row.value,
            served["Value"]
        );
        assert_eq!(
            served["Adjustable"],
            json!(row.adjustable),
            "case {case}: expected Adjustable {}, got {:?}",
            row.adjustable,
            served["Adjustable"]
        );
        match row.description {
            Some(sentence) => assert_eq!(
                served["Description"],
                json!(sentence),
                "case {case}: expected the sentence the service publishes, {sentence:?}, got {:?}",
                served["Description"]
            ),
            None => assert_eq!(
                served["Description"],
                json!(null),
                "case {case}: a row whose published sentence no source states carries none, got \
                 {:?}",
                served["Description"]
            ),
        }
        match row.period {
            Some((period_value, period_unit)) => assert_eq!(
                served["Period"],
                json!({"PeriodValue": period_value, "PeriodUnit": period_unit}),
                "case {case}: expected the window the quota is published over, got {:?}",
                served["Period"]
            ),
            None => assert_eq!(
                served["Period"],
                json!(null),
                "case {case}: a counted or measured plane publishes no window, got {:?}",
                served["Period"]
            ),
        }
    }

    // A guard on the TABLE, not on the emulator: the rows must span the classes the rule
    // generalises over, so the assertions above are not one shape of row repeated. It fails
    // only if a later edit narrows the table.
    let services: BTreeSet<&str> = ROWS.iter().map(|row| row.service_code).collect();
    let rates = ROWS.iter().filter(|row| row.period.is_some()).count();
    let undescribed = ROWS.iter().filter(|row| row.description.is_none()).count();
    let fixed = ROWS.iter().filter(|row| !row.adjustable).count();
    assert!(
        services.len() >= 7
            && rates >= 3
            && undescribed >= 3
            && fixed >= 3
            && rates < ROWS.len()
            && undescribed < ROWS.len(),
        "case table: expected a table spanning the rule's classes, got {} services, {rates} \
         rate rows, {undescribed} rows with no published sentence and {fixed} fixed rows of \
         {} rows",
        services.len(),
        ROWS.len()
    );
}

/// A quota whose own `QuotaCode` no source states is published under NO code: it is gone
/// from its catalog rather than served under the code the recording binds to another quota.
#[tokio::test]
async fn a_displaced_quota_is_published_under_no_code() {
    let engine = emulator();
    let caller = client(&engine, "us-east-1");

    for (service_code, names) in DISPLACED {
        let served = default_quotas_by_code(&caller, service_code).await;
        let published: BTreeSet<&str> = served
            .values()
            .filter_map(|quota| quota["QuotaName"].as_str())
            .collect();
        for name in *names {
            assert!(
                !published.contains(name),
                "case {service_code}/{name:?}: a quota whose own code no source states is \
                 published under none, got it among {published:?}"
            );
        }
    }
}

/// Every pinned `ServiceCode` is listed with the `ServiceName` AWS lists FOR THAT CODE, and
/// the label the inventory reports is the one every row of that code's quota listings
/// carries.
#[tokio::test]
async fn a_listed_service_carries_the_name_recorded_for_its_own_code() {
    let engine = emulator();
    let caller = client(&engine, "ap-south-1");

    let listed = service_inventory(&caller).await;
    let names: std::collections::BTreeMap<&str, &str> = listed
        .iter()
        .filter_map(|service| {
            Some((
                service["ServiceCode"].as_str()?,
                service["ServiceName"].as_str()?,
            ))
        })
        .collect();

    for (service_code, service_name) in INVENTORY {
        let served = names.get(service_code).unwrap_or_else(|| {
            panic!("case {service_code}: the inventory must list every code AWS lists, got none")
        });
        assert_eq!(
            *served, *service_name,
            "case {service_code}: expected the name AWS lists for this code, {service_name:?}, \
             got {served:?}"
        );
    }

    // The label a client discovers in the inventory is the one every later row carries, so
    // the two cannot drift apart. Asserted on the pinned codes that publish a quota catalog;
    // a code this emulator publishes no rows for has no row to disagree.
    for (service_code, service_name) in INVENTORY {
        let rows = default_quotas(&caller, service_code).await;
        let labels: BTreeSet<&str> = rows
            .iter()
            .filter_map(|quota| quota["ServiceName"].as_str())
            .collect();
        if labels.is_empty() {
            continue;
        }
        assert_eq!(
            labels,
            BTreeSet::from([*service_name]),
            "case {service_code}: every row carries the one listed label, got {labels:?}"
        );
    }
}
