// SPDX-License-Identifier: CC0-1.0

//! The default-quota rows of `aoss`, `application-signals`, `auditmanager`,
//! `autoscaling-plans`, `aws-marketplace`, `aws-mcp` and `chime` whose published facts
//! the recorded listings of those `ServiceCode`s state, over the wire.
//!
//! THE RULE: the row a service publishes under a `QuotaCode` carries THAT quota's own
//! published facts — `QuotaName`, `Value`, `Unit`, `Adjustable`, `GlobalQuota`, `Period`,
//! `UsageMetric` and `Description` — so a `ServiceCode` answers with one row per quota it
//! publishes and every member a source states is served rather than dropped. Where a
//! service words a whole CLASS of quotas with one sentence (a per-API rate, a per-tool
//! rate, a throttle, a burst allowance, a capacity ceiling), every row of the class
//! carries that sentence around its OWN operation, tool or workload, never a sibling's.
//!
//! The rows below span what the rule generalises over rather than one recorded response:
//! seven service codes; plain counts, a size in bytes, rates measured in `None` and in
//! `Count/Second`, and capacity measured in compute units; values from 1 to 10,000;
//! adjustable rows beside fixed ones; rows with a one-second window, rows with a
//! five-minute window and rows with none; call-count and resource-count usage series
//! beside rows AWS publishes no metric for; and sentences in six different published
//! forms beside rows whose text no source states, which publish none.
//!
//! SOURCE for every expectation: the recorded `ListAWSDefaultServiceQuotas` response of
//! each service code, which states which quota a `QuotaCode` publishes and the name,
//! value, unit, adjustability, window, metric and sentence it carries — which is where
//! `src/state/quota_rows/<service>.rs` takes each row from.
//! `smithy_query(query="shape", shape="ServiceQuota")` for the modelled members and for
//! the `Description` length asserted below.
//!
//! The harness (`client`, `emulator`, `default_quotas`) is the one `quota_workflow.rs`
//! owns.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::quota_workflow::{client, default_quotas as defaults, emulator, Client};

/// The modelled maximum length of `ServiceQuota$Description` (`@length 0..350`).
const DESCRIPTION_MAX_LENGTH: usize = 350;

/// One published default-quota row, with the members AWS publishes for it.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    /// The published sentence, where a source available here states its text; `None`
    /// pins nothing, because a wrong assertion would be worse than no assertion.
    description: Option<&'static str>,
    /// `(PeriodValue, PeriodUnit)` of a quota published over a window.
    period: Option<(i32, &'static str)>,
    /// `(MetricName, Service, Resource, Type)` of the `AWS/Usage` series the quota's
    /// usage is published in, for a metered quota.
    metric: Option<(&'static str, &'static str, &'static str, &'static str)>,
}

/// A countable, adjustable, per-Region row with no window and no usage series: the shape
/// most published quotas have, so only the rows that differ say so.
const fn row(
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
        unit: "None",
        adjustable: true,
        description: None,
        period: None,
        metric: None,
    }
}

