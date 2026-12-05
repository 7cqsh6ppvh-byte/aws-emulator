// SPDX-License-Identifier: CC0-1.0

//! The WHOLE published default-quota set of a service code, over the wire: the rows the
//! catalog publishes for `airflow-serverless`, `AWSCloudMap`, `bedrock-websearch`,
//! `cloudwatchpredictions`, `codecatalyst`, `connect-campaigns` and `databrew`.
//!
//! THE RULE: for a `ServiceCode`, `ListAWSDefaultServiceQuotas` reports one row per quota
//! AWS publishes for that service — every `QuotaCode` AWS mints for it, none left out —
//! and each row carries every member AWS publishes under that code: the quota name as AWS
//! words it, its default value, its unit, whether it is adjustable, whether it is counted
//! account-wide, and the window and usage series AWS meters it over where it publishes
//! them. A member the catalog cannot cite is published as absent rather than filled in
//! from the shape most rows have, and the same record answers the single reads, so a
//! client that enumerates a service and one that resolves a code read one quota.
//!
//! The table spans the class rather than one recorded row: seven `ServiceCode` values,
//! three of which published NO row at all before and four of which published part of
//! their set; units `Count/Second` and the unitless `None`; values from 5 to 2000; rows
//! published both ways round on `Adjustable`; one metered row that publishes a `Period`
//! and a `UsageMetric` beside rows that publish neither; a row with a published sentence
//! beside rows that publish none; and planes counted per account, per instance, per
//! dataset and per team, so a row's limit cannot be read off a neighbour's.
//! `databrew/L-955A1FA6` and `databrew/L-131D2768` are the two RULESET planes of one
//! service, which is where one limit standing in for another would show.
//!
//! SOURCE for every expectation: the recorded `ListAWSDefaultServiceQuotas` response of
//! each of these service codes — AWS's published default-quota data for the code (what
//! `aws service-quotas list-aws-default-service-quotas --service-code <code>` reports),
//! the same source `src/state/quota_rows/` carries — and, for each `ServiceName`, the
//! display name `ListServices` reports for the code.
//!
//! The harness (`client`, `emulator`, `default_quotas`, `service_inventory`, `walk_pages`)
//! is the one `quota_workflow.rs` owns, and the minted-code shape is
//! `catalog_identity.rs`'s.

use serde_json::{json, Value};

use crate::catalog_identity::is_aws_minted_shape;
use crate::quota_workflow::{
    client, default_quotas, emulator, service_inventory, walk_pages, Client,
};

/// The longest published sentence the model allows: `ServiceQuota$Description` targets
/// `QuotaDescription`, `@length(min: 0, max: 350)` (`smithy_query` query="shape"
/// shape="QuotaDescription").
const DESCRIPTION_MAX: usize = 350;

