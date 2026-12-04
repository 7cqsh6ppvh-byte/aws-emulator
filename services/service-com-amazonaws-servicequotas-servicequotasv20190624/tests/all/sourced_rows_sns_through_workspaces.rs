// SPDX-License-Identifier: CC0-1.0

//! WHICH quota each `QuotaCode` of the notification, queueing, gateway, time-series,
//! networking, service-network, firewall and desktop catalogs publishes, for the codes a
//! source available here binds.
//!
//! `QuotaCode` is the row's identity — `GetAWSDefaultServiceQuota`, `GetServiceQuota` and
//! `RequestServiceQuotaIncrease` all resolve a quota by it — so a published row is a claim
//! about the quota the service publishes UNDER THAT CODE. The rule driven here over a
//! TABLE of codes from eight `ServiceCode`s: the row published under a code carries that
//! quota's own `QuotaName`, `Value`, `Unit`, `Adjustable`, `GlobalQuota`, `Period`,
//! `UsageMetric`, `QuotaContext` and `Description` — joined to the code, never paired with
//! it by position in some other list, with the sentence as the service words it rather than
//! a paraphrase — and the listing and `GetAWSDefaultServiceQuota` report the identical
//! record.
//!
//! Two corollaries are driven beside it: a plane a binding displaced is published under NO
//! code rather than under a neighbouring row's, and a code the catalog publishes always
//! answers exactly one row, so moving a quota to its own code never leaves another code
//! unanswered.
//!
//! The table spans what the rule generalises over: eight `ServiceCode`s; counted and
//! measured quotas (`None`, `Terabytes`); adjustable and fixed rows; no window, the
//! one-second window a request rate is published over and the five-minute window a
//! resource count is published over; unmetered rows beside both `AWS/Usage` metric shapes
//! (`CallCount` and `ResourceCount`); rows published as a quota OF A RESOURCE at both
//! adjustment levels; and limits from zero to a hundred thousand.
//!
//! The harness (`client`, `emulator`, `default_quotas`) is the one `quota_workflow.rs`
//! owns; a metric is described through the single `Metric` shape
//! `default_catalogs_sns_through_xray.rs` owns and a context through the one
//! `recorded_bindings_sns_through_xray.rs` owns.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::default_catalogs_sns_through_xray::{metric_json, Metric};
use crate::quota_workflow::{client, default_quotas as defaults, emulator};