/// The rows this suite pins: the quota each of these codes publishes.
fn rows() -> Vec<Row> {
    vec![
        // aoss — the two per-collection-group OCU ceilings, one per workload: the class's
        // sentence names the row's OWN workload and the capacity is measured in compute
        // units.
        Row {
            description: Some(
                "The default max search capacity per collection group, in OpenSearch \
                 Compute Units (OCUs).",
            ),
            ..row(
                "aoss",
                "L-1F7A5B5B",
                "Default search MAX Collection Group OCU setting",
                96.0,
            )
        },
        Row {
            description: Some(
                "The default max indexing capacity per collection group, in OpenSearch \
                 Compute Units (OCUs).",
            ),
            ..row(
                "aoss",
                "L-FBAA6E20",
                "Default indexing MAX Collection Group OCU setting",
                96.0,
            )
        },
        // The same service's ACCOUNT-wide indexing ceiling, published as fixed and with a
        // sentence of its own that names the account plane.
        Row {
            adjustable: false,
            description: Some(
                "The default indexing capacity per account, in OpenSearch Compute Units \
                 (OCUs).",
            ),
            ..row("aoss", "L-50FA809B", "Default indexing MAX OCU setting", 10.0)
        },
        // The Region's SAML plane and its policy-count planes: fixed counts, each with the
        // sentence the recorded listing states for it.
        Row {
            adjustable: false,
            description: Some("The maximum number of SAML providers per account per region."),
            ..row("aoss", "L-1D4405ED", "SAML providers per region", 50.0)
        },
        Row {
            adjustable: false,
            description: Some("The maximum number of network policies per account per region."),
            ..row("aoss", "L-92280D4D", "Network policies per region", 500.0)
        },
        Row {
            adjustable: false,
            description: Some("The maximum number of collection groups per account."),
            ..row("aoss", "L-993355FF", "Maximum collection groups", 300.0)
        },
        // The next-generation collection plane: the one row of its class AWS publishes as
        // ADJUSTABLE, with the sentence that names the capacity model, beside the classic
        // row of the same class, which is fixed and names no model.
        Row {
            description: Some("The maximum number of collections per NextGen collection group."),
            ..row(
                "aoss",
                "L-E04A9F70",
                "Collections per Collection Group (NextGen)",
                10_000.0,
            )
        },
        Row {
            adjustable: false,
            description: Some("The maximum number of collections per collection group."),
            ..row(
                "aoss",
                "L-1A85D401",
                "Collections per Collection Group (Classic)",
                1_500.0,
            )
        },
        // A row of the same catalog measured in BYTES rather than counted, so the rule is
        // asserted past the rows this change touched.
        Row {
            unit: "Bytes",
            adjustable: false,
            description: Some("The maximum size of a network policy in bytes."),
            ..row("aoss", "L-877395DB", "Network policy size per policy", 10_240.0)
        },
        // application-signals — the per-API rate class: a one-second window, the
        // operation's own call-count series, and the class sentence around its own
        // operation.
        Row {
            description: Some(
                "The maximum number of ListEntityEvents requests you can make per second \
                 in this Region.",
            ),
            period: Some((1, "SECOND")),
            metric: Some((
                "CallCount",
                "CloudWatch Application Signals",
                "ListEntityEvents",
                "API",
            )),
            ..row(
                "application-signals",
                "L-661F9404",
                "Rate of ListEntityEvents requests",
                10.0,
            )
        },
        Row {
            description: Some(
                "The maximum number of ListAuditFindings requests you can make per second \
                 in this Region.",
            ),
            period: Some((1, "SECOND")),
            metric: Some((
                "CallCount",
                "CloudWatch Application Signals",
                "ListAuditFindings",
                "API",
            )),
            ..row(
                "application-signals",
                "L-D898488F",
                "Rate of ListAuditFindings requests",
                1.0,
            )
        },
        // auditmanager — the plane counted across EVERY assessment of the Region, whose
        // sentence states that Region plane rather than the account-and-Region plane the
        // rest of the service's rows state.
        Row {
            description: Some(
                "The maximum number of accounts in scope across all assessments per region",
            ),
            ..row(
                "auditmanager",
                "L-BEA222D4",
                "Accounts in scope across all assessments",
                250.0,
            )
        },
        // autoscaling-plans — the account's scaling plans, whose sentence states the
        // plane the plans are created on and then says what a scaling plan is.
        Row {
            description: Some(
                "The maximum number of scaling plans that you can create in this account \
                 in the current Region. A scaling plan tells AWS Auto Scaling how to \
                 scale a collection of resources.",
            ),
            ..row("autoscaling-plans", "L-BD401546", "Scaling plans", 100.0)
        },
        // aws-marketplace — the Discovery throttle class: the plane named in brackets
        // before the operation, published as fixed, each row's sentence naming its own
        // operation, at the rate published under its own code.
        Row {
            adjustable: false,
            description: Some(
                "The maximum number of ListPurchaseOptions requests that you can make per \
                 second per account.",
            ),
            ..row(
                "aws-marketplace",
                "L-472C3436",
                "[AWS Marketplace Discovery] ListPurchaseOptions throttle quota",
                5.0,
            )
        },
        Row {
            adjustable: false,
            description: Some(
                "The maximum number of SearchFacets requests that you can make per second \
                 per account.",
            ),
            ..row(
                "aws-marketplace",
                "L-164CB5C5",
                "[AWS Marketplace Discovery] SearchFacets throttle quota",
                10.0,
            )
        },
        Row {
            adjustable: false,
            description: Some(
                "The maximum number of GetOfferSet requests that you can make per second \
                 per account.",
            ),
            ..row(
                "aws-marketplace",
                "L-9ED59CF3",
                "[AWS Marketplace Discovery] GetOfferSet throttle quota",
                5.0,
            )
        },
        // aws-mcp — the account's CONNECTION plane: a fixed resource count, metered by
        // that plane's own `AWS/Usage` series over the window resource counts are
        // published on, with the sentence the recorded listing states for it.
        Row {
            adjustable: false,
            description: Some(
                "The maximum number of concurrent connections per AWS account in the \
                 current region.",
            ),
            period: Some((5, "MINUTE")),
            metric: Some((
                "ResourceCount",
                "AWS MCP",
                "ConcurrentConnection",
                "Resource",
            )),
            ..row(
                "aws-mcp",
                "L-24603EA8",
                "Concurrent connections per account",
                27.0,
            )
        },
        // The same service's SESSION plane, with the sentence the listing states for it.
        Row {
            description: Some(
                "The maximum number of concurrent active sessions per AWS account in the \
                 current region.",
            ),
            period: Some((5, "MINUTE")),
            metric: Some((
                "ResourceCount",
                "AWS MCP",
                "AccountSessionCount",
                "Resource",
            )),
            ..row(
                "aws-mcp",
                "L-E5DA7401",
                "Concurrent sessions per account",
                180.0,
            )
        },
        // The per-TOOL rate class, measured in calls per second, with the class sentence
        // around each row's own tool.
        Row {
            unit: "Count/Second",
            description: Some(
                "The maximum number of requests per second that you can make to the \
                 retrieve_skill tool of the AWS MCP server in this account in the current \
                 region.",
            ),
            ..row(
                "aws-mcp",
                "L-7A518ECF",
                "Rate of retrieve_skill tool requests",
                10.0,
            )
        },
        Row {
            unit: "Count/Second",
            description: Some(
                "The maximum number of requests per second that you can make to the \
                 get_regional_availability tool of the AWS MCP server in this account in \
                 the current region.",
            ),
            ..row(
                "aws-mcp",
                "L-D98B3494",
                "Rate of get_regional_availability tool requests",
                10.0,
            )
        },
        // chime — the meetings plane's BURST class: published under the plane-prefixed
        // name, as fixed, with the class sentence around each row's own operation.
        Row {
            adjustable: false,
            description: Some(
                "The maximum number of additional GetMeeting requests that you can send \
                 in one burst in this account in the current Region.",
            ),
            ..row(
                "chime",
                "L-58F5D62D",
                "Amazon Chime SDK meetings - GetMeeting API burst rate in requests per second",
                20.0,
            )
        },
        Row {
            adjustable: false,
            description: Some(
                "The maximum number of additional DeleteAttendee requests that you can \
                 send in one burst in this account in the current Region.",
            ),
            ..row(
                "chime",
                "L-398B2BD6",
                "Amazon Chime SDK meetings - DeleteAttendee API burst rate in requests \
                 per second",
                20.0,
            )
        },
        // The burst allowance published across the WHOLE management API category rather
        // than per operation: the class sentence around no operation name, because the
        // burst carries additional requests of every management API at once.
        Row {
            adjustable: false,
            description: Some(
                "The maximum number of additional requests that you can send in one burst \
                 in this account in the current Region.",
            ),
            ..row(
                "chime",
                "L-63907FE3",
                "Amazon Chime SDK meetings - All meeting management API burst rate in \
                 requests per second",
                20.0,
            )
        },
        // The management RATE of the same plane, whose sentence states the rate of ALL
        // management requests, beside the voice plane's calls per second.
        Row {
            adjustable: false,
            description: Some(
                "The maximum rate of all meeting management API requests that you can \
                 send in this account in the current Region.",
            ),
            ..row(
                "chime",
                "L-F147F728",
                "Amazon Chime SDK meetings - All meeting management API rate in requests \
                 per second",
                10.0,
            )
        },
        Row {
            description: Some(
                "The maximum calls per second (CPS) allowed on each Voice Connector in \
                 the current AWS Region ",
            ),
            ..row(
                "chime",
                "L-B6F2C623",
                "Amazon Chime SDK SIP trunking and voice - calls per second (CPS)",
                1.0,
            )
        },
    ]
}

