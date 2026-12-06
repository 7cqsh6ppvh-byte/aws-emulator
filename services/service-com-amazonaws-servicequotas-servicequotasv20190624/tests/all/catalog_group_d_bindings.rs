// SPDX-License-Identifier: CC0-1.0

//! The default-quota catalogs of `acm`, `acm-pca`, `aco-automation`, `agent-registry`,
//! `aidevops` and `amplify`, over the wire.
//!
//! THE RULE: a service's AWS-default catalog publishes ONE row per quota AWS publishes
//! for it, under the `QuotaCode` AWS mints for that quota, and the row carries that
//! quota's own published `QuotaName`, `Value`, `Unit`, `Adjustable`, `GlobalQuota`,
//! `Period`, `UsageMetric` and `Description` — the `Description` serialized whenever the
//! service publishes one. A code AWS publishes therefore resolves to a row, through
//! `ListAWSDefaultServiceQuotas` and through `GetAWSDefaultServiceQuota` alike, rather
//! than to nothing.
//!
//! The rows below span what the rule generalises over rather than one recorded response:
//! six service codes; per-API request rates in three published name forms beside counted
//! planes, concurrency planes and sizes; the countable `None` unit beside `Count`,
//! `Count/Second` and `Gigabytes`; adjustable rows beside fixed ones; limits from 1 to
//! 1,000,000; the one-second rate window beside rows published over no window; rows
//! metered by a `CallCount` beside rows AWS publishes no usage for; and rows whose
//! published sentence the evidence states beside a row it does not, which publishes no
//! `Description` at all.
//!
//! Beyond the pinned rows, the per-API RATE CLASSES of four of these catalogs are asserted
//! over EVERY row of the class the catalog publishes, not only the rows this change added:
//! a class's published sentence is fixed text around the operation named in the row's own
//! `QuotaName`, so a row of the class that words its sentence any other way — or carries a
//! neighbour's operation, or no sentence at all — fails here.
//!
//! SOURCE for every expectation: AWS's published Service Quotas data for each of the six
//! service codes (what `aws service-quotas list-aws-default-service-quotas --service-code
//! <code>` reports) and the recorded default-quota listing of each code for which
//! `QuotaCode` publishes which quota and for the name, limit, unit, adjustability, window,
//! metric and sentence it states — which is where `src/state/quota_rows/<code>.rs` takes
//! each row from. `smithy_query(query="shape", shape="ServiceQuota")` for the modelled
//! members. A member no source available here states is a choice of this catalog rather
//! than a published fact, so a row leaves it out of the pinning ([`Row::value_pinned`] is
//! `false` and [`Row::description`] `None` for such a member) and this suite asserts
//! nothing about it.
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`, `call_count`) is the one
//! `quota_workflow.rs` owns.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::quota_workflow::{call_count, client, default_quotas_by_code, emulator, Client, Metric};

/// The six catalogs this suite covers.
const SERVICE_CODES: &[&str] = &[
    "acm",
    "acm-pca",
    "aco-automation",
    "agent-registry",
    "aidevops",
    "amplify",
];

/// The `AWS/Usage` display names CloudWatch publishes these services' call counts under.
const ACM_USAGE_SERVICE: &str = "Certificate Manager";
const AGENT_REGISTRY_USAGE_SERVICE: &str = "Agent Registry";

/// One published row: the code, and the facts the service publishes under it.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    /// Whether a source available here states the published LIMIT: `false` for a row whose
    /// quota is sourced while its own figure is not, which this suite leaves unpinned
    /// because a wrong assertion would be worse than no assertion.
    value_pinned: bool,
    unit: &'static str,
    adjustable: bool,
    /// The published sentence, where a source available here states its text; `None` for a
    /// row whose own sentence no source states, which publishes none.
    description: Option<&'static str>,
    /// `(PeriodValue, PeriodUnit)` of a quota published over a window.
    period: Option<(i32, &'static str)>,
    /// The `AWS/Usage` series the row is metered by, where it publishes one.
    metric: Option<Metric>,
}

/// A countable, adjustable, per-Region row published over no window and metered by
/// nothing: the shape most of these rows have, so only the rows that differ say so.
fn row(
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
) -> Row {
    Row {
        service_code,
        quota_code,
        quota_name,
        value,
        value_pinned: true,
        unit: "None",
        adjustable: true,
        description: None,
        period: None,
        metric: None,
    }
}

/// The one-second window every per-API rate row of these catalogs is published over.
const PER_SECOND: Option<(i32, &str)> = Some((1, "SECOND"));

/// The rows this suite pins: the quota each of these codes publishes.
fn rows() -> Vec<Row> {
    vec![
        // acm — the rate of an ACME-endpoint operation served for a CERTIFICATE
        // AUTHORITY, whose name and sentence both name that CA, published as adjustable
        // and metered with the operation's own call count.
        Row {
            description: Some(
                "The maximum number of RevokeCertificate requests per second to an ACME \
                 endpoint (Public CA).",
            ),
            period: PER_SECOND,
            metric: Some(call_count(ACM_USAGE_SERVICE, "RevokeCertificate")),
            ..row(
                "acm",
                "L-4C8B8B5F",
                "Rate of RevokeCertificate requests (Public CA)",
                50.0,
            )
        },
        // The same class with the CA qualifier as AWS publishes it on this row — in lower
        // case, which is why the qualifier is the row's own rather than the class's.
        Row {
            description: Some(
                "The maximum number of ChangeAccountKey requests per second to an ACME \
                 endpoint (public CA).",
            ),
            period: PER_SECOND,
            metric: Some(call_count(ACM_USAGE_SERVICE, "ChangeAccountKey")),
            ..row(
                "acm",
                "L-67CE8F15",
                "Rate of ChangeAccountKey requests (public CA)",
                50.0,
            )
        },
        // The service's other published rate form, named for the API alone.
        Row {
            description: Some("The maximum number of ListAcmeEndpoints API requests per second."),
            period: PER_SECOND,
            metric: Some(call_count(ACM_USAGE_SERVICE, "ListAcmeEndpoints")),
            ..row(
                "acm",
                "L-EF1F514F",
                "Rate of ListAcmeEndpoints API requests",
                50.0,
            )
        },
        // acm-pca — the second row of this service's rate class AWS publishes as
        // ADJUSTABLE, beside three fixed rows of it at three different limits. Its limit
        // is cited from AWS's published request-rate table rather than from the recorded
        // listing, which states the row's name, adjustability and sentence but not its
        // figure — so the limit is left out of the pinning here.
        Row {
            value_pinned: false,
            description: Some(
                "The maximum number of GetCertificate requests that can be performed in an \
                 account in the current Region each second.",
            ),
            period: PER_SECOND,
            ..row("acm-pca", "L-1725E639", "Rate of GetCertificate requests", 20.0)
        },
        Row {
            adjustable: false,
            description: Some(
                "The maximum number of ListPermissions requests that can be performed in an \
                 account in the current Region each second.",
            ),
            period: PER_SECOND,
            ..row("acm-pca", "L-20AFF03D", "Rate of ListPermissions requests", 5.0)
        },
        Row {
            adjustable: false,
            description: Some(
                "The maximum number of DeletePermission requests that can be performed in an \
                 account in the current Region each second.",
            ),
            period: PER_SECOND,
            ..row(
                "acm-pca",
                "L-511291FD",
                "Rate of DeletePermission requests",
                1.0,
            )
        },
        Row {
            adjustable: false,
            description: Some(
                "The maximum number of DeletePolicy requests that can be performed in an \
                 account in the current Region each second.",
            ),
            period: PER_SECOND,
            ..row("acm-pca", "L-F4B48431", "Rate of DeletePolicy requests", 5.0)
        },
        // The revoked certificates of one CA with complete CRLs enabled: a COUNT of six
        // figures rather than a rate, so no window and not the rate class's sentence —
        // the sentence AWS publishes for this code, which names the CA configuration the
        // quota applies to.
        Row {
            adjustable: false,
            description: Some(
                "The maximum number of revoked, unexpired private certificates in an account \
                 in the current Region. This quota applies only to certificates issued when \
                 the CA had complete CRLs enabled.",
            ),
            ..row(
                "acm-pca",
                "L-DFF54388",
                "Number of revoked private certificates for each CA with complete CRLs enabled",
                1_000_000.0,
            )
        },
        // aco-automation — the throttle class, whose name precedes the operation it
        // throttles and whose rows AWS publishes as fixed.
        Row {
            adjustable: false,
            description: Some(
                "Maximum number of ListAutomationEventSteps requests you can make per second \
                 per account in the current region.",
            ),
            period: PER_SECOND,
            ..row(
                "aco-automation",
                "L-20A8A678",
                "Throttle rate limit for ListAutomationEventSteps",
                5.0,
            )
        },
        Row {
            adjustable: false,
            description: Some(
                "Maximum number of UpdateAutomationRule requests you can make per second per \
                 account in the current region.",
            ),
            period: PER_SECOND,
            ..row(
                "aco-automation",
                "L-218E92FD",
                "Throttle rate limit for UpdateAutomationRule",
                5.0,
            )
        },
        Row {
            adjustable: false,
            description: Some(
                "Maximum number of ListAutomationRulePreviewSummaries requests you can make \
                 per second per account in the current region.",
            ),
            period: PER_SECOND,
            ..row(
                "aco-automation",
                "L-4B1FBD72",
                "Throttle rate limit for ListAutomationRulePreviewSummaries",
                5.0,
            )
        },
        Row {
            adjustable: false,
            description: Some(
                "Maximum number of GetEnrollmentConfiguration requests you can make per \
                 second per account in the current region.",
            ),
            period: PER_SECOND,
            ..row(
                "aco-automation",
                "L-AB8958E4",
                "Throttle rate limit for GetEnrollmentConfiguration",
                5.0,
            )
        },
        // agent-registry — the registry's rate class: counted in `Count/Second` over the
        // one-second window, metered with the operation's call count, and fixed. The
        // listing row is published at a rate of its own, the other two at the class's.
        Row {
            unit: "Count/Second",
            adjustable: false,
            description: Some(
                "The maximum number of ListRegistries API requests per second per account per \
                 Region",
            ),
            period: PER_SECOND,
            metric: Some(call_count(AGENT_REGISTRY_USAGE_SERVICE, "ListRegistries")),
            ..row(
                "agent-registry",
                "L-54A26A66",
                "ListRegistries requests per second",
                5.0,
            )
        },
        Row {
            unit: "Count/Second",
            adjustable: false,
            description: Some(
                "The maximum number of UpdateRegistryRecordStatus API requests per second per \
                 account per Region",
            ),
            period: PER_SECOND,
            metric: Some(call_count(
                AGENT_REGISTRY_USAGE_SERVICE,
                "UpdateRegistryRecordStatus",
            )),
            ..row(
                "agent-registry",
                "L-ECDA7BFC",
                "UpdateRegistryRecordStatus requests per second",
                10.0,
            )
        },
        Row {
            unit: "Count/Second",
            adjustable: false,
            description: Some(
                "The maximum number of UntagResource API requests per second per account per \
                 Region",
            ),
            period: PER_SECOND,
            metric: Some(call_count(AGENT_REGISTRY_USAGE_SERVICE, "UntagResource")),
            ..row(
                "agent-registry",
                "L-F9E1296A",
                "UntagResource requests per second",
                10.0,
            )
        },
        // aidevops — the investigations one agent space may run at once, counted in
        // `Count`, with the sentence AWS publishes for this code: the plane read as prose
        // and then how far an increase is granted.
        Row {
            unit: "Count",
            description: Some(
                "Concurrent investigations per agent space. Quota increase requests for \
                 values up to 10 are approved automatically, while requests above 20 are \
                 typically not granted. Please provide a business justification and use case \
                 pattern when requesting higher limits.",
            ),
            ..row(
                "aidevops",
                "L-1553F789",
                "concurrent-investigations-per-agent-space",
                3.0,
            )
        },
        // amplify — the APP plane of the account, a row whose own published sentence no
        // source available here states, so it publishes none.
        row("amplify", "L-1BED97F3", "Apps", 25.0),
        // A CONCURRENCY plane of the same catalog, likewise published with no sentence.
        row("amplify", "L-2A8ABB91", "Concurrent jobs", 5.0),
        // The SIZE rows of the same catalog: gigabytes and fixed, the two whose published
        // sentence the evidence states described with it and the two it does not with
        // none.
        Row {
            unit: "Gigabytes",
            adjustable: false,
            ..row("amplify", "L-895E890C", "Build artifact size", 5.0)
        },
        Row {
            unit: "Gigabytes",
            adjustable: false,
            ..row("amplify", "L-EC4C0FC7", "Cache artifact size", 5.0)
        },
        Row {
            unit: "Gigabytes",
            adjustable: false,
            description: Some("The maximum size (in GB) of a manual deploy ZIP file."),
            ..row("amplify", "L-D95E5509", "Manual deploy ZIP file size", 5.0)
        },
        // The request tokens ONE APP serves per second, a row of this catalog this change
        // only described: six figures, and the sentence AWS publishes for the code.
        Row {
            description: Some("The maximum number of request tokens per second for an app."),
            ..row("amplify", "L-CE88B60E", "Request tokens per second", 20_000.0)
        },
    ]
}

/// The sentence AWS publishes for a row of ACM's rate class, for a row of that class.
///
/// ACM publishes two name forms for the class — the operation alone, and the operation
/// with the certificate authority whose ACME endpoint serves it — and words the sentence
/// the same way in each.
fn acm_rate_sentence(quota_name: &str) -> Option<String> {
    let rest = quota_name.strip_prefix("Rate of ")?;
    if let Some(api) = rest.strip_suffix(" API requests") {
        return Some(format!(
            "The maximum number of {api} API requests per second."
        ));
    }
    let (api, qualifier) = rest.split_once(" requests (")?;
    let certificate_authority = qualifier.strip_suffix(')')?;
    Some(format!(
        "The maximum number of {api} requests per second to an ACME endpoint \
         ({certificate_authority})."
    ))
}

/// The sentence AWS Private CA publishes for a row of its rate class.
fn acm_pca_rate_sentence(quota_name: &str) -> Option<String> {
    let api = quota_name
        .strip_prefix("Rate of ")?
        .strip_suffix(" requests")?;
    Some(format!(
        "The maximum number of {api} requests that can be performed in an account in the \
         current Region each second."
    ))
}

/// The sentence AWS Compute Optimizer Automation publishes for a row of its throttle class.
fn aco_automation_rate_sentence(quota_name: &str) -> Option<String> {
    let api = quota_name.strip_prefix("Throttle rate limit for ")?;
    Some(format!(
        "Maximum number of {api} requests you can make per second per account in the current \
         region."
    ))
}

/// The sentence AWS Agent Registry publishes for a row of its rate class.
fn agent_registry_rate_sentence(quota_name: &str) -> Option<String> {
    let api = quota_name.strip_suffix(" requests per second")?;
    Some(format!(
        "The maximum number of {api} API requests per second per account per Region"
    ))
}

/// The per-API rate class of each catalog that publishes one: the service, the sentence
/// a row of its class carries, and how many rows of the class the catalog publishes at
/// least — so a class that stopped being published fails rather than passing vacuously.
#[allow(clippy::type_complexity)]
const RATE_CLASSES: &[(&str, fn(&str) -> Option<String>, usize)] = &[
    ("acm", acm_rate_sentence, 8),
    ("acm-pca", acm_pca_rate_sentence, 14),
    ("aco-automation", aco_automation_rate_sentence, 13),
    ("agent-registry", agent_registry_rate_sentence, 8),
];

/// The facts of `record` this suite compares, in the shape [`expected_facts`] builds.
fn facts(record: &Value, row: &Row) -> Value {
    let mut facts = json!({
        "QuotaName": record["QuotaName"],
        "Unit": record["Unit"],
        "Adjustable": record["Adjustable"],
        "GlobalQuota": record["GlobalQuota"],
        "Period": record.get("Period").cloned().unwrap_or(Value::Null),
        "UsageMetric": record.get("UsageMetric").cloned().unwrap_or(Value::Null),
        "Description": record.get("Description").cloned().unwrap_or(Value::Null),
    });
    if row.value_pinned {
        facts["Value"] = record["Value"].clone();
    }
    facts
}

/// The facts a pinned row expects, in the same shape.
fn expected_facts(row: &Row) -> Value {
    let mut facts = json!({
        "QuotaName": row.quota_name,
        "Unit": row.unit,
        "Adjustable": row.adjustable,
        // Every quota of these catalogs is counted per Region.
        "GlobalQuota": false,
        "Period": row.period.map_or(Value::Null, |(value, unit)| json!({
            "PeriodValue": value,
            "PeriodUnit": unit,
        })),
        "UsageMetric": row
            .metric
            .as_ref()
            .map_or(Value::Null, |metric| metric.published()),
        "Description": row.description.map_or(Value::Null, |text| json!(text)),
    });
    if row.value_pinned {
        facts["Value"] = json!(row.value);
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

/// RULE: a code AWS publishes resolves to a row carrying THAT quota's published facts,
/// through the listing and through the single default read alike.
#[tokio::test]
async fn a_published_code_reports_its_own_quotas_facts() {
    let engine = emulator();
    let region = "us-west-2";
    let caller = client(&engine, region);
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
        assert_eq!(
            single["QuotaArn"],
            json!(format!(
                "arn:aws:servicequotas:{region}::{}/{}",
                row.service_code, row.quota_code
            )),
            "case {case}: an AWS-default quota's ARN names the Region and no account, got \
             {single}"
        );
    }
}

/// RULE (over the whole class, not only the pinned rows): the sentence a service publishes
/// for a per-API rate quota is that class's fixed text around the operation named in the
/// row's own `QuotaName`, and every row of the class is published over the one-second
/// window the rate is measured on.
#[tokio::test]
async fn every_row_of_a_rate_class_carries_its_own_operations_sentence() {
    let engine = emulator();
    let caller = client(&engine, "eu-central-1");
    let catalogs = catalogs(&caller).await;

    for (service_code, sentence, least) in RATE_CLASSES {
        let mut matched = 0_usize;
        for (code, quota) in &catalogs[service_code] {
            let name = quota["QuotaName"]
                .as_str()
                .unwrap_or_else(|| panic!("case {service_code}: a row without a name: {quota}"));
            let Some(expected) = sentence(name) else {
                continue;
            };
            let case = format!("{service_code}/{code}");
            assert_eq!(
                quota["Description"],
                json!(expected),
                "case {case}: a rate row carries its own operation's published sentence, \
                 expected {expected:?}, got {quota}"
            );
            assert_eq!(
                quota["Period"],
                json!({"PeriodValue": 1, "PeriodUnit": "SECOND"}),
                "case {case}: a rate row is published over the window it is measured on, got \
                 {quota}"
            );
            matched += 1;
        }
        assert!(
            matched >= *least,
            "case {service_code}: expected at least {least} rows of the published rate class, \
             got {matched}"
        );
    }
}

/// RULE: within one catalog a `QuotaCode` publishes one quota and a quota is published
/// under one code — so no name of these catalogs answers two codes, which would mean one
/// row describes another's quota.
#[tokio::test]
async fn one_quota_is_published_under_one_code() {
    let engine = emulator();
    let caller = client(&engine, "ap-northeast-1");

    for (service_code, catalog) in catalogs(&caller).await {
        let mut by_name: BTreeMap<String, String> = BTreeMap::new();
        for (code, quota) in &catalog {
            let name = quota["QuotaName"]
                .as_str()
                .unwrap_or_else(|| panic!("case {service_code}: a row without a name: {quota}"))
                .to_string();
            if let Some(first) = by_name.insert(name.clone(), code.clone()) {
                panic!(
                    "case {service_code} {name:?}: one quota is published under one code, got \
                     both {first} and {code}"
                );
            }
        }
    }
}

/// The pinned table spans the classes the rule generalises over, so a row cannot quietly
/// drop out of it.
#[test]
fn the_pinned_table_spans_the_class() {
    let table = rows();
    let services: BTreeSet<&str> = table.iter().map(|row| row.service_code).collect();
    let units: BTreeSet<&str> = table.iter().map(|row| row.unit).collect();

    assert_eq!(
        services.len(),
        SERVICE_CODES.len(),
        "expected a pinned row from each covered catalog, got {services:?}"
    );
    assert!(
        units.len() >= 4
            && table.iter().any(|row| row.adjustable)
            && table.iter().any(|row| !row.adjustable)
            && table.iter().any(|row| row.description.is_some())
            && table.iter().any(|row| row.description.is_none())
            && table.iter().any(|row| row.period == PER_SECOND)
            && table.iter().any(|row| row.period.is_none())
            && table.iter().any(|row| row.metric.is_some())
            && table.iter().any(|row| row.metric.is_none())
            && table.iter().any(|row| row.value <= 1.0)
            && table.iter().any(|row| row.value >= 1_000_000.0),
        "expected the table to span the published row classes, got {} units over {} rows",
        units.len(),
        table.len()
    );
}
