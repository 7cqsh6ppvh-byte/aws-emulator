// SPDX-License-Identifier: CC0-1.0

//! A published default-quota row carries the facts of the quota AWS publishes under ITS
//! `QuotaCode`, asserted over the seven catalogs this suite covers (`sns`,
//! `storagegateway`, `timestream`, `vpc`, `vpc-lattice`, `wafv2` and `workspaces`).
//!
//! THE RULE, one level above the rows below: a `QuotaCode` is the identity a client resolves
//! a quota by, so every member the row published under a code carries — `QuotaName`,
//! `Description`, `Value`, `Unit`, `Adjustable`, `Period`, `UsageMetric` and `QuotaContext` —
//! is the member AWS publishes UNDER THAT CODE and never a neighbouring quota's; a published
//! sentence is carried whole, including the clauses that name a hard ceiling or the quota it
//! multiplies with; an `AWS/Usage` dimension value is spelled as CloudWatch publishes it;
//! and a row's measurement block follows its CLASS — an API rate over the one-second window
//! with that API's `CallCount` summed under the `API` usage type, a counted resource plane
//! with that plane's `ResourceCount` at its `Maximum` under the `Resource` usage type over
//! the five-minute window those counts are published over. A plane whose code a sourced
//! binding took is published under the code it moved to, or under no row at all.
//!
//! SOURCE: AWS's published Service Quotas data for each of the seven service codes (what
//! `aws service-quotas list-aws-default-service-quotas --service-code <code>` reports) and
//! the recorded default-quota listing of each of them for which `QuotaCode` publishes which
//! quota, as `src/state/quota_rows/<code>.rs` carries them. A member no source available
//! here states is a choice of this catalog rather than a published fact, so a row leaves it
//! out of the pinning ([`Sentence::Unsourced`] for such a sentence) and this suite asserts
//! nothing about it.
//!
//! The table spans the class rather than one recording's row: seven services; rate rows
//! beside counted planes and measured capacities; rows published over no window beside the
//! one-second rate window and the five-minute resource-count window; metered rows beside
//! unmetered ones; adjustable beside fixed; quotas of the account beside quotas counted on
//! one resource; and limits from 2 to 128 000.
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`, `resource_count`,
//! `call_count`) is the one `quota_workflow.rs` owns.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::quota_workflow::{
    call_count, client, default_quotas_by_code, emulator, resource_count, Client, Metric,
};

/// The seven catalogs this suite covers.
const SERVICE_CODES: &[&str] = &[
    "sns",
    "storagegateway",
    "timestream",
    "vpc",
    "vpc-lattice",
    "wafv2",
    "workspaces",
];

/// What a row publishes for `Description`.
enum Sentence {
    /// AWS's own published sentence, verbatim, or the sentence of a CLASS whose wording a
    /// recorded row of that service states.
    Published(&'static str),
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
    value: f64,
    unit: &'static str,
    adjustable: bool,
    /// What the row publishes for `Description`.
    sentence: Sentence,
    /// `(PeriodValue, PeriodUnit)`, for a row published over a window.
    period: Option<(i32, &'static str)>,
    /// The `AWS/Usage` series the row is metered by, where it publishes one.
    metric: Option<Metric>,
    /// `(ContextScopeType, AdjustableAtLevel)`, for a quota counted on ONE resource.
    resource_plane: Option<(&'static str, &'static str)>,
}

/// The rows this suite pins, service by service.
fn rows() -> Vec<Row> {
    vec![
        // sns — three rows of the per-API transaction-rate class, each over the one-second
        // window and metered by that action's own call count.
        Row {
            service_code: "sns",
            quota_code: "L-93CEC191",
            quota_name: "ListTagsForResource Transactions per Second",
            value: 10.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum number of times the ListTagsForResource action can be called \
                 per second.",
            ),
            period: Some((1, "SECOND")),
            metric: Some(call_count("SNS", "ListTagsForResource")),
            resource_plane: None,
        },
        Row {
            service_code: "sns",
            quota_code: "L-6A04D1EB",
            quota_name: "RemovePermission Transactions per Second",
            value: 10.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum number of times the RemovePermission action can be called per \
                 second.",
            ),
            period: Some((1, "SECOND")),
            metric: Some(call_count("SNS", "RemovePermission")),
            resource_plane: None,
        },
        // The code the recording shows publishes a RATE rather than the counted FIFO-topic
        // plane this catalog used to serve under it: the window and the call count are the
        // class's, and the figure is the one this catalog publishes for the plane.
        Row {
            service_code: "sns",
            quota_code: "L-41B81227",
            quota_name: "ListPlatformApplications Transactions per Second",
            value: 15.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum number of times the ListPlatformApplications action can be \
                 called per second.",
            ),
            period: Some((1, "SECOND")),
            metric: Some(call_count("SNS", "ListPlatformApplications")),
            resource_plane: None,
        },
        // storagegateway — the capacity class: the unit is named IN the quota's own name, so
        // `Unit` is `None`, and the sentence is the class's with the gateway type in it.
        Row {
            service_code: "storagegateway",
            quota_code: "L-2EC26EAB",
            quota_name: "Tape gateway Upload Buffer Maximum in TiB",
            value: 2.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published("Maximum upload buffer size for Tape Gateway"),
            period: None,
            metric: None,
            resource_plane: None,
        },
        Row {
            service_code: "storagegateway",
            quota_code: "L-99E991AF",
            quota_name: "Stored volume gateway Upload Buffer Maximum in TiB",
            value: 2.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "Maximum upload buffer size for Stored Volume Gateway",
            ),
            period: None,
            metric: None,
            resource_plane: None,
        },
        Row {
            service_code: "storagegateway",
            quota_code: "L-FF1BE522",
            quota_name: "Cached volume gateway Upload Buffer Maximum in TiB",
            value: 2.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "Maximum upload buffer size for Cached Volume Gateway",
            ),
            period: None,
            metric: None,
            resource_plane: None,
        },
        Row {
            service_code: "storagegateway",
            quota_code: "L-803470D8",
            quota_name: "Cached volume gateway Cache Minimum in GiB",
            value: 150.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published("Minimum cache size for Cached Volume Gateway"),
            period: None,
            metric: None,
            resource_plane: None,
        },
        Row {
            service_code: "storagegateway",
            quota_code: "L-6F75AC83",
            quota_name: "Size of all cached volumes per gateway in TiB",
            value: 1024.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published("Total size of all cached volumes for a gateway"),
            period: None,
            metric: None,
            resource_plane: None,
        },
        // timestream — a counted plane with no window at all, the rate of one API, and a
        // counted plane of the account metered by its own resource count: the three shapes
        // the classification rule tells apart.
        Row {
            service_code: "timestream",
            quota_code: "L-05CF2F29",
            quota_name: "Measures per table",
            value: 8192.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published("The maximum number of measures per table."),
            period: None,
            metric: None,
            resource_plane: None,
        },
        Row {
            service_code: "timestream",
            quota_code: "L-7C9FE50E",
            quota_name: "DeleteTable request rate",
            value: 1.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "Maximum number of DeleteTable requests per second.",
            ),
            period: Some((1, "SECOND")),
            metric: Some(call_count("Timestream", "DeleteTable")),
            resource_plane: None,
        },
        Row {
            service_code: "timestream",
            quota_code: "L-FD5A0C1A",
            quota_name: "Databases per account",
            value: 500.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Unsourced,
            period: Some((5, "MINUTE")),
            metric: Some(resource_count("Timestream", "Database")),
            resource_plane: None,
        },
        // vpc — a sentence whose qualifying clauses are part of it, a metered plane whose
        // dimension value is spelled as CloudWatch publishes it, and two codes the recording
        // binds to planes this catalog had served elsewhere.
        Row {
            service_code: "vpc",
            quota_code: "L-2AFB9258",
            quota_name: "Security groups per network interface",
            value: 5.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum number of security groups per network interface. The maximum \
                 is 16. This quota, multiplied by the quota for rules per security group, \
                 cannot exceed 1000.",
            ),
            period: None,
            metric: None,
            resource_plane: None,
        },
        Row {
            service_code: "vpc",
            quota_code: "L-29B6F2EB",
            quota_name: "Interface VPC endpoints per VPC",
            value: 50.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum number of interface and gatewayLoadBalancer VPC endpoints per \
                 VPC.",
            ),
            period: Some((5, "MINUTE")),
            metric: Some(resource_count("EC2", "InterfaceVPCEndpointsPerVPC")),
            resource_plane: None,
        },
        Row {
            service_code: "vpc",
            quota_code: "L-3B4E38D2",
            quota_name: "VPC endpoints of type 'service network' per VPC",
            value: 500.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
            resource_plane: None,
        },
        Row {
            service_code: "vpc",
            quota_code: "L-CD17FD4B",
            quota_name: "Peered Network Address Usage",
            value: 128_000.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
            resource_plane: None,
        },
        // vpc-lattice — the four codes the recording binds, including the one it publishes
        // as a counted plane where this catalog had served a per-second rate.
        Row {
            service_code: "vpc-lattice",
            quota_code: "L-CF78395E",
            quota_name: "Rules per listener",
            value: 10.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
            resource_plane: None,
        },
        Row {
            service_code: "vpc-lattice",
            quota_code: "L-620C821E",
            quota_name: "Services per region",
            value: 2000.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum number of services per region. For additional capacity and \
                 limit increases, contact AWS Support.",
            ),
            period: None,
            metric: None,
            resource_plane: None,
        },
        Row {
            service_code: "vpc-lattice",
            quota_code: "L-9BC96FEF",
            quota_name: "Child Resource Configurations per Group Resource Configuration",
            value: 60.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
            resource_plane: None,
        },
        Row {
            service_code: "vpc-lattice",
            quota_code: "L-3DEC3B9F",
            quota_name: "Target groups per service",
            value: 10.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
            resource_plane: None,
        },
        // wafv2 — the association planes of one regional web ACL, counted on the web ACL,
        // beside the account's per-pattern-set plane, which is not.
        Row {
            service_code: "wafv2",
            quota_code: "L-2B217866",
            quota_name: "Maximum number of Amazon Bedrock AgentCore Gateway associations per \
                         web ACL in WAF for regional",
            value: 100.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum number of Amazon Bedrock AgentCore Gateway associations per \
                 web ACL for regional.",
            ),
            period: None,
            metric: None,
            resource_plane: Some(("AWS::WAFv2::WebACL", "ALL")),
        },
        Row {
            service_code: "wafv2",
            quota_code: "L-9FD4FE94",
            quota_name: "Maximum number of Amazon Cognito user pool associations per web ACL \
                         in WAF for regional",
            value: 100.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum number of Amazon Cognito user pool associations per web ACL \
                 for regional.",
            ),
            period: None,
            metric: None,
            resource_plane: Some(("AWS::WAFv2::WebACL", "ALL")),
        },
        Row {
            service_code: "wafv2",
            quota_code: "L-3D6A3ADF",
            quota_name: "AWS App Runner service associations per web ACL for regional",
            value: 100.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum number of AWS App Runner service associations per web ACL for \
                 regional.",
            ),
            period: None,
            metric: None,
            resource_plane: Some(("AWS::WAFv2::WebACL", "ALL")),
        },
        Row {
            service_code: "wafv2",
            quota_code: "L-11D00F38",
            quota_name: "Number of token domains per web ACL for regional",
            value: 10.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum number of token domains per web ACL for regional.",
            ),
            period: None,
            metric: None,
            resource_plane: Some(("AWS::WAFv2::WebACL", "ALL")),
        },
        Row {
            service_code: "wafv2",
            quota_code: "L-291AF103",
            quota_name: "Maximum number of patterns in a regex pattern set per account in WAF \
                         for regional",
            value: 10.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Published(
                "The maximum number of patterns in a regex pattern set in your account for \
                 regional.",
            ),
            period: None,
            metric: None,
            resource_plane: None,
        },
        // workspaces — a streaming-instance plane of the account's pools and the account's
        // own WorkSpaces, both metered by their plane's resource count, beside a plane
        // counted on ONE DIRECTORY, which is metered by no account-level series.
        Row {
            service_code: "workspaces",
            quota_code: "L-F7854FE2",
            quota_name: "General Purpose PowerPro streaming instances for WorkSpaces Pools",
            value: 10.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Published(
                "The maximum number of General Purpose PowerPro streaming instances that \
                 can be used for WorkSpaces Pools in this account in the current Region.",
            ),
            period: Some((5, "MINUTE")),
            metric: Some(resource_count(
                "WorkSpaces",
                "GeneralPurposePowerProStreamingInstancesForWorkSpacesPool",
            )),
            resource_plane: None,
        },
        Row {
            service_code: "workspaces",
            quota_code: "L-011B3C20",
            quota_name: "WorkSpaces",
            value: 1.0,
            unit: "None",
            adjustable: true,
            sentence: Sentence::Unsourced,
            period: Some((5, "MINUTE")),
            metric: Some(resource_count("WorkSpaces", "WorkSpace")),
            resource_plane: None,
        },
        Row {
            service_code: "workspaces",
            quota_code: "L-F61D0B79",
            quota_name: "IP access control groups per directory",
            value: 25.0,
            unit: "None",
            adjustable: false,
            sentence: Sentence::Unsourced,
            period: None,
            metric: None,
            resource_plane: None,
        },
    ]
}

/// `(ServiceCode, the code a sourced binding took, the quota that code used to carry)`: the
/// code answers its OWN quota now, and the plane it displaced is published under the code
/// that binding vacated (below) or under no row at all.
const DISPLACED: &[(&str, &str, &str)] = &[
    ("sns", "L-93CEC191", "ListSMSSandboxPhoneNumbers Transactions per Second"),
    ("sns", "L-6A04D1EB", "GetTopicAttributes Transactions per Second"),
    ("sns", "L-41B81227", "FIFO Topics per Account"),
    ("storagegateway", "L-2EC26EAB", "Maximum size of a cached volume"),
    ("storagegateway", "L-6F75AC83", "Gateways per Region"),
    ("storagegateway", "L-803470D8", "Virtual tapes in the tape archive"),
    ("storagegateway", "L-99E991AF", "Upload buffer storage per gateway"),
    ("storagegateway", "L-FF1BE522", "Audit logs per file share"),
    ("timestream", "L-05CF2F29", "CancelQuery request rate"),
    ("timestream", "L-7C9FE50E", "Dimensions per series"),
    ("timestream", "L-FD5A0C1A", "UpdateTable request rate"),
    ("vpc", "L-3B4E38D2", "Versions per customer-managed prefix list"),
    ("vpc", "L-CD17FD4B", "Traffic mirror sessions per Region"),
    ("vpc-lattice", "L-CF78395E", "Target groups per rule"),
    ("vpc-lattice", "L-620C821E", "Requests per second per service"),
    ("vpc-lattice", "L-9BC96FEF", "Services per account"),
    ("vpc-lattice", "L-3DEC3B9F", "Certificate associations per service"),
    ("wafv2", "L-2B217866", "Rule groups per Region"),
    ("wafv2", "L-9FD4FE94", "Resources per web ACL"),
    ("wafv2", "L-291AF103", "Regular expressions per regex pattern set"),
    ("wafv2", "L-11D00F38", "Regex pattern sets per Region"),
    ("wafv2", "L-3D6A3ADF", "Rate-based rules per web ACL"),
    ("workspaces", "L-F7854FE2", "Rate of StopWorkspaces requests"),
    ("workspaces", "L-F61D0B79", "Rate of RebuildWorkspaces requests"),
];

/// `(ServiceCode, the code a binding vacated, the plane published under it now)`: a plane a
/// sourced binding displaced is published under the code that binding left, so the code goes
/// on answering a row — a code AWS publishes a quota under that resolved nothing would make a
/// quota that exists in AWS look nonexistent.
const MOVED_ONTO: &[(&str, &str, &str)] = &[
    ("sns", "L-9A72FF33", "ListSMSSandboxPhoneNumbers Transactions per Second"),
    ("sns", "L-B96EDA7D", "GetTopicAttributes Transactions per Second"),
    ("sns", "L-A30AD1BE", "FIFO Topics per Account"),
    ("timestream", "L-6B1915C6", "Dimensions per series"),
    ("timestream", "L-3F031494", "UpdateTable request rate"),
    ("workspaces", "L-34D55C89", "Rate of RebuildWorkspaces requests"),
];

/// The quota NAMES these catalogs publish under NO code: the planes a sourced binding above
/// displaced that no source available here gives a code for. Minting one would publish a
/// quota under an identity AWS never assigned it.
const UNPUBLISHED: &[(&str, &str)] = &[
    ("storagegateway", "Gateways per Region"),
    ("storagegateway", "Virtual tapes in the tape archive"),
    ("storagegateway", "Audit logs per file share"),
    ("storagegateway", "Upload buffer storage per gateway"),
    ("timestream", "CancelQuery request rate"),
    ("vpc", "Versions per customer-managed prefix list"),
    ("vpc", "Traffic mirror sessions per Region"),
    ("vpc-lattice", "Target groups per rule"),
    ("vpc-lattice", "Requests per second per service"),
    ("vpc-lattice", "Certificate associations per service"),
    ("wafv2", "Rule groups per Region"),
    ("wafv2", "Resources per web ACL"),
    ("wafv2", "Regular expressions per regex pattern set"),
    ("wafv2", "Regex pattern sets per Region"),
    ("wafv2", "Rate-based rules per web ACL"),
    ("workspaces", "Rate of StopWorkspaces requests"),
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
        "QuotaContext": record.get("QuotaContext").cloned().unwrap_or(Value::Null),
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
        "QuotaContext": row.resource_plane.map_or(Value::Null, |(scope_type, level)| json!({
            "ContextScope": "RESOURCE",
            "ContextScopeType": scope_type,
            "AdjustableAtLevel": level,
        })),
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
        catalogs.insert(
            *service_code,
            default_quotas_by_code(caller, service_code).await,
        );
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

/// One code carries one quota: a code a sourced binding took no longer answers the plane it
/// displaced, that plane answers the code the binding vacated, and a plane left with no code
/// of its own is published under no row at all.
#[tokio::test]
async fn a_displaced_plane_leaves_the_code_it_moved_off() {
    let engine = emulator();
    let caller = client(&engine, "eu-central-1");
    let catalogs = catalogs(&caller).await;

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

    for (service_code, code, moved) in MOVED_ONTO {
        let case = format!("{service_code}/{code}");
        let row = catalogs[service_code]
            .get(*code)
            .unwrap_or_else(|| panic!("case {case}: the published catalog must carry this code"));
        assert_eq!(
            row["QuotaName"].as_str(),
            Some(*moved),
            "case {case}: expected the plane the binding displaced onto this code, got {row}"
        );
    }

    for (service_code, name) in UNPUBLISHED {
        for (code, quota) in &catalogs[service_code] {
            assert_ne!(
                quota["QuotaName"].as_str(),
                Some(*name),
                "case {service_code}/{code}: a plane with no code of its own is published \
                 under no row, got {quota}"
            );
        }
    }

    // And within each catalog one quota is published under exactly one code.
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

/// A row's measurement block follows its CLASS, over EVERY metered row these seven catalogs
/// publish rather than over the pinned ones alone: an API call count is summed over the
/// one-second window under the `API` usage type, and a resource count read at its `Maximum`
/// is published under the `Resource` usage type over the five-minute window those counts are
/// published over.
#[tokio::test]
async fn a_metered_row_carries_the_measurement_block_of_its_class() {
    let engine = emulator();
    let caller = client(&engine, "ap-northeast-1");
    let catalogs = catalogs(&caller).await;

    let mut rates = 0_usize;
    let mut resource_counts = 0_usize;
    for service_code in SERVICE_CODES {
        for (code, quota) in &catalogs[service_code] {
            let case = format!("{service_code}/{code}");
            let Some(metric) = quota.get("UsageMetric").filter(|metric| !metric.is_null()) else {
                continue;
            };
            assert_eq!(
                metric["MetricNamespace"], json!("AWS/Usage"),
                "case {case}: a usage metric is published in the AWS/Usage namespace, got \
                 {metric}"
            );
            let dimensions = &metric["MetricDimensions"];
            for dimension in ["Service", "Resource", "Type", "Class"] {
                assert!(
                    dimensions[dimension].as_str().is_some_and(|value| !value.is_empty()),
                    "case {case}: a usage metric names its {dimension} dimension, got {metric}"
                );
            }

            let statistic = metric["MetricStatisticRecommendation"].as_str().unwrap_or_default();
            match metric["MetricName"].as_str().unwrap_or_default() {
                "CallCount" => {
                    rates += 1;
                    assert_eq!(
                        (statistic, dimensions["Type"].as_str().unwrap_or_default()),
                        ("Sum", "API"),
                        "case {case}: a call count is the calls summed under the API usage \
                         type, got {metric}"
                    );
                    assert_eq!(
                        quota["Period"],
                        json!({"PeriodValue": 1, "PeriodUnit": "SECOND"}),
                        "case {case}: a per-API rate is published over the one-second window, \
                         got {quota}"
                    );
                }
                "ResourceCount" if statistic == "Maximum" => {
                    resource_counts += 1;
                    assert_eq!(
                        dimensions["Type"], json!("Resource"),
                        "case {case}: a resource count is published under the Resource usage \
                         type, got {metric}"
                    );
                    assert_eq!(
                        quota["Period"],
                        json!({"PeriodValue": 5, "PeriodUnit": "MINUTE"}),
                        "case {case}: a resource count is published over the five-minute \
                         window those counts are published over, got {quota}"
                    );
                }
                // A rate read off a resource series rather than off a call count is summed
                // over the rate's own window, which the row states.
                _ => assert_eq!(
                    statistic, "Sum",
                    "case {case}: expected a counted plane's maximum or a rate's sum, got \
                     {metric}"
                ),
            }
        }
    }

    assert!(
        rates >= 40 && resource_counts >= 10,
        "case catalog: the class rule must be asserted over the metered rows these catalogs \
         publish, got {rates} rate rows and {resource_counts} counted planes"
    );
}

/// The table spans the class it asserts: seven services, both adjustabilities, all three
/// window shapes, metered and unmetered rows, quotas of the account beside quotas counted on
/// one resource, and limits across three orders of magnitude — so the rule cannot pass by
/// matching one recorded row's shape.
#[test]
fn the_pinned_table_spans_the_class() {
    let rows = rows();
    let services: BTreeSet<&str> = rows.iter().map(|row| row.service_code).collect();
    assert_eq!(
        services.len(),
        SERVICE_CODES.len(),
        "expected a row from each covered catalog, got {services:?}"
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
        rows.iter().any(|row| row.metric.is_some()) && rows.iter().any(|row| row.metric.is_none()),
        "expected the table to span the metric shapes a row publishes"
    );
    assert!(
        rows.iter().any(|row| row.resource_plane.is_some())
            && rows.iter().any(|row| row.resource_plane.is_none()),
        "expected the table to span quotas of the account and quotas counted on one resource"
    );

    assert!(
        rows.iter()
            .any(|row| matches!(row.sentence, Sentence::Published(_)))
            && rows
                .iter()
                .any(|row| matches!(row.sentence, Sentence::Unsourced)),
        "expected the table to span rows whose sentence a source states and rows whose \
         sentence is this catalog's own choice"
    );

    let limits: BTreeSet<u64> = rows.iter().map(|row| row.value as u64).collect();
    assert!(
        limits.len() >= 8 && limits.contains(&2) && limits.contains(&128_000),
        "expected the table to span the limits these catalogs publish, got {limits:?}"
    );
}
