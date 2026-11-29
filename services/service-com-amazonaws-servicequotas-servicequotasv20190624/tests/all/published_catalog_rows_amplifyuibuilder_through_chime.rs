// SPDX-License-Identifier: CC0-1.0

//! The rows the default-quota catalog publishes for the ten service codes from
//! `amplifyuibuilder` through `chime`, over the wire.
//!
//! THE RULE: for a `ServiceCode`, `$.Quotas` carries ONE row per `QuotaCode` the service
//! publishes for that code, and each row carries that quota's OWN published `QuotaName`,
//! `Value`, `Unit`, `Adjustable`, `GlobalQuota`, `Period`, `UsageMetric` and
//! `Description` — never a neighbour's, never a paraphrase of the name, never the
//! adjustable shape most rows have where the quota's own flag is published, and never a
//! member left off a row that publishes one. The row SHAPE is all the model fixes
//! (`ServiceQuota`: `QuotaCode`, `QuotaName`, `Value` `@range` 0..10000000000,
//! `Adjustable` boolean default false, `UsageMetric` -> `MetricInfo`, `Period` ->
//! `QuotaPeriod`, `Description` `@length` 0..350); the per-code CONTENT is AWS's
//! published Service Quotas data for the code, which is where `src/state/quota_rows/`
//! takes every row from.
//!
//! The table spans what the rule generalises over rather than one recorded row: ten
//! `ServiceCode` values; `Unit` `Kilobytes`, `Bytes`, `Count/Second` and the unitless
//! `None`; values from 5 to 10240; rows published both ways round on `Adjustable`; rows
//! with a published sentence and rows with none; rate rows that carry a one-second window
//! and the `AWS/Usage` call count of the API they throttle; a count metered by an
//! `AWS/Usage` resource count over a five-minute window; names in prose, in bracketed-plane
//! form and in the SDK-feature-prefixed form Amazon Chime publishes.
//!
//! Two invariants are asserted over each service's WHOLE published set rather than over
//! the table: a sentence names ONE quota of a service (the same sentence on two rows is
//! what a description bound to the wrong code looks like), and `Adjustable` is BACKED — a
//! row published as fixed refuses `RequestServiceQuotaIncrease` and an adjustable one
//! takes it.
//!
//! The harness (`client`, `emulator`, `default_quotas`) is the one `quota_workflow.rs`
//! owns, and the minted-code shape is `catalog_identity.rs`'s.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::catalog_identity::is_aws_minted_shape;
use crate::quota_workflow::{client, default_quotas, emulator};

/// One published default-quota row, with the members AWS publishes for it.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    /// The published sentence, where the evidence states its text; `None` pins that the
    /// row publishes none, because a wrong assertion would be worse than no assertion.
    description: Option<&'static str>,
    /// `(PeriodValue, PeriodUnit)` for a quota AWS publishes over a window.
    period: Option<(i32, &'static str)>,
    /// `(MetricName, Service, Resource, Type, MetricStatisticRecommendation)` of the
    /// `AWS/Usage` series the quota's usage is published in, for a metered quota. The
    /// `Class` dimension is `None` for every series of this namespace, so it is asserted
    /// without a column of its own.
    metric: Option<(
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
    )>,
}

