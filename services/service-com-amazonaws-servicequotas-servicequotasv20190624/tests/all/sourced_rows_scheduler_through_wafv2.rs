// SPDX-License-Identifier: CC0-1.0

//! WHICH quota each `QuotaCode` of the scheduling, secret, notification, queueing,
//! sign-on, gateway, time-series, networking, service-network and firewall catalogs
//! publishes, for the codes a source available here binds.
//!
//! `QuotaCode` is the only stable key Service Quotas exposes, so the row served under one
//! is a claim about the quota the service publishes UNDER THAT CODE. The rule driven here
//! over a TABLE of those codes: the row published under a code carries that quota's own
//! `QuotaName`, `Value`, `Unit`, `Adjustable`, `GlobalQuota`, `Period`, `UsageMetric`,
//! `QuotaContext` and `Description` — the sentence as the service words it, never a
//! paraphrase, never shortened and never a neighbouring quota's — and the listing and
//! `GetAWSDefaultServiceQuota` report the identical record.
//!
//! The table spans what the rule generalises over: ten `ServiceCode`s; counted and
//! measured quotas (`None`, `Bytes`, `Kilobytes`); adjustable and fixed rows; no window,
//! the one-second window a request rate is published over and the five-minute window a
//! resource count is published over; every `AWS/Usage` metric shape a row of these
//! catalogs carries beside unmetered rows; rows published as a quota OF A RESOURCE at two
//! adjustment levels; and limits from one to two hundred thousand.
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
/// SOURCE: the recorded `ListAWSDefaultServiceQuotas` response of each `ServiceCode`,
/// which is the reference for which quota a code publishes and for the wording of that
/// row's `Description`. The catalog these are seeded from is
/// `src/state/quota_rows/<service>.rs`, which names the source of every member beside it.
const BOUND: &[Bound] = &[
    // The scheduling catalog: the account's schedule-GROUP plane, one of the group API's
    // rates, and the invocation throttle whose sentence states that the invocations over
    // the limit are DELAYED rather than dropped.
    Bound {
        service_code: "scheduler",
        quota_code: "L-A632CD40",
        quota_name: "Number of schedule groups",
        value: 500.0,
        unit: "None",
        adjustable: true,
        description: "Maximum number of schedule groups per region.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "scheduler",
        quota_code: "L-03C881B9",
        quota_name: "ListScheduleGroups request rate",
        value: 10.0,
        unit: "None",
        adjustable: true,
        description: "Maximum ListScheduleGroups requests per second. When you reach this \
                      quota, EventBridge Scheduler rejects requests for this operation for \
                      the remainder of the interval.",
        period: Some((1, "SECOND")),
        metric: Metric::Calls {
            usage_service: "EventBridge Scheduler",
            api: "ListScheduleGroups",
        },
        resource_plane: None,
    },
    Bound {
        service_code: "scheduler",
        quota_code: "L-F6D2596E",
        quota_name: "Invocations throttle limit in transactions per second",
        value: 1000.0,
        unit: "None",
        adjustable: true,
        description: "An invocation is a schedule payload being delivered to the defined \
                      target. After the limit is reached, the invocations are throttled; \
                      that is, they still happen but they are delayed. This is adjustable \
                      to tens of thousands of transactions per second.",
        period: Some((1, "SECOND")),
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "scheduler",
        quota_code: "L-1DC60392",
        quota_name: "ListTagsForResource request rate",
        value: 10.0,
        unit: "None",
        adjustable: true,
        description: "Lists the tags associated with the Scheduler resource.",
        period: Some((1, "SECOND")),
        metric: Metric::Calls {
            usage_service: "EventBridge Scheduler",
            api: "ListTagsForResource",
        },
        resource_plane: None,
    },
    // The secret catalog: a rate published over SEVERAL operations at once (so no one
    // operation's call count meters it), a single-operation rate, and the secret-value
    // size whose sentence states what the figure counts for a string value.
    Bound {
        service_code: "secretsmanager",
        quota_code: "L-8679C9D9",
        quota_name: "Combined rate of RotateSecret and CancelRotateSecret API requests",
        value: 50.0,
        unit: "None",
        adjustable: false,
        description: "The maximum transactions per second for RotateSecret and \
                      CancelRotateSecret API requests combined.",
        period: Some((1, "SECOND")),
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "secretsmanager",
        quota_code: "L-FC17872E",
        quota_name: "Rate of ListSecrets API requests",
        value: 100.0,
        unit: "None",
        adjustable: false,
        description: "The maximum transactions per second for ListSecrets API requests.",
        period: Some((1, "SECOND")),
        metric: Metric::Calls {
            usage_service: "Secrets Manager",
            api: "ListSecrets",
        },
        resource_plane: None,
    },
    Bound {
        service_code: "secretsmanager",
        quota_code: "L-2F24C883",
        quota_name: "Secret value size",
        value: 65_536.0,
        unit: "Bytes",
        adjustable: false,
        description: "The maximum size of an encrypted secret value. If the secret value is \
                      a string, then this is the number of characters permitted in the \
                      secret value.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "secretsmanager",
        quota_code: "L-2F66C23C",
        quota_name: "Secrets",
        value: 500_000.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of secrets in each AWS Region of this AWS account.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    // The notification catalog: the sandbox verification rate the service serves ONE call
    // per second, beside a platform-endpoint rate it serves nine hundred.
    Bound {
        service_code: "sns",
        quota_code: "L-B3509C67",
        quota_name: "VerifySMSSandboxPhoneNumber Transactions per Second",
        value: 1.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of times the VerifySMSSandboxPhoneNumber action \
                      can be called per second.",
        period: Some((1, "SECOND")),
        metric: Metric::Calls {
            usage_service: "SNS",
            api: "VerifySMSSandboxPhoneNumber",
        },
        resource_plane: None,
    },
    Bound {
        service_code: "sns",
        quota_code: "L-E1E48E53",
        quota_name: "CreatePlatformEndpoint Transactions per Second",
        value: 900.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of times the CreatePlatformEndpoint action can be \
                      called per second.",
        period: Some((1, "SECOND")),
        metric: Metric::Calls {
            usage_service: "SNS",
            api: "CreatePlatformEndpoint",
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
    // The queueing catalog: the message SIZE in kilobytes, the queue-policy action count,
    // and the delivery delay the service publishes in `Unit` `None` with the minutes in
    // the quota's own sentence.
    Bound {
        service_code: "sqs",
        quota_code: "L-49DA5CEC",
        quota_name: "Message Size",
        value: 1024.0,
        unit: "Kilobytes",
        adjustable: false,
        description: "The size of a message, in kilobytes.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "sqs",
        quota_code: "L-79B6240C",
        quota_name: "Actions per Queue Policy",
        value: 7.0,
        unit: "None",
        adjustable: false,
        description: "The number of actions in a queue policy.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "sqs",
        quota_code: "L-A7816957",
        quota_name: "Queue Delivery Delay",
        value: 15.0,
        unit: "None",
        adjustable: false,
        description: "The length of time, in minutes, by which to delay the initial \
                      delivery of messages to a queue.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "sqs",
        quota_code: "L-4BE1B2BD",
        quota_name: "Tags per Queue",
        value: 50.0,
        unit: "None",
        adjustable: false,
        description: "The number of tags added to a queue.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    // The sign-on catalog: the USER plane of one instance, two hundred thousand of them.
    Bound {
        service_code: "sso",
        quota_code: "L-3C8D41A0",
        quota_name: "Number of users supported in IAM Identity Center",
        value: 200_000.0,
        unit: "None",
        adjustable: true,
        description: "The default number of users supported in IAM Identity Center.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    // The gateway catalog: the cached-volume count of one gateway and the file gateway's
    // hard cache MINIMUM, which the service publishes as not adjustable.
    Bound {
        service_code: "storagegateway",
        quota_code: "L-761F1680",
        quota_name: "Cached volumes per gateway",
        value: 32.0,
        unit: "None",
        adjustable: false,
        description: "Maximum number of cached volumes per gateway",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "storagegateway",
        quota_code: "L-BD85E1A6",
        quota_name: "File gateway Cache Minimum in GiB",
        value: 150.0,
        unit: "None",
        adjustable: false,
        description: "Minimum cache size for File Gateway",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "storagegateway",
        quota_code: "L-2E88EE16",
        quota_name: "Cached volume size in TiB",
        value: 32.0,
        unit: "None",
        adjustable: false,
        description: "Maximum size of a cached volume",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    // The time-series catalog: a control-plane rate served ONE request per second, the
    // account's table plane metered by a RESOURCE count over the window those counts are
    // published over, and the magnetic-store partition plane.
    Bound {
        service_code: "timestream",
        quota_code: "L-7565C2A8",
        quota_name: "CreateTable request rate",
        value: 1.0,
        unit: "None",
        adjustable: false,
        description: "Maximum number of CreateTable requests per second.",
        period: Some((1, "SECOND")),
        metric: Metric::Calls {
            usage_service: "Timestream",
            api: "CreateTable",
        },
        resource_plane: None,
    },
    Bound {
        service_code: "timestream",
        quota_code: "L-1222731D",
        quota_name: "Tables per account",
        value: 50_000.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of tables you can create per AWS account.",
        period: Some((5, "MINUTE")),
        metric: Metric::Resources {
            usage_service: "Timestream",
            resource: "Table",
        },
        resource_plane: None,
    },
    Bound {
        service_code: "timestream",
        quota_code: "L-BFCD0C9E",
        quota_name: "Maximum count of active magnetic store partitions per database",
        value: 250.0,
        unit: "None",
        adjustable: false,
        description: "Maximum number of active magnetic store partitions per database. A \
                      partition may remain active for up to 6 hours after receiving \
                      ingestion.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "timestream",
        quota_code: "L-6044E01C",
        quota_name: "DescribeBatchLoadTask request rate",
        value: 5.0,
        unit: "None",
        adjustable: false,
        description: "Maximum number of DescribeBatchLoadTask requests per second.",
        period: Some((1, "SECOND")),
        metric: Metric::Calls {
            usage_service: "Timestream",
            api: "DescribeBatchLoadTask",
        },
        resource_plane: None,
    },
    // The networking catalog: the shared-subnet plane the service publishes as
    // ADJUSTABLE, and the NAT-gateway plane whose sentence names the gateway states that
    // count toward it.
    Bound {
        service_code: "vpc",
        quota_code: "L-44499CD2",
        quota_name: "Subnets that can be shared with an account",
        value: 100.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of subnets that can be shared with an AWS account.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "vpc",
        quota_code: "L-FE5A380F",
        quota_name: "NAT gateways per Availability Zone",
        value: 5.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of NAT gateways per Availability Zone. This \
                      includes NAT gateways in the pending, active, or deleting state.",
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
        description: "The maximum number of IPv4 CIDR blocks per VPC. The primary CIDR \
                      block and all secondary CIDR blocks count toward this quota. This \
                      quota can be increased up to a maximum of 50.",
        period: Some((5, "MINUTE")),
        metric: Metric::Resources {
            usage_service: "EC2",
            resource: "IPv4CidrBlocksPerVPC",
        },
        resource_plane: Some(("AWS::EC2::VPC", "ACCOUNT")),
    },
    // The service-network catalog: the Region's service-network plane and one service
    // network's endpoint plane, each with the clause that states the quota is raised by
    // support request rather than self-service.
    Bound {
        service_code: "vpc-lattice",
        quota_code: "L-9CAD07FB",
        quota_name: "Service networks per region",
        value: 50.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of service networks per region. For additional \
                      capacity and limit increases, contact AWS Support.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "vpc-lattice",
        quota_code: "L-75D4A19E",
        quota_name: "Service associations per service network",
        value: 500.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of services that you can associate with a single \
                      service network. For additional capacity and limit increases, contact \
                      AWS Support.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    Bound {
        service_code: "vpc-lattice",
        quota_code: "L-87FCA9B2",
        quota_name: "Auth policy size",
        value: 10.0,
        unit: "Kilobytes",
        adjustable: false,
        description: "The maximum size of a JSON file in an Auth policy.",
        period: None,
        metric: Metric::None,
        resource_plane: None,
    },
    // The firewall catalog: two planes of ONE regional web ACL — the capacity units the
    // service publishes as fixed, and the load-balancer associations it publishes as
    // raisable for an individual web ACL as well as account-wide.
    Bound {
        service_code: "wafv2",
        quota_code: "L-D9F31E8A",
        quota_name: "Maximum number of web ACL capacity units in a web ACL in WAF for \
                     regional",
        value: 5000.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of web ACL capacity units allowed in a web ACL for \
                      regional.",
        period: None,
        metric: Metric::None,
        resource_plane: Some(("AWS::WAFv2::WebACL", "ACCOUNT")),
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
        quota_code: "L-D6DA96AE",
        quota_name: "Maximum IP sets per account in WAF for regional",
        value: 100.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of IP sets you can create in your account for \
                      regional.",
        period: Some((5, "MINUTE")),
        metric: Metric::Resources {
            usage_service: "AWS WAF",
            resource: "IpSetsPerAccountRegional",
        },
        resource_plane: None,
    },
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

/// The table spans the classes the rule generalises over, so the rows below prove
/// something about a row of another shape too.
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
        BOUND.iter().any(|bound| bound.value <= 1.0),
        BOUND.iter().any(|bound| bound.value >= 100_000.0),
    );
    assert_eq!(
        actual,
        (10, 3, 3, 3, 2, true, true, true, true),
        "case table: expected the ten services {services:?}, three units {units:?}, three \
         windows {windows:?}, three metric shapes {metric_shapes:?}, both adjustment levels \
         {levels:?}, both adjustabilities, a limit of one and a limit in the hundreds of \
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
        let mut listings: BTreeMap<&str, Vec<Value>> = BTreeMap::new();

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

            let listed = match listings.get(bound.service_code) {
                Some(listed) => listed,
                None => {
                    let listed = defaults(&caller, bound.service_code).await;
                    listings.entry(bound.service_code).or_insert(listed)
                }
            };
            let under_code: Vec<&Value> = listed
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

/// RULE: a quota NAME is published once per `ServiceCode`, so no two codes of one catalog
/// can answer for the same plane after a rebinding.
#[tokio::test]
async fn no_two_codes_of_one_catalog_publish_the_same_quota_name() {
    let engine = emulator();
    let caller = client(&engine, "us-west-2");
    let services: BTreeSet<&str> = BOUND.iter().map(|bound| bound.service_code).collect();

    for service_code in services {
        let mut seen: BTreeMap<String, String> = BTreeMap::new();
        for row in defaults(&caller, service_code).await {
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

/// RULE: a catalog has no empty sentence — a row either publishes the service's own text
/// or publishes no `Description` member at all, never the empty string the model's
/// `@length 0..350` would otherwise allow.
#[tokio::test]
async fn a_published_sentence_is_never_empty() {
    let engine = emulator();
    let caller = client(&engine, "ap-south-1");
    let services: BTreeSet<&str> = BOUND.iter().map(|bound| bound.service_code).collect();

    let mut described = 0_usize;
    for service_code in services {
        for row in defaults(&caller, service_code).await {
            let code = row["QuotaCode"].as_str().unwrap_or_default();
            match row.get("Description") {
                None | Some(Value::Null) => {}
                Some(Value::String(text)) => {
                    assert!(
                        !text.trim().is_empty(),
                        "case {service_code}/{code}: a published sentence is the service's own \
                         text, got {text:?}"
                    );
                    assert!(
                        text.len() <= 350,
                        "case {service_code}/{code}: the modelled QuotaDescription is at most \
                         350 characters, got {} in {text:?}",
                        text.len()
                    );
                    described += 1;
                }
                Some(other) => panic!(
                    "case {service_code}/{code}: Description is a string, got {other}"
                ),
            }
        }
    }
    assert!(
        described >= BOUND.len(),
        "case catalog: the rule must be asserted over at least the pinned rows, got \
         {described} described rows"
    );
}