/// The service codes these rows belong to, each read once.
async fn catalogs(caller: &Client) -> BTreeMap<&'static str, Vec<Value>> {
    let mut catalogs = BTreeMap::new();
    for row in rows() {
        if !catalogs.contains_key(row.service_code) {
            let listed = defaults(caller, row.service_code).await;
            assert!(
                !listed.is_empty(),
                "case {}: the service publishes a default-quota catalog, got none",
                row.service_code
            );
            catalogs.insert(row.service_code, listed);
        }
    }
    catalogs
}

/// The table spans the classes the rule generalises over, so a row cannot be dropped
/// from it without the suite saying so.
#[test]
fn the_table_spans_the_published_row_classes() {
    let table = rows();
    let services: Vec<&str> = {
        let mut seen: Vec<&str> = table.iter().map(|row| row.service_code).collect();
        seen.sort_unstable();
        seen.dedup();
        seen
    };
    let units: Vec<&str> = {
        let mut seen: Vec<&str> = table.iter().map(|row| row.unit).collect();
        seen.sort_unstable();
        seen.dedup();
        seen
    };

    assert!(
        services.len() >= 7
            && units.len() >= 3
            && table.iter().any(|row| row.adjustable)
            && table.iter().any(|row| !row.adjustable)
            && table.iter().any(|row| row.description.is_some())
            // Every row of these seven services now publishes the sentence its recorded
            // listing states, so no row of the table can carry none; the branch for a row
            // whose text no source states is spanned by the suites whose services still
            // have such a row (`published_rows_apigateway_through_backup.rs` among them).
            && table.iter().any(|row| row.period == Some((1, "SECOND")))
            && table.iter().any(|row| row.period == Some((5, "MINUTE")))
            && table.iter().any(|row| row.period.is_none())
            && table
                .iter()
                .any(|row| matches!(row.metric, Some(("CallCount", ..))))
            && table
                .iter()
                .any(|row| matches!(row.metric, Some(("ResourceCount", ..))))
            && table.iter().any(|row| row.value >= 10_000.0)
            && table.iter().any(|row| row.value <= 1.0),
        "case table: expected the table to span the row classes, got {} services and {} units \
         over {} rows",
        services.len(),
        units.len(),
        table.len()
    );
}