/// One published row: the quota as AWS publishes it under its own code.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    /// The sentence AWS publishes for the quota, or `None` where no source states one: a
    /// row whose published sentence is not citable carries no description at all.
    description: Option<&'static str>,
    /// `(PeriodValue, PeriodUnit)` where AWS publishes a window for the quota.
    period: Option<(i64, &'static str)>,
    /// `(MetricName, Service dimension, Resource dimension)` where AWS publishes a usage
    /// series for the quota.
    metric: Option<(&'static str, &'static str, &'static str)>,
}

/// A row published with neither a window nor a usage series.
const fn row(
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    description: Option<&'static str>,
) -> Row {
    Row {
        service_code,
        quota_code,
        quota_name,
        value,
        unit,
        adjustable,
        description,
        period: None,
        metric: None,
    }
}

/// The table this suite pins.
const ROWS: &[Row] = &[
    // The WORKFLOW plane of a serverless Airflow account, the last code of that
    // service's published set: a plain count, published with the sentence this service
    // words its planes with.
    row(
        "airflow-serverless",
        "L-D905802C",
        "Maximum workflows per account",
        100.0,
        "None",
        true,
        Some("Maximum number of workflows that can be created per account"),
    ),
    // Cloud Map's instance planes: counted per NAMESPACE here and per SERVICE under its
    // own code, so the larger namespace limit is not what a per-service lookup reads —
    // and AWS publishes the per-service plane as FIXED while the namespace plane is
    // adjustable, which is the flag a client reads to offer an increase.
    row(
        "AWSCloudMap",
        "L-D95E8A57",
        "Instances per namespace",
        2_000.0,
        "None",
        true,
        Some(
            "The maximum number of service instances that you can register using the same \
             namespace.",
        ),
    ),
    row(
        "AWSCloudMap",
        "L-2DA90E5C",
        "Instances per service",
        1_000.0,
        "None",
        false,
        Some(
            "The maximum number of instances that you can register in a Region using the same \
             service.",
        ),
    ),
    // The web FETCH tool's query rate, the second row of a code whose catalog carried
    // one: measured in queries per second rather than counted, with the sentence that
    // names its own tool.
    row(
        "bedrock-websearch",
        "L-C4E07D49",
        "Rate of Bedrock Web Fetch Tool queries",
        10.0,
        "Count/Second",
        true,
        Some(
            "The maximum number of Bedrock Web Fetch Tool queries per second in this account \
             in the current region.",
        ),
    ),
    // The ONE metered row of this table, and the whole published set of a code that
    // published nothing: a count of resources in use, so it carries the window those
    // counts are published over and the `AWS/Usage` series they are read from, dimensions
    // and all.
    Row {
        service_code: "cloudwatchpredictions",
        quota_code: "L-58896C49",
        quota_name: "CloudWatch Anomaly Detection models",
        value: 500.0,
        unit: "None",
        adjustable: true,
        description: Some(
            "The maximum number of CloudWatch Anomaly Detection models allowed per AWS \
             account.",
        ),
        period: Some((5, "MINUTE")),
        metric: Some(("ResourceCount", "CloudWatch", "AnomalyDetector")),
    },
    // A CodeCatalyst plane published as FIXED, where most rows of this table are
    // adjustable: the flag is the quota's own published fact. The sentence of neither is
    // stated, so neither publishes one.
    row(
        "codecatalyst",
        "L-FBB0CB2B",
        "Number of package repositories",
        1_000.0,
        "None",
        false,
        None,
    ),
    row(
        "codecatalyst",
        "L-1EE0DDBE",
        "Number of SSO groups in a team",
        5.0,
        "None",
        false,
        None,
    ),
    // The two campaign planes of ONE Amazon Connect instance, each with its own limit and
    // its own sentence, which this service publishes without a closing period.
    row(
        "connect-campaigns",
        "L-31C1321D",
        "Total campaigns per instance",
        500.0,
        "None",
        true,
        Some(
            "The maximum total number of campaigns that an AWS account can configure per \
             Connect instance",
        ),
    ),
    row(
        "connect-campaigns",
        "L-7F7B4C39",
        "Active campaigns per instance",
        50.0,
        "None",
        true,
        Some(
            "The maximum number of active campaigns that an AWS account can configure per \
             Connect instance",
        ),
    ),
    // DataBrew's account planes beside its per-dataset one: the two RULESET planes are
    // published under codes of their own, with the limits of their own planes, and the two
    // JOB planes — the jobs an account may define and the jobs it may run at once — are
    // likewise separate quotas under separate codes.
    row(
        "databrew",
        "L-0D2C4DFC",
        "Jobs per AWS account",
        100.0,
        "None",
        true,
        None,
    ),
    row(
        "databrew",
        "L-935D4120",
        "Concurrent jobs per AWS account",
        10.0,
        "None",
        true,
        None,
    ),
    row(
        "databrew",
        "L-640ABD4F",
        "Rules per ruleset",
        100.0,
        "None",
        true,
        None,
    ),
    row(
        "databrew",
        "L-131D2768",
        "Rulesets per dataset",
        10.0,
        "None",
        true,
        None,
    ),
    row(
        "databrew",
        "L-955A1FA6",
        "Rulesets per AWS account",
        100.0,
        "None",
        true,
        None,
    ),
    row(
        "databrew",
        "L-BF3E0A94",
        "Schedules per AWS account",
        10.0,
        "None",
        true,
        None,
    ),
    row(
        "databrew",
        "L-EE2782A4",
        "Recipes per AWS account",
        500.0,
        "None",
        true,
        None,
    ),
];

/// The service codes whose whole published set this suite walks, with the display name
/// `ListServices` reports for each.
const SERVICE_NAMES: &[(&str, &str)] = &[
    ("airflow-serverless", "Amazon MWAA Serverless (airflow-serverless)"),
    ("AWSCloudMap", "AWS Cloud Map"),
    ("bedrock-websearch", "Amazon Bedrock Web Search"),
    ("cloudwatchpredictions", "Amazon CloudWatch Anomaly Detection"),
    ("codecatalyst", "Amazon CodeCatalyst"),
    ("connect-campaigns", "Amazon Connect outbound campaigns"),
    ("databrew", "AWS Glue DataBrew"),
];

/// Every `QuotaCode` `service_code` publishes.
async fn listed_codes(caller: &Client, service_code: &str) -> Vec<String> {
    default_quotas(caller, service_code)
        .await
        .iter()
        .filter_map(|quota| quota["QuotaCode"].as_str().map(str::to_string))
        .collect()
}

/// RULE: each row reports, under its own code, every member AWS publishes for that
/// quota — through the listing and the single default read alike — and the value in force
/// reads the same while nothing is applied over it.
#[tokio::test]
async fn a_published_row_carries_every_member_aws_publishes_under_its_code() {
    let engine = emulator();
    let region = "eu-central-1";
    let caller = client(&engine, region);

    for row in ROWS {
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
                "case {case}: expected the sentence AWS publishes for this quota, got {quota}"
            ),
            None => assert_eq!(
                quota["Description"],
                Value::Null,
                "case {case}: a row whose published sentence is not citable carries none, got \
                 {quota}"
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
            Some((metric_name, usage_service, usage_resource)) => {
                assert_eq!(
                    (
                        quota["UsageMetric"]["MetricNamespace"].as_str(),
                        quota["UsageMetric"]["MetricName"].as_str(),
                        quota["UsageMetric"]["MetricStatisticRecommendation"].as_str(),
                        quota["UsageMetric"]["MetricDimensions"]["Service"].as_str(),
                        quota["UsageMetric"]["MetricDimensions"]["Class"].as_str(),
                        quota["UsageMetric"]["MetricDimensions"]["Type"].as_str(),
                        quota["UsageMetric"]["MetricDimensions"]["Resource"].as_str(),
                    ),
                    (
                        Some("AWS/Usage"),
                        Some(metric_name),
                        Some("Maximum"),
                        Some(usage_service),
                        Some("None"),
                        Some("Resource"),
                        Some(usage_resource),
                    ),
                    "case {case}: expected the series the quota's usage is published in, got \
                     {quota}"
                );
            }
            None => assert_eq!(
                quota["UsageMetric"],
                Value::Null,
                "case {case}: a quota whose usage series this catalog cannot cite reports no \
                 metric, got {quota}"
            ),
        }

        // The listing carries exactly the record the single read returned, so a client
        // that enumerates the service and one that resolves the code see one quota.
        let listed = default_quotas(&caller, row.service_code).await;
        assert!(
            listed.contains(&quota),
            "case {case}: the listing must carry the record the single read returned, got \
             {listed:?}"
        );

        // With nothing applied over it, the value in force is the published default.
        let applied = caller.ok("GetServiceQuota", pair).await["Quota"].clone();
        for member in ["QuotaCode", "QuotaName", "Value", "Unit", "Adjustable"] {
            assert_eq!(
                applied[member], quota[member],
                "case {case}: with nothing applied the value in force must agree on {member}, \
                 got {applied}"
            );
        }
    }
}