/// The rows this suite pins.
///
/// SOURCE: AWS's published Service Quotas data for each `ServiceCode` (what `aws
/// service-quotas list-aws-default-service-quotas --service-code <code>` reports) and the
/// recorded listing of that code for which `QuotaCode` names which quota — the same source
/// `src/state/quota_rows/` carries.
fn rows() -> Vec<Row> {
    vec![
        // Amplify UI Builder publishes a SIZE plane and a per-app COUNT plane for each
        // kind of document it stores, every one of them fixed, each with the sentence of
        // its own class naming its own kind of document.
        Row {
            service_code: "amplifyuibuilder",
            quota_code: "L-A25B72F2",
            quota_name: "Form size",
            value: 350.0,
            unit: "Kilobytes",
            adjustable: false,
            description: Some("The maximum size (in KB) of the form."),
            period: None,
            metric: None,
        },
        Row {
            service_code: "amplifyuibuilder",
            quota_code: "L-4FE3AB63",
            quota_name: "Component size",
            value: 350.0,
            unit: "Kilobytes",
            adjustable: false,
            description: Some("The maximum size (in KB) of the component."),
            period: None,
            metric: None,
        },
        Row {
            service_code: "amplifyuibuilder",
            quota_code: "L-CA57203B",
            quota_name: "View size",
            value: 350.0,
            unit: "Kilobytes",
            adjustable: false,
            description: Some("The maximum size (in KB) of the view."),
            period: None,
            metric: None,
        },
        Row {
            service_code: "amplifyuibuilder",
            quota_code: "L-429DD3BA",
            quota_name: "Themes per app",
            value: 1_000.0,
            unit: "None",
            adjustable: false,
            description: Some(
                "The maximum number of themes that you can create per Amplify app in the \
                 current Region.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "amplifyuibuilder",
            quota_code: "L-F527F6EB",
            quota_name: "Forms per app",
            value: 1_000.0,
            unit: "None",
            adjustable: false,
            description: Some(
                "The maximum number of forms that you can create per Amplify app in the \
                 current Region.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "amplifyuibuilder",
            quota_code: "L-E5E3CF14",
            quota_name: "Components per app",
            value: 1_000.0,
            unit: "None",
            adjustable: false,
            description: Some(
                "The maximum number of components that you can create per Amplify app in \
                 the current Region.",
            ),
            period: None,
            metric: None,
        },
        // OpenSearch Serverless: the Region's SAML plane, published as fixed, and the
        // next-generation capacity model's collection plane, published as adjustable,
        // each with the sentence that names the plane it counts, beside the third
        // policy-document size of the byte-measured class.
        Row {
            service_code: "aoss",
            quota_code: "L-1D4405ED",
            quota_name: "SAML providers per region",
            value: 50.0,
            unit: "None",
            adjustable: false,
            description: Some(
                "The maximum number of SAML providers per account per region.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "aoss",
            quota_code: "L-81F90FD2",
            quota_name: "Data access policy size per policy",
            value: 10_240.0,
            unit: "Bytes",
            adjustable: false,
            description: Some("The maximum size of a data access policy in bytes."),
            period: None,
            metric: None,
        },
        Row {
            service_code: "aoss",
            quota_code: "L-E04A9F70",
            quota_name: "Collections per Collection Group (NextGen)",
            value: 10_000.0,
            unit: "None",
            adjustable: true,
            description: Some(
                "The maximum number of collections per NextGen collection group.",
            ),
            period: None,
            metric: None,
        },
        // CloudWatch Application Signals' per-API rate class: a one-second window and the
        // `AWS/Usage` call count of the operation the row throttles.
        Row {
            service_code: "application-signals",
            quota_code: "L-A3B40D72",
            quota_name: "Rate of ListServiceDependencies requests",
            value: 10.0,
            unit: "None",
            adjustable: true,
            description: Some(
                "The maximum number of ListServiceDependencies requests you can make per \
                 second in this Region.",
            ),
            period: Some((1, "SECOND")),
            metric: Some((
                "CallCount",
                "CloudWatch Application Signals",
                "ListServiceDependencies",
                "API",
                "Sum",
            )),
        },
        Row {
            service_code: "application-signals",
            quota_code: "L-A7EC90F1",
            quota_name: "Rate of GetService requests",
            value: 10.0,
            unit: "None",
            adjustable: true,
            description: Some(
                "The maximum number of GetService requests you can make per second in \
                 this Region.",
            ),
            period: Some((1, "SECOND")),
            metric: Some((
                "CallCount",
                "CloudWatch Application Signals",
                "GetService",
                "API",
                "Sum",
            )),
        },
        // App Studio's application planes, counted per INSTANCE rather than per account,
        // each with the sentence that states which applications it counts.
        Row {
            service_code: "appstudio",
            quota_code: "L-B07DC829",
            quota_name: "Applications",
            value: 20.0,
            unit: "None",
            adjustable: false,
            description: Some(
                "The maximum number of applications (published or otherwise) per instance \
                 in the current Region.",
            ),
            period: None,
            metric: None,
        },
        // Audit Manager's account-and-Region planes: the running-assessment plane, and the
        // custom-control plane whose sentence words the class.
        Row {
            service_code: "auditmanager",
            quota_code: "L-92B50F18",
            quota_name: "Running assessments",
            value: 100.0,
            unit: "None",
            adjustable: true,
            description: Some("The maximum number of running assessments per account per region"),
            period: None,
            metric: None,
        },
        Row {
            service_code: "auditmanager",
            quota_code: "L-0255B75F",
            quota_name: "Custom controls",
            value: 500.0,
            unit: "None",
            adjustable: true,
            description: Some("The maximum number of custom controls per account per region"),
            period: None,
            metric: None,
        },
        // Auto Scaling Plans publishes the nested planes of a plan as FIXED and the plan
        // count itself as adjustable, so one service's rows differ in the flag.
        Row {
            service_code: "autoscaling-plans",
            quota_code: "L-6538FA5E",
            quota_name: "Target tracking configurations per scaling instruction",
            value: 10.0,
            unit: "None",
            adjustable: false,
            description: Some(
                "The maximum number of target tracking configurations per scaling \
                 instruction.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "autoscaling-plans",
            quota_code: "L-BD401546",
            quota_name: "Scaling plans",
            value: 100.0,
            unit: "None",
            adjustable: true,
            description: Some(
                "The maximum number of scaling plans that you can create in this account \
                 in the current Region. A scaling plan tells AWS Auto Scaling how to \
                 scale a collection of resources.",
            ),
            period: None,
            metric: None,
        },
        // The AWS Marketplace Discovery throttle class: the plane named in brackets before
        // the operation, published as fixed, each row's sentence naming its own operation.
        Row {
            service_code: "aws-marketplace",
            quota_code: "L-04FCBB30",
            quota_name: "[AWS Marketplace Discovery] GetOfferTerms throttle quota",
            value: 5.0,
            unit: "None",
            adjustable: false,
            description: Some(
                "The maximum number of GetOfferTerms requests that you can make per second \
                 per account.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "aws-marketplace",
            quota_code: "L-5706DECE",
            quota_name: "[AWS Marketplace Discovery] GetListing throttle quota",
            value: 5.0,
            unit: "None",
            adjustable: false,
            description: Some(
                "The maximum number of GetListing requests that you can make per second per \
                 account.",
            ),
            period: None,
            metric: None,
        },
        // AWS MCP's per-tool rates, measured in calls per second, beside the session count
        // metered by the `AWS/Usage` resource count of the account's sessions.
        Row {
            service_code: "aws-mcp",
            quota_code: "L-24E93970",
            quota_name: "Rate of call_aws tool requests",
            value: 10.0,
            unit: "Count/Second",
            adjustable: true,
            description: Some(
                "The maximum number of requests per second that you can make to the \
                 call_aws tool of the AWS MCP server in this account in the current \
                 region.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "aws-mcp",
            quota_code: "L-A2044E93",
            quota_name: "Rate of search_documentation tool requests",
            value: 10.0,
            unit: "Count/Second",
            adjustable: true,
            description: Some(
                "The maximum number of requests per second that you can make to the \
                 search_documentation tool of the AWS MCP server in this account in the \
                 current region.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "aws-mcp",
            quota_code: "L-D98B3494",
            quota_name: "Rate of get_regional_availability tool requests",
            value: 10.0,
            unit: "Count/Second",
            adjustable: true,
            description: Some(
                "The maximum number of requests per second that you can make to the \
                 get_regional_availability tool of the AWS MCP server in this account in \
                 the current region.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "aws-mcp",
            quota_code: "L-E5DA7401",
            quota_name: "Concurrent sessions per account",
            value: 180.0,
            unit: "None",
            adjustable: true,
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
                "Maximum",
            )),
        },
        // B2B Data Interchange's resource planes, each worded as the maximum number of the
        // resource its own name names.
        Row {
            service_code: "b2bi",
            quota_code: "L-E15C983E",
            quota_name: "Transformers",
            value: 500.0,
            unit: "None",
            adjustable: true,
            description: Some("Maximum number of Transformers."),
            period: None,
            metric: None,
        },
        Row {
            service_code: "b2bi",
            quota_code: "L-05F6A9EF",
            quota_name: "Profiles",
            value: 5.0,
            unit: "None",
            adjustable: true,
            description: Some("Maximum number of Profiles."),
            period: None,
            metric: None,
        },
        // Amazon Chime's meetings plane: the burst allowances carry the plane-prefixed
        // name the service publishes, not the operation's name alone, and are published as
        // fixed.
        Row {
            service_code: "chime",
            quota_code: "L-FE9F896D",
            quota_name: "Amazon Chime SDK meetings - CreateMeeting API burst rate in \
                         requests per second",
            value: 20.0,
            unit: "None",
            adjustable: false,
            description: Some(
                "The maximum number of additional CreateMeeting requests that you can \
                 send in one burst in this account in the current Region.",
            ),
            period: None,
            metric: None,
        },
        Row {
            service_code: "chime",
            quota_code: "L-398B2BD6",
            quota_name: "Amazon Chime SDK meetings - DeleteAttendee API burst rate in \
                         requests per second",
            value: 20.0,
            unit: "None",
            adjustable: false,
            description: Some(
                "The maximum number of additional DeleteAttendee requests that you can \
                 send in one burst in this account in the current Region.",
            ),
            period: None,
            metric: None,
        },
    ]
}

/// The ten service codes whose published sets the invariants below sweep.
const SERVICE_CODES: &[&str] = &[
    "amplifyuibuilder",
    "aoss",
    "application-signals",
    "appstudio",
    "auditmanager",
    "autoscaling-plans",
    "aws-marketplace",
    "aws-mcp",
    "b2bi",
    "chime",
];

/// RULE: a published row carries the quota's own published members, reported identically
/// by the single default read and by the listing.
#[tokio::test]
async fn a_published_row_carries_every_member_aws_publishes_under_its_code() {
    let engine = emulator();
    let region = "eu-west-2";
    let caller = client(&engine, region);

    for row in rows() {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let pair = json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code});
        let quota = caller.ok("GetAWSDefaultServiceQuota", pair.clone()).await["Quota"].clone();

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
            "case {case}: expected the facts AWS publishes under this code, got {quota}"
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
            Some(sentence) => assert_eq!(
                quota["Description"].as_str(),
                Some(sentence),
                "case {case}: a description is the quota's own published text, got {quota}"
            ),
            None => assert_eq!(
                quota["Description"],
                Value::Null,
                "case {case}: a row whose published text is not citable carries none, got {quota}"
            ),
        }
        match row.period {
            Some((value, unit)) => assert_eq!(
                quota["Period"],
                json!({"PeriodValue": value, "PeriodUnit": unit}),
                "case {case}: expected the window AWS publishes the quota over, got {quota}"
            ),
            None => assert_eq!(
                quota["Period"],
                Value::Null,
                "case {case}: a quota AWS publishes no window for reports none, got {quota}"
            ),
        }
        match row.metric {
            Some((metric_name, service, resource, usage_type, statistic)) => assert_eq!(
                (
                    quota["UsageMetric"]["MetricNamespace"].as_str(),
                    quota["UsageMetric"]["MetricName"].as_str(),
                    quota["UsageMetric"]["MetricDimensions"]["Service"].as_str(),
                    quota["UsageMetric"]["MetricDimensions"]["Resource"].as_str(),
                    quota["UsageMetric"]["MetricDimensions"]["Type"].as_str(),
                    quota["UsageMetric"]["MetricDimensions"]["Class"].as_str(),
                    quota["UsageMetric"]["MetricStatisticRecommendation"].as_str(),
                ),
                (
                    Some("AWS/Usage"),
                    Some(metric_name),
                    Some(service),
                    Some(resource),
                    Some(usage_type),
                    Some("None"),
                    Some(statistic),
                ),
                "case {case}: expected the series the quota's usage is published in, got {quota}"
            ),
            None => assert_eq!(
                quota["UsageMetric"],
                Value::Null,
                "case {case}: a quota whose usage series this catalog cannot cite reports no \
                 metric, got {quota}"
            ),
        }

        // The listing carries exactly the record the single read returned, so the row a
        // client enumerates and the row it resolves are one quota.
        let listed = default_quotas(&caller, row.service_code).await;
        assert!(
            listed.contains(&quota),
            "case {case}: the listing must carry the record the single read returned, got \
             {listed:?}"
        );
    }
}

/// RULE, as an invariant over each service's WHOLE published set: every row sits under a
/// code AWS mints, and a published sentence names ONE quota of the service — the same
/// sentence on two rows is what a description bound to the wrong code looks like.
#[tokio::test]
async fn a_sentence_names_one_quota_and_every_row_sits_under_a_minted_code() {
    let engine = emulator();
    let caller = client(&engine, "us-east-1");

    for service_code in SERVICE_CODES {
        let listed = default_quotas(&caller, service_code).await;
        assert!(
            !listed.is_empty(),
            "case {service_code}: expected the service's published catalog, got no rows"
        );

        let mut sentences: BTreeMap<String, String> = BTreeMap::new();
        let mut codes: BTreeMap<String, usize> = BTreeMap::new();
        for quota in &listed {
            let code = quota["QuotaCode"].as_str().unwrap_or_default().to_string();
            let case = format!("{service_code}/{code}");
            assert!(
                is_aws_minted_shape(&code),
                "case {case}: every row of this service is published under the code AWS mints \
                 for the quota, got {quota}"
            );
            *codes.entry(code.clone()).or_default() += 1;
            assert_eq!(
                codes[&code], 1,
                "case {case}: a service publishes ONE row per quota code, got {listed:?}"
            );
            if let Some(sentence) = quota["Description"].as_str() {
                if let Some(other) = sentences.insert(sentence.to_string(), code.clone()) {
                    panic!(
                        "case {case}: a sentence names ONE quota, but {other} publishes it too: \
                         {sentence:?}"
                    );
                }
            }
        }
    }
}

/// RULE: `Adjustable` is backed — a row published as fixed refuses an increase request
/// and an adjustable one takes it, so the flag a client reads decides what it may ask
/// for.
#[tokio::test]
async fn the_published_adjustability_decides_whether_an_increase_is_accepted() {
    let engine = emulator();
    let caller = client(&engine, "ap-south-1");

    for row in rows() {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        // Above the value in force, so the only thing left to refuse the request for is
        // the quota's adjustability.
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