/// RULE: the row served under a code carries that quota's own published facts — the
/// `Description` included — identically through the single read and through the listing.
#[tokio::test]
async fn a_code_is_served_with_the_facts_aws_publishes_under_it() {
    let engine = emulator();
    let region = "us-west-2";
    let caller = client(&engine, region);
    let catalogs = catalogs(&caller).await;

    for row in rows() {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let quota = caller
            .ok(
                "GetAWSDefaultServiceQuota",
                json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code}),
            )
            .await["Quota"]
            .clone();

        assert_eq!(
            (
                quota["ServiceCode"].as_str(),
                quota["QuotaCode"].as_str(),
                quota["QuotaName"].as_str(),
                quota["Value"].as_f64(),
                quota["Unit"].as_str(),
                quota["Adjustable"].as_bool(),
                quota["GlobalQuota"].as_bool(),
            ),
            (
                Some(row.service_code),
                Some(row.quota_code),
                Some(row.quota_name),
                Some(row.value),
                Some(row.unit),
                Some(row.adjustable),
                Some(false),
            ),
            "case {case}: expected the facts published under this code, got {quota}"
        );
        assert_eq!(
            quota["QuotaArn"],
            json!(format!(
                "arn:aws:servicequotas:{region}::{}/{}",
                row.service_code, row.quota_code
            )),
            "case {case}: a default quota's ARN names the Region and no account, got {quota}"
        );
        match row.description {
            Some(description) => assert_eq!(
                quota["Description"],
                json!(description),
                "case {case}: a description is the quota's own published text, serialized on \
                 the row, got {quota}"
            ),
            None => assert!(
                quota.get("Description").is_none_or(Value::is_null),
                "case {case}: a row whose published text no source states carries none, got \
                 {quota}"
            ),
        }
        match row.period {
            Some((value, unit)) => assert_eq!(
                quota["Period"],
                json!({"PeriodValue": value, "PeriodUnit": unit}),
                "case {case}: expected the window AWS publishes the quota over, got {quota}"
            ),
            None => assert!(
                quota.get("Period").is_none_or(Value::is_null),
                "case {case}: a quota AWS publishes no window for reports none, got {quota}"
            ),
        }
        match row.metric {
            Some((metric_name, service, resource, usage_type)) => assert_eq!(
                (
                    quota["UsageMetric"]["MetricNamespace"].as_str(),
                    quota["UsageMetric"]["MetricName"].as_str(),
                    quota["UsageMetric"]["MetricDimensions"]["Service"].as_str(),
                    quota["UsageMetric"]["MetricDimensions"]["Resource"].as_str(),
                    quota["UsageMetric"]["MetricDimensions"]["Type"].as_str(),
                ),
                (
                    Some("AWS/Usage"),
                    Some(metric_name),
                    Some(service),
                    Some(resource),
                    Some(usage_type),
                ),
                "case {case}: expected the series the quota's usage is published in, got {quota}"
            ),
            None => assert!(
                quota.get("UsageMetric").is_none_or(Value::is_null),
                "case {case}: a quota CloudWatch publishes no usage for reports no metric, got \
                 {quota}"
            ),
        }

        // The listing carries exactly the record the single read returned.
        let listed = &catalogs[row.service_code];
        assert!(
            listed.contains(&quota),
            "case {case}: the listing must carry the record the single read returned, got \
             {listed:?}"
        );
    }
}