/// RULE, as an invariant over each of these services' WHOLE published set: the set is not
/// empty, every row sits in AWS's minted `L-` namespace under the service's own display
/// name, a row that publishes a sentence publishes one of its own inside the modelled
/// bound, and every listed code resolves to the same record on the single read.
#[tokio::test]
async fn every_row_of_these_services_resolves_under_a_code_aws_mints() {
    let engine = emulator();
    let caller = client(&engine, "us-west-2");

    let inventory = service_inventory(&caller).await;
    let mut described = 0_usize;
    for (service_code, service_name) in SERVICE_NAMES {
        let reported = inventory
            .iter()
            .find(|service| service["ServiceCode"].as_str() == Some(service_code))
            .unwrap_or_else(|| panic!("case {service_code}: the code must be in the inventory"));
        assert_eq!(
            reported["ServiceName"],
            json!(service_name),
            "case {service_code}: expected the display name AWS reports for the code, got \
             {reported}"
        );

        let listed = default_quotas(&caller, service_code).await;
        assert!(
            !listed.is_empty(),
            "case {service_code}: expected the service's published catalog, got no rows"
        );

        let mut sentences: Vec<String> = Vec::new();
        for quota in &listed {
            let code = quota["QuotaCode"].as_str().unwrap_or_default();
            let case = format!("{service_code}/{code}");
            assert!(
                is_aws_minted_shape(code),
                "case {case}: every row of this service is published under the code AWS mints \
                 for the quota, got {quota}"
            );
            assert_eq!(
                quota["ServiceName"],
                json!(service_name),
                "case {case}: a row names its own service, got {quota}"
            );

            match quota["Description"].as_str() {
                None => assert_eq!(
                    quota["Description"],
                    Value::Null,
                    "case {case}: a row publishes a sentence or none at all, got {quota}"
                ),
                Some(sentence) => {
                    described += 1;
                    assert!(
                        !sentence.is_empty()
                            && sentence.chars().count() <= DESCRIPTION_MAX
                            && !sentence.contains('\n'),
                        "case {case}: a published sentence is one non-empty line of at most \
                         {DESCRIPTION_MAX} characters, got {sentence:?}"
                    );
                    assert!(
                        !sentences.contains(&sentence.to_string()),
                        "case {case}: a sentence names ONE quota, but another row of this \
                         service publishes it too: {sentence:?}"
                    );
                    sentences.push(sentence.to_string());
                }
            }

            // The code the listing reports resolves the same record on the single read.
            let resolved = caller
                .ok(
                    "GetAWSDefaultServiceQuota",
                    json!({"ServiceCode": service_code, "QuotaCode": code}),
                )
                .await["Quota"]
                .clone();
            assert_eq!(
                &resolved, quota,
                "case {case}: the single read must resolve the record the listing reported"
            );
        }
    }

    // The sweep must actually reach rows WITH a published sentence, or the description
    // half of the rule would pass on a catalog that published none anywhere.
    assert!(
        described >= 7,
        "case the swept services: expected the published sentences of these services, got \
         {described} described rows"
    );
}