/// One sourced binding: the code, and the members of the quota published under it.
struct Bound {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    /// The sentence the service publishes for the quota.
    description: &'static str,
    /// `(PeriodValue, PeriodUnit)`, for a row published over a window.
    period: Option<(i32, &'static str)>,
    metric: Metric,
    /// `(ContextScopeType, AdjustableAtLevel)`, for a row published as a quota OF A
    /// RESOURCE.
    resource_plane: Option<(&'static str, &'static str)>,
}

/// The bindings this suite pins.
///
/// SOURCE: the recorded `ListAWSDefaultServiceQuotas` response of each of these
/// `ServiceCode`s, which is the reference for which quota a code publishes, for that row's
/// limit and adjustability and for the wording of its `Description`. The catalog these are
/// seeded from is `src/state/quota_rows/<service>.rs`, which names the source of every
/// member beside it.
const BOUND: &[Bound] = &[
    // The notification catalog: the account's TOPIC plane, metered by the service's
    // resource count over the window those counts are published on, beside three of the
    // per-API transaction rates — two of which the listing publishes under the codes that
    // had carried a neighbouring row.
    Bound {
        service_code: "sns",
        quota_code: "L-61103206",
        quota_name: "Topics per Account",
        value: 100_000.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of Amazon SNS topics that an AWS account can create \
                      across all regions.",
        period: Some((5, "MINUTE")),
        metric: Metric::Resources {
            usage_service: "SNS",
            resource: "ApproximateNumberOfTopics",
        },
        resource_plane: None,
    },
    Bound {
        service_code: "sns",
        quota_code: "L-F35E8445",
        quota_name: "GetPlatformApplicationAttributes Transactions per Second",
        value: 900.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of times the GetPlatformApplicationAttributes action \
                      can be called per second.",
        period: Some((1, "SECOND")),
        metric: Metric::Calls {
            usage_service: "SNS",
            api: "GetPlatformApplicationAttributes",
        },
        resource_plane: None,
    },
    Bound {
        service_code: "sns",
        quota_code: "L-BBD4D2FF",
        quota_name: "Subscribe Transactions per Second",
        value: 100.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of times the Subscribe action can be called per \
                      second.",
        period: Some((1, "SECOND")),
        metric: Metric::Calls {
            usage_service: "SNS",
            api: "Subscribe",
        },
        resource_plane: None,
    },
    Bound {
        service_code: "sns",
        quota_code: "L-856966E8",
        quota_name: "OptInPhoneNumber Transactions per Second",
        value: 20.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of times the OptInPhoneNumber action can be called \
                      per second.",
        period: Some((1, "SECOND")),
        metric: Metric::Calls {
            usage_service: "SNS",
            api: "OptInPhoneNumber",
        },
        resource_plane: None,
    },
    // The queueing catalog: the CONDITION plane of a queue policy, a bare count beside the
    // action, statement and principal planes of the same document.
    Bound {
        service_code: "sqs",
        quota_code: "L-6A03DCE9",
        quota_name: "Conditions per Queue Policy",
        value: 10.0,
        unit: "None",
        adjustable: false,
        description: "The number of conditions in a queue policy.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    // The gateway catalog: the tape, volume and file planes of one gateway, which this
    // catalog had rotated among their codes, and the smallest virtual tape, whose published
    // name carries the unit it is measured in.
    Bound {
        service_code: "storagegateway",
        quota_code: "L-2232E8E3",
        quota_name: "Max virtual tapes in a VTL",
        value: 1500.0,
        unit: "None",
        adjustable: false,
        description: "Maximum number of virtual tapes for a virtual tape library (VTL)",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "storagegateway",
        quota_code: "L-98F44425",
        quota_name: "File size",
        value: 5.0,
        unit: "Terabytes",
        adjustable: false,
        description: "The maximum size of an individual file, which is the maximum size of an \
                      individual object in Amazon S3",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "storagegateway",
        quota_code: "L-5308FBCA",
        quota_name: "Size of all stored volumes per gateway in TiB",
        value: 512.0,
        unit: "None",
        adjustable: false,
        description: "Total size of all stored volumes for a gateway",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "storagegateway",
        quota_code: "L-7B01AFFB",
        quota_name: "Stored volumes per gateway",
        value: 32.0,
        unit: "None",
        adjustable: false,
        description: "Maximum number of stored volumes per gateway",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "storagegateway",
        quota_code: "L-96D17DE9",
        quota_name: "Minimum size of a virtual tape in GiB",
        value: 100.0,
        unit: "None",
        adjustable: false,
        description: "Minimum size of a virtual tape",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    // The time-series catalog: three of its per-API request rates, each under the code the
    // listing publishes it under — so a rate code answers a rate rather than a count, with
    // the one-second window and the call count of its own API.
    Bound {
        service_code: "timestream",
        quota_code: "L-F98EACE7",
        quota_name: "DescribeDatabase request rate",
        value: 5.0,
        unit: "None",
        adjustable: false,
        description: "Maximum number of DescribeDatabase requests per second.",
        period: Some((1, "SECOND")),
        metric: Metric::Calls {
            usage_service: "Timestream",
            api: "DescribeDatabase",
        },
        resource_plane: None,
    },
    Bound {
        service_code: "timestream",
        quota_code: "L-8892F7F6",
        quota_name: "CreateDatabase request rate",
        value: 1.0,
        unit: "None",
        adjustable: false,
        description: "Maximum number of CreateDatabase requests per second.",
        period: Some((1, "SECOND")),
        metric: Metric::Calls {
            usage_service: "Timestream",
            api: "CreateDatabase",
        },
        resource_plane: None,
    },
    Bound {
        service_code: "timestream",
        quota_code: "L-6C25862A",
        quota_name: "DescribeScheduledQuery request rate",
        value: 5.0,
        unit: "None",
        adjustable: false,
        description: "Maximum number of DescribeScheduledQuery requests per second.",
        period: Some((1, "SECOND")),
        metric: Metric::Calls {
            usage_service: "Timestream",
            api: "DescribeScheduledQuery",
        },
        resource_plane: None,
    },
    // The networking catalog: the per-VPC NAT gateway plane, the per-VPC IPv4 block plane
    // published as a quota OF the VPC with its own context and metric, and three planes
    // whose published sentence is the service's own wording.
    Bound {
        service_code: "vpc",
        quota_code: "L-12E49864",
        quota_name: "Regional NAT gateways per VPC",
        value: 5.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of regional NAT gateways per VPC. This includes \
                      regional NAT gateways in the pending, active, or deleting state.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "vpc",
        quota_code: "L-83CA0A9D",
        quota_name: "IPv4 CIDR blocks per VPC",
        value: 5.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of IPv4 CIDR blocks per VPC. The primary CIDR block \
                      and all secondary CIDR blocks count toward this quota. This quota can \
                      be increased up to a maximum of 50.",
        period: Some((5, "MINUTE")),
        metric: Metric::Resources {
            usage_service: "EC2",
            resource: "IPv4CidrBlocksPerVPC",
        },
        resource_plane: Some(("AWS::EC2::VPC", "ACCOUNT")),
    },
    Bound {
        service_code: "vpc",
        quota_code: "L-5F53652F",
        quota_name: "Elastic IP address quota per NAT gateway",
        value: 2.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of Elastic IP addresses that can be associated with \
                      a single NAT Gateway of connectivity type public.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "vpc",
        quota_code: "L-42B9C2CA",
        quota_name: "VPC Block Public Access exclusions per account per Region",
        value: 50.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of VPC Block Public Access exclusions that an \
                      account can have in a single Region at a time.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "vpc",
        quota_code: "L-CA6CC422",
        quota_name: "VPC endpoints of type 'resource' per VPC",
        value: 500.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of single resource endpoints in a VPC. For \
                      additional capacity and limit increases, contact AWS Support.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    // The service-network catalog: the endpoint plane of one service network at its
    // published limit, the code the listing publishes as adjustable, and two planes whose
    // sentence names the party the plane belongs to.
    Bound {
        service_code: "vpc-lattice",
        quota_code: "L-89DEA27F",
        quota_name: "VPC endpoints of type 'service network' per service network",
        value: 200.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of service network endpoints associated with a \
                      service network. For additional capacity and limit increases, contact \
                      AWS Support.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "vpc-lattice",
        quota_code: "L-CF78395E",
        quota_name: "Target groups per rule",
        value: 2.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of target groups one rule forwards to.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "vpc-lattice",
        quota_code: "L-5FF8F9B9",
        quota_name: "Resource configurations per AWS Region",
        value: 2000.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of resource configurations an AWS account can have \
                      per AWS Region. For additional capacity and limit increases, contact \
                      AWS Support.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "vpc-lattice",
        quota_code: "L-CA6A1CC5",
        quota_name: "Security groups per association",
        value: 5.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of security groups that you can add to an \
                      association between a VPC and a service network.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    // The firewall catalog: the account's regex-pattern character limit, the custom request
    // headers of one regional web ACL published as a quota OF the web ACL at the `ALL`
    // level, and the load-balancer association plane under the name the service publishes.
    Bound {
        service_code: "wafv2",
        quota_code: "L-0224FEE0",
        quota_name: "Maximum number of characters allowed in a regex pattern per account in \
                     WAF for regional",
        value: 200.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of characters allowed in a regex pattern in your \
                      account for regional.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "wafv2",
        quota_code: "L-2D9CB303",
        quota_name: "Maximum number of custom request headers per web ACL or rule group for \
                     regional",
        value: 100.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of custom request headers per web ACL or rule group \
                      for regional.",
        period: None,
        metric: Metric::None,
        resource_plane: Some(("AWS::WAFv2::WebACL", "ALL")),
    },
    Bound {
        service_code: "wafv2",
        quota_code: "L-C5E4D334",
        quota_name: "Maximum number of ALB associations per web ACL in WAF for regional",
        value: 100.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of ALB associations per web ACL for regional.",
        period: None,
        metric: Metric::None,
        resource_plane: Some(("AWS::WAFv2::WebACL", "ALL")),
    },
    Bound {
        service_code: "wafv2",
        quota_code: "L-BF0029B0",
        quota_name: "Maximum regex pattern sets per account in WAF for regional",
        value: 10.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of regex pattern sets you can create in your \
                      account for regional.",
        period: Some((5, "MINUTE")),
        metric: Metric::Resources {
            usage_service: "AWS WAF",
            resource: "RegexPatternSetsPerAccountRegional",
        },
        resource_plane: None,
    },
    // The desktop catalog: two hardware-bundle planes, each a count that starts at ZERO
    // for a new account and is metered by that bundle's own resource count over the
    // five-minute window — not the API rate their codes had carried.
    Bound {
        service_code: "workspaces",
        quota_code: "L-6E205E73",
        quota_name: "Graphics.g6f.2xlarge WorkSpaces",
        value: 0.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of Graphics.g6f.2xlarge WorkSpaces in this account \
                      in the current Region.",
        period: Some((5, "MINUTE")),
        metric: Metric::Resources {
            usage_service: "WorkSpaces",
            resource: "GraphicsG6f2xlargeWorkSpace",
        },
        resource_plane: None,
    },
    Bound {
        service_code: "workspaces",
        quota_code: "L-EF6817EC",
        quota_name: "Graphics.gr6.4xlarge WorkSpaces",
        value: 0.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of Graphics.gr6.4xlarge WorkSpaces in this account \
                      in the current Region.",
        period: Some((5, "MINUTE")),
        metric: Metric::Resources {
            usage_service: "WorkSpaces",
            resource: "GraphicsGr64xlargeWorkSpace",
        },
        resource_plane: None,
    },
];

/// The quota NAMES a binding above displaced, which are therefore published under no code
/// at all: a plane left with no code of its own is served by no row rather than under a
/// neighbouring quota's key.
const DISPLACED_NAMES: &[(&str, &str)] = &[
    ("sqs", "Visibility Timeout"),
    ("storagegateway", "Cache storage per gateway"),
    ("storagegateway", "Total virtual tape storage per gateway"),
    ("storagegateway", "Total stored volume storage per gateway"),
    ("storagegateway", "Minimum size of a virtual tape"),
    ("timestream", "Tables per database"),
    ("vpc", "Outstanding VPC peering connection requests"),
    ("wafv2", "Statement nesting depth per rule"),
    ("wafv2", "Rule groups per web ACL"),
    (
        "wafv2",
        "Maximum number of Application Load Balancer associations per web ACL in WAF for \
         regional",
    ),
    ("workspaces", "Rate of AssociateIpGroups requests"),
    ("workspaces", "Rate of RebootWorkspaces requests"),
];

/// The codes a binding above moved a quota ONTO or OFF OF, each of which must still answer
/// exactly one row: a code AWS publishes a quota under that resolved nowhere would make a
/// quota that exists in AWS look nonexistent.
///
/// SOURCE: the recorded `ListAWSDefaultServiceQuotas` response of each `ServiceCode`, which
/// carries a row under every one of these codes.
const PUBLISHED_CODES: &[(&str, &str)] = &[
    ("sns", "L-61103206"),
    ("sns", "L-F514C636"),
    ("sns", "L-F35E8445"),
    ("sns", "L-F6A3071A"),
    ("sns", "L-BBD4D2FF"),
    ("sns", "L-CC5551AD"),
    ("sqs", "L-6A03DCE9"),
    ("storagegateway", "L-2232E8E3"),
    ("storagegateway", "L-5308FBCA"),
    ("storagegateway", "L-7B01AFFB"),
    ("storagegateway", "L-96D17DE9"),
    ("storagegateway", "L-98F44425"),
    ("timestream", "L-0C6E4BCB"),
    ("timestream", "L-6C25862A"),
    ("timestream", "L-8892F7F6"),
    ("timestream", "L-F98EACE7"),
    ("vpc", "L-12E49864"),
    ("vpc", "L-83CA0A9D"),
    ("vpc-lattice", "L-89DEA27F"),
    ("vpc-lattice", "L-CF78395E"),
    ("wafv2", "L-0224FEE0"),
    ("wafv2", "L-2D9CB303"),
    ("workspaces", "L-6E205E73"),
    ("workspaces", "L-EF6817EC"),
];

/// The members a binding fixes, as the row must publish them.
fn published(bound: &Bound) -> Value {
    json!({
        "ServiceCode": bound.service_code,
        "QuotaCode": bound.quota_code,
        "QuotaName": bound.quota_name,
        "Value": bound.value,
        "Unit": bound.unit,
        "Adjustable": bound.adjustable,
        "GlobalQuota": false,
        "Description": bound.description,
        "Period": match bound.period {
            Some((value, unit)) => json!({"PeriodValue": value, "PeriodUnit": unit}),
            None => Value::Null,
        },
        "UsageMetric": metric_json(&bound.metric),
        "QuotaContext": crate::recorded_bindings_sns_through_xray::context_json(
            bound.resource_plane,
        ),
    })
}

/// The same members, read off a served record.
fn served(quota: &Value) -> Value {
    json!({
        "ServiceCode": quota["ServiceCode"],
        "QuotaCode": quota["QuotaCode"],
        "QuotaName": quota["QuotaName"],
        "Value": quota["Value"],
        "Unit": quota["Unit"],
        "Adjustable": quota["Adjustable"],
        "GlobalQuota": quota["GlobalQuota"],
        "Description": quota["Description"],
        "Period": quota["Period"],
        "UsageMetric": quota["UsageMetric"],
        "QuotaContext": quota["QuotaContext"],
    })
}

/// Every default quota of the services the tables name, read once per service.
async fn catalogs(caller: &crate::quota_workflow::Client) -> BTreeMap<&'static str, Vec<Value>> {
    let mut catalogs: BTreeMap<&'static str, Vec<Value>> = BTreeMap::new();
    for service_code in BOUND
        .iter()
        .map(|bound| bound.service_code)
        .chain(DISPLACED_NAMES.iter().map(|(service_code, _)| *service_code))
        .chain(PUBLISHED_CODES.iter().map(|(service_code, _)| *service_code))
    {
        if !catalogs.contains_key(service_code) {
            catalogs.insert(service_code, defaults(caller, service_code).await);
        }
    }
    catalogs
}

/// The table has to span the classes the rule generalises over, or the rows below prove
/// nothing about a row of another shape.
#[test]
fn the_table_spans_the_published_row_classes() {
    let services: BTreeSet<&str> = BOUND.iter().map(|bound| bound.service_code).collect();
    let units: BTreeSet<&str> = BOUND.iter().map(|bound| bound.unit).collect();
    let windows: BTreeSet<Option<&str>> = BOUND
        .iter()
        .map(|bound| bound.period.map(|(_, unit)| unit))
        .collect();
    let metric_shapes: BTreeSet<&str> = BOUND
        .iter()
        .map(|bound| match bound.metric {
            Metric::None => "none",
            Metric::Calls { .. } => "calls",
            Metric::Resources { .. } => "resources",
            Metric::ResourceRate { .. } => "resource-rate",
        })
        .collect();
    let levels: BTreeSet<&str> = BOUND
        .iter()
        .filter_map(|bound| bound.resource_plane.map(|(_, level)| level))
        .collect();
    let actual = (
        services.len(),
        units.len(),
        windows.len(),
        metric_shapes.len(),
        levels.len(),
        BOUND.iter().any(|bound| bound.adjustable),
        BOUND.iter().any(|bound| !bound.adjustable),
        BOUND.iter().any(|bound| bound.value == 0.0),
        BOUND.iter().any(|bound| bound.value >= 100_000.0),
    );
    assert_eq!(
        actual,
        (8, 2, 3, 3, 2, true, true, true, true),
        "case table: expected the eight services {services:?}, two units {units:?}, three \
         windows {windows:?}, three metric shapes {metric_shapes:?}, both adjustment levels \
         {levels:?}, both adjustabilities, a limit of zero and a limit in the hundreds of \
         thousands, got {actual:?}"
    );
    assert!(
        BOUND.iter().all(|bound| !bound.description.is_empty()),
        "case table: every row of this table pins a published sentence"
    );
}

/// RULE: the row published under a `QuotaCode` carries the `QuotaName`, `Value`, `Unit`,
/// `Adjustable`, `GlobalQuota`, `Period`, `UsageMetric`, `QuotaContext` and `Description`
/// of the quota the service publishes UNDER THAT CODE, and the single default read and the
/// listing report the identical record.
#[tokio::test]
async fn a_code_publishes_the_members_of_its_own_quota() {
    let engine = emulator();
    // Two Regions: a binding is a fact of the published catalog rather than of one
    // Region's view of it.
    for region in ["us-east-1", "eu-central-1"] {
        let caller = client(&engine, region);
        let listings = catalogs(&caller).await;

        for bound in BOUND {
            let case = format!("{region} {}/{}", bound.service_code, bound.quota_code);
            let pair = json!({"ServiceCode": bound.service_code, "QuotaCode": bound.quota_code});
            let quota =
                caller.ok("GetAWSDefaultServiceQuota", pair.clone()).await["Quota"].clone();
            assert_eq!(
                served(&quota),
                published(bound),
                "case {case}: expected the members the service publishes under this code, got \
                 {quota}"
            );

            let under_code: Vec<&Value> = listings[bound.service_code]
                .iter()
                .filter(|row| row["QuotaCode"] == json!(bound.quota_code))
                .collect();
            assert_eq!(
                under_code,
                vec![&quota],
                "case {case}: the listing must carry exactly the record the single read \
                 returned, got {under_code:?}"
            );
        }
    }
}

/// RULE: every code these catalogs publish answers exactly one row, so taking a quota to
/// the code it is published under never leaves another code unanswered.
#[tokio::test]
async fn every_published_code_answers_one_row() {
    let engine = emulator();
    let caller = client(&engine, "us-west-2");
    let listings = catalogs(&caller).await;

    for (service_code, quota_code) in PUBLISHED_CODES {
        let case = format!("{service_code}/{quota_code}");
        let rows: Vec<&Value> = listings[*service_code]
            .iter()
            .filter(|row| row["QuotaCode"] == json!(quota_code))
            .collect();
        assert_eq!(
            rows.len(),
            1,
            "case {case}: a published code answers exactly one row, got {rows:?}"
        );
        let quota = caller
            .ok(
                "GetAWSDefaultServiceQuota",
                json!({"ServiceCode": service_code, "QuotaCode": quota_code}),
            )
            .await["Quota"]
            .clone();
        assert_eq!(
            &quota, rows[0],
            "case {case}: the single read must return the listed row, got {quota}"
        );
    }
}

/// RULE: a plane a binding displaced is published under NO code — never under the code of
/// the quota that took its place, and never under a neighbouring row's.
#[tokio::test]
async fn a_displaced_plane_is_published_under_no_code() {
    let engine = emulator();
    let caller = client(&engine, "ap-south-1");
    let listings = catalogs(&caller).await;

    for (service_code, quota_name) in DISPLACED_NAMES {
        let case = format!("{service_code}/{quota_name:?}");
        let holders: Vec<&Value> = listings[*service_code]
            .iter()
            .filter(|row| row["QuotaName"] == json!(quota_name))
            .collect();
        assert!(
            holders.is_empty(),
            "case {case}: a plane with no code of its own is published under no row, got \
             {holders:?}"
        );
    }
}

/// RULE: a quota NAME is published once per `ServiceCode`, so no two codes of one catalog
/// can answer for the same plane after a rebinding.
#[tokio::test]
async fn no_two_codes_of_one_catalog_publish_the_same_quota_name() {
    let engine = emulator();
    let caller = client(&engine, "eu-west-1");
    let listings = catalogs(&caller).await;

    for (service_code, rows) in listings {
        let mut seen: BTreeMap<String, String> = BTreeMap::new();
        for row in rows {
            let name = row["QuotaName"].as_str().unwrap_or_default().to_string();
            let code = row["QuotaCode"].as_str().unwrap_or_default().to_string();
            if let Some(held) = seen.insert(name.clone(), code.clone()) {
                panic!(
                    "case {service_code}/{name:?}: one plane is published under one code, got \
                     it under both {held:?} and {code:?}"
                );
            }
        }
    }
}