/// The sentence class of a service: every row whose `QuotaName` matches `name_holds`
/// carries the sentence `sentence_of` builds from the subject the name names.
struct SentenceClass {
    service_code: &'static str,
    /// What the class's rows are called, in a word a case message can name.
    class: &'static str,
    /// Whether a row of the service belongs to the class, read from its `QuotaName`.
    name_holds: fn(&str) -> Option<String>,
    /// The sentence the class publishes for the subject its name named.
    sentence_of: fn(&str) -> String,
}

/// The sentence classes these services publish, each read over EVERY row of its service
/// rather than over the rows the issue cited.
///
/// SOURCE: the recorded listing of each code, whose rows of one class carry one sentence
/// around the operation, tool or workload each row's own name names.
fn sentence_classes() -> Vec<SentenceClass> {
    vec![
        // `Rate of <Api> requests` — the per-API rate of CloudWatch Application Signals.
        SentenceClass {
            service_code: "application-signals",
            class: "per-API rate",
            name_holds: |name| {
                name.strip_prefix("Rate of ")
                    .and_then(|rest| rest.strip_suffix(" requests"))
                    .map(str::to_string)
            },
            sentence_of: |api| {
                format!("The maximum number of {api} requests you can make per second in this Region.")
            },
        },
        // `Rate of <tool> tool requests` — the per-tool rate of AWS MCP.
        SentenceClass {
            service_code: "aws-mcp",
            class: "per-tool rate",
            name_holds: |name| {
                name.strip_prefix("Rate of ")
                    .and_then(|rest| rest.strip_suffix(" tool requests"))
                    .map(str::to_string)
            },
            sentence_of: |tool| {
                format!(
                    "The maximum number of requests per second that you can make to the {tool} \
                     tool of the AWS MCP server in this account in the current region."
                )
            },
        },
        // `[AWS Marketplace Discovery] <Api> throttle quota` — the Discovery throttles.
        SentenceClass {
            service_code: "aws-marketplace",
            class: "Discovery throttle",
            name_holds: |name| {
                name.strip_prefix("[AWS Marketplace Discovery] ")
                    .and_then(|rest| rest.strip_suffix(" throttle quota"))
                    .map(str::to_string)
            },
            sentence_of: |api| {
                format!(
                    "The maximum number of {api} requests that you can make per second per \
                     account."
                )
            },
        },
        // `Amazon Chime SDK meetings - <Api> API burst rate in requests per second` — the
        // per-operation burst allowances of the meetings plane. The allowance published
        // across the whole API category names no one operation, so it is not of the class.
        SentenceClass {
            service_code: "chime",
            class: "meetings burst allowance",
            name_holds: |name| {
                name.strip_prefix("Amazon Chime SDK meetings - ")
                    .and_then(|rest| rest.strip_suffix(" API burst rate in requests per second"))
                    .filter(|api| !api.contains(' '))
                    .map(str::to_string)
            },
            sentence_of: |api| {
                format!(
                    "The maximum number of additional {api} requests that you can send in one \
                     burst in this account in the current Region."
                )
            },
        },
        // `Default <workload> MAX Collection Group OCU setting` — the per-collection-group
        // capacity ceilings of OpenSearch Serverless.
        SentenceClass {
            service_code: "aoss",
            class: "collection-group OCU ceiling",
            name_holds: |name| {
                name.strip_prefix("Default ")
                    .and_then(|rest| rest.strip_suffix(" MAX Collection Group OCU setting"))
                    .map(str::to_string)
            },
            sentence_of: |workload| {
                format!(
                    "The default max {workload} capacity per collection group, in OpenSearch \
                     Compute Units (OCUs)."
                )
            },
        },
    ]
}