/// RULE: the published set does not depend on how it is paged — the same rows, in the
/// same order, whatever page size the walk asks for.
#[tokio::test]
async fn the_published_set_is_the_same_however_it_is_paged() {
    let engine = emulator();
    let caller = client(&engine, "ap-northeast-1");

    for (service_code, _) in SERVICE_NAMES {
        let whole = default_quotas(&caller, service_code).await;
        for size in [1_i64, 2, 100] {
            let paged = walk_pages(
                &caller,
                "ListAWSDefaultServiceQuotas",
                &json!({"ServiceCode": service_code}),
                "Quotas",
                Some(size),
            )
            .await;
            assert_eq!(
                paged,
                whole,
                "case {service_code} MaxResults={size}: paging must yield the one published set \
                 of {} quotas, got {}",
                whole.len(),
                paged.len()
            );
        }
    }
}

/// RULE: a quota belongs to the service that publishes it. A code one of these services
/// publishes resolves nothing under another of them, so a client cannot read one
/// service's limit for another's quota.
#[tokio::test]
async fn a_code_one_service_publishes_resolves_nothing_under_another() {
    let engine = emulator();
    let caller = client(&engine, "ap-southeast-2");

    for row in ROWS {
        for (other, _) in SERVICE_NAMES {
            if *other == row.service_code {
                continue;
            }
            let case = format!("{other}/{}", row.quota_code);
            let codes = listed_codes(&caller, other).await;
            assert!(
                !codes.contains(&row.quota_code.to_string()),
                "case {case}: a service publishes its own quotas only, got {codes:?}"
            );
            let (status, error) = caller
                .refused(
                    "GetAWSDefaultServiceQuota",
                    json!({"ServiceCode": other, "QuotaCode": row.quota_code}),
                )
                .await;
            assert_eq!(
                (status, error.as_str()),
                (400, "NoSuchResourceException"),
                "case {case}: another service's quota code must resolve nothing here"
            );
        }
    }
}