/// RULE: a service that words a CLASS of quotas with one sentence publishes that sentence
/// on every row of the class, around the subject that row's own name names — so no row of
/// the class is served undescribed and none carries a sibling's subject.
#[tokio::test]
async fn a_class_sentence_is_published_on_every_row_of_its_class() {
    let engine = emulator();
    let caller = client(&engine, "eu-west-1");

    for class in sentence_classes() {
        let listed = defaults(&caller, class.service_code).await;
        let mut members = 0_usize;
        for quota in &listed {
            let name = quota["QuotaName"].as_str().unwrap_or_default();
            let Some(subject) = (class.name_holds)(name) else {
                continue;
            };
            members += 1;
            let case = format!(
                "{}/{} ({})",
                class.service_code,
                quota["QuotaCode"].as_str().unwrap_or_default(),
                class.class
            );
            assert_eq!(
                quota["Description"],
                json!((class.sentence_of)(&subject)),
                "case {case}: every row of this class carries the class sentence around its \
                 own subject {subject:?}, got {quota}"
            );
        }
        assert!(
            members >= 2,
            "case {} ({}): expected the service to publish the class, got {members} rows of it \
             in {listed:?}",
            class.service_code,
            class.class
        );
    }
}

/// RULE: a `Description` is the sentence the service publishes for ONE of its quotas —
/// serialized on the row, within the modelled length, and carried by no second row of the
/// same catalog (a sentence appearing twice would mean one row describes the other's
/// quota).
#[tokio::test]
async fn a_published_description_belongs_to_one_row_of_its_catalog() {
    let engine = emulator();
    let caller = client(&engine, "ap-south-1");

    let mut described = 0_usize;
    for (service_code, listed) in catalogs(&caller).await {
        let mut by_description: BTreeMap<String, String> = BTreeMap::new();
        for quota in &listed {
            let code = quota["QuotaCode"]
                .as_str()
                .unwrap_or_else(|| panic!("case {service_code}: a row without a code: {quota}"))
                .to_string();
            let case = format!("{service_code}/{code}");
            let Some(description) = quota["Description"].as_str() else {
                continue;
            };
            assert!(
                (1..=DESCRIPTION_MAX_LENGTH).contains(&description.chars().count()),
                "case {case}: a published sentence sits within the modelled length, got \
                 {description:?}"
            );
            if let Some(first) = by_description.insert(description.to_string(), code.clone()) {
                panic!(
                    "case {case}: a published description belongs to one quota, got \
                     {description:?} under {code} and under {first}"
                );
            }
            described += 1;
        }
    }

    // The described rows of these catalogs, so a change that drops the member again
    // fails here rather than passing a vacuous walk.
    assert!(
        described >= rows().iter().filter(|row| row.description.is_some()).count(),
        "case catalog: expected every described row of these catalogs to carry its sentence, \
         got {described}"
    );
}

/// RULE: `Adjustable` is backed by the write path — a quota published as fixed refuses an
/// increase request, an adjustable one takes it, at a value above the one in force.
#[tokio::test]
async fn adjustability_decides_whether_an_increase_is_accepted() {
    let engine = emulator();
    let caller = client(&engine, "ap-northeast-1");

    for row in rows() {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let desired = row.value * 2.0;
        let body = json!({
            "ServiceCode": row.service_code,
            "QuotaCode": row.quota_code,
            "DesiredValue": desired,
        });

        if row.adjustable {
            let accepted = caller.ok("RequestServiceQuotaIncrease", body).await;
            let requested = &accepted["RequestedQuota"];
            assert_eq!(
                (
                    requested["QuotaCode"].as_str(),
                    requested["DesiredValue"].as_f64(),
                ),
                (Some(row.quota_code), Some(desired)),
                "case {case}: an adjustable quota takes the increase it published room for, got \
                 {accepted}"
            );
            continue;
        }

        let (status, error) = caller.refused("RequestServiceQuotaIncrease", body).await;
        assert_eq!(
            (status, error.as_str()),
            (400, "IllegalArgumentException"),
            "case {case}: a quota AWS publishes as not adjustable refuses an increase"
        );
    }
}
