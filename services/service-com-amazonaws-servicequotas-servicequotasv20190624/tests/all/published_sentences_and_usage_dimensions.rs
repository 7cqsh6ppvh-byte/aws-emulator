// SPDX-License-Identifier: CC0-1.0

//! The published sentence and the usage series of a default-quota row, over the wire.
//!
//! THE RULE: a row `ListAWSDefaultServiceQuotas` publishes under a `QuotaCode` carries the
//! `Description` the service publishes for THAT quota, worded as the service words it, and
//! a row the service meters carries the whole `AWS/Usage` dimension set the usage is
//! published under — the service, the usage class, the usage type and the resource the
//! count is published per — so a client that renders a quota reads its text and a client
//! that builds a `GetMetricData` query from the row selects the one series the quota is
//! measured on. The single read and the applied view of the same code report the same
//! sentence, because they report the same quota.
//!
//! The table below spans what the rule generalises over rather than one recorded row:
//! eight `ServiceCode`s; sentences worded as a RATE, as a count of a plane, as a size and
//! as a throughput; sentences scoped to the account and Region and sentences scoped to the
//! resource alone; two services whose rows this catalog words through one constructor
//! (`AWSCloudMap`'s discovery rates, `bedrock-websearch`'s tool rates) beside rows worded
//! one by one; rows published WITH a closing period and the two `connect-campaigns` rows
//! published WITHOUT one; and two metered rows whose dimension sets name different
//! resources. Three rows the report never cited (`cognito-sync/L-C5EE478A`,
//! `events/L-D082A4F6`, `imagebuilder/L-59EC76F6`) are asserted beside them, so the rule is
//! asserted past the cited cases.
//!
//! SOURCE for every expectation: the recorded `ListAWSDefaultServiceQuotas` response of
//! each of these service codes — AWS's published default-quota data for the code (what
//! `aws service-quotas list-aws-default-service-quotas --service-code <code>` reports), the
//! same source `src/state/quota_rows/` carries — and, for the modelled bound on a
//! sentence, `ServiceQuota$Description` -> `QuotaDescription`, `@length(min: 0, max: 350)`
//! (`smithy_query` query="shape" shape="QuotaDescription"), and `MetricInfo$MetricDimensions`
//! -> `@length(min: 0, max: 10)` (`smithy_query` query="shape" shape="MetricInfo").
//!
//! The harness (`client`, `emulator`, `default_quotas`, `default_quotas_by_code`,
//! `resource_count`, `Metric`) is the one `quota_workflow.rs` owns.

use serde_json::{json, Value};

use crate::quota_workflow::{
    client, default_quotas, default_quotas_by_code, emulator, resource_count, Client, Metric,
};

/// The longest sentence the model allows for a quota: `ServiceQuota$Description` targets
/// `QuotaDescription`, `@length(min: 0, max: 350)`.
const DESCRIPTION_MAX: usize = 350;

/// The most dimensions a usage series may carry: `MetricInfo$MetricDimensions`,
/// `@length(min: 0, max: 10)`.
const DIMENSIONS_MAX: usize = 10;

/// One published row: the quota's code, its name and the sentence its service words it
/// with, beside the usage series the service meters it by where it publishes one.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    description: &'static str,
    /// The `AWS/Usage` series the quota's usage is published in, for a metered row.
    metric: Option<Metric>,
}

/// A row published with no usage series of its own, which is most published quotas.
const fn row(
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    description: &'static str,
) -> Row {
    Row {
        service_code,
        quota_code,
        quota_name,
        description,
        metric: None,
    }
}

/// The service codes this suite sweeps, which are the services the table draws from.
const SERVICE_CODES: &[&str] = &[
    "AWSCloudMap",
    "bedrock-websearch",
    "cloudshell",
    "cloudwatchpredictions",
    "cognito-sync",
    "connect-campaigns",
    "events",
    "imagebuilder",
];

/// The table this suite pins.
const ROWS: &[Row] = &[
    // Cloud Map words a discovery RATE as the rate one account may call the operation at,
    // on the plane the row names — steady, burst, or the revision call's plain rate.
    row(
        "AWSCloudMap",
        "L-514A639A",
        "DiscoverInstances operation per account steady rate",
        "The maximum steady rate to call DiscoverInstances operation from a single account.",
    ),
    row(
        "AWSCloudMap",
        "L-76CF203B",
        "DiscoverInstances operation per account burst rate",
        "The maximum burst rate to call DiscoverInstances operation from a single account.",
    ),
    row(
        "AWSCloudMap",
        "L-0BA10AAE",
        "DiscoverInstancesRevision operation per account rate",
        "The maximum rate to call DiscoverInstancesRevision operation from a single account.",
    ),
    // ... and a counted plane by what may be created or registered on it.
    row(
        "AWSCloudMap",
        "L-0FE3F50E",
        "Namespaces per Region",
        "The maximum number of namespaces that you can create per Region.",
    ),
    row(
        "AWSCloudMap",
        "L-2DA90E5C",
        "Instances per service",
        "The maximum number of instances that you can register in a Region using the same \
         service.",
    ),
    row(
        "AWSCloudMap",
        "L-D589BB26",
        "Custom attributes per instance",
        "The maximum number of custom attributes that you can specify when you register an \
         instance.",
    ),
    // The two TOOL rates of Bedrock Web Search: one class, each row naming its own tool and
    // scoped to the account and Region — which this service spells with a lower-case
    // "region", as its own data does.
    row(
        "bedrock-websearch",
        "L-39158EC4",
        "Rate of Bedrock Web Search Tool queries",
        "The maximum number of Bedrock Web Search Tool queries per second in this account in \
         the current region.",
    ),
    row(
        "bedrock-websearch",
        "L-C4E07D49",
        "Rate of Bedrock Web Fetch Tool queries",
        "The maximum number of Bedrock Web Fetch Tool queries per second in this account in \
         the current region.",
    ),
    // CloudShell words its monthly allowance per account and Region, and the home
    // directory's SIZE as the directory itself: the scope is part of the sentence the
    // service publishes, not a suffix every row of a service carries.
    row(
        "cloudshell",
        "L-937D704D",
        "Monthly usage",
        "The maximum number of hours that you can use AWS CloudShell per month in this \
         account in the current Region.",
    ),
    row(
        "cloudshell",
        "L-91D31FC1",
        "Home directory size",
        "The maximum size of your shell's home directory.",
    ),
    // The ONE metered row of this table's cited codes: a count of the anomaly-detection
    // models in use, published under the CloudWatch usage service and per DETECTOR, which
    // is the resource dimension a client's usage query needs.
    Row {
        service_code: "cloudwatchpredictions",
        quota_code: "L-58896C49",
        quota_name: "CloudWatch Anomaly Detection models",
        description: "The maximum number of CloudWatch Anomaly Detection models allowed per \
                      AWS account.",
        metric: Some(resource_count("CloudWatch", "AnomalyDetector")),
    },
    // Cognito Sync states its measure in words as well as in `Unit`: the wait in hours, and
    // — a row this report never cited — the dataset size in megabytes.
    row(
        "cognito-sync",
        "L-239B0C0A",
        "Bulk publish wait time",
        "The maximum wait time for a bulk publish after a successful request in hours.",
    ),
    row(
        "cognito-sync",
        "L-C5EE478A",
        "Dataset size",
        "The maximum size of a dataset in megabytes.",
    ),
    // The two campaign planes of one Amazon Connect instance: this service publishes both
    // sentences WITHOUT a closing period, which is part of the text it publishes.
    row(
        "connect-campaigns",
        "L-31C1321D",
        "Total campaigns per instance",
        "The maximum total number of campaigns that an AWS account can configure per Connect \
         instance",
    ),
    row(
        "connect-campaigns",
        "L-7F7B4C39",
        "Active campaigns per instance",
        "The maximum number of active campaigns that an AWS account can configure per Connect \
         instance",
    ),
    // EventBridge's two version 2 INGESTION rates: one worded as the events a bus takes per
    // second, the other as a throughput counted as events plus their size.
    row(
        "events",
        "L-8331B29E",
        "[EventsV2] Events per second per custom event bus",
        "The maximum number of events per second ingested per custom event bus, counted \
         across all event sources and all accounts the bus is shared with.",
    ),
    row(
        "events",
        "L-E2110C81",
        "[EventsV2] Combined ingestion throughput and count per Event Group per second",
        "The maximum event throughput per Event Group per Second. Counted as the sum of \
         (number of events) + (total size of those events in KB) delivered to a given event \
         group within any one-second window.",
    ),
    // A second METERED row, which this report never cited: the account's version 2 event
    // sources, counted per that plane's own resource — so the two metered rows of this
    // table name DIFFERENT resources and neither reads the other's series.
    Row {
        service_code: "events",
        quota_code: "L-D082A4F6",
        quota_name: "[EventsV2] Event Sources",
        description: "The maximum number of Event Sources owned by this account per Region.",
        metric: Some(resource_count("EventBridge", "EventsV2/EventSource")),
    },
    // Image Builder words a per-parent count as what a single parent may hold or be
    // associated with, including the recipe plane this report never cited.
    row(
        "imagebuilder",
        "L-D9E1BB3C",
        "Steps per image workflow",
        "The maximum number of steps that a single image workflow can contain.",
    ),
    row(
        "imagebuilder",
        "L-31E5726E",
        "Image workflows per image",
        "The maximum number of image workflows that can be associated with a single image.",
    ),
    row(
        "imagebuilder",
        "L-59EC76F6",
        "Components per image recipe",
        "The maximum number of components that can be associated with a single image recipe.",
    ),
];

/// The row `service_code` publishes under `quota_code`, as the listing reports it.
async fn listed_row(caller: &Client, service_code: &str, quota_code: &str) -> Value {
    default_quotas_by_code(caller, service_code)
        .await
        .remove(quota_code)
        .unwrap_or_else(|| {
            panic!("case {service_code}/{quota_code}: the service must publish this code")
        })
}

/// RULE: a published row carries the sentence its service words that quota with — in the
/// listing, in the single default read and in the applied view of the same code.
#[tokio::test]
async fn a_published_row_carries_the_sentence_its_service_words_it_with() {
    let engine = emulator();
    let caller = client(&engine, "eu-west-1");

    for row in ROWS {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let listed = listed_row(&caller, row.service_code, row.quota_code).await;
        assert_eq!(
            (
                listed["QuotaName"].as_str(),
                listed["Description"].as_str()
            ),
            (Some(row.quota_name), Some(row.description)),
            "case {case}: expected the quota and the sentence AWS publishes under this code, \
             got {listed}"
        );

        let pair = json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code});
        let read = caller.ok("GetAWSDefaultServiceQuota", pair.clone()).await["Quota"].clone();
        assert_eq!(
            read, listed,
            "case {case}: the single read must resolve the record the listing reported"
        );

        // With nothing applied over it, the value in force is the same quota, so it reports
        // the same sentence: a client that reads the applied quota sees its text too.
        let applied = caller.ok("GetServiceQuota", pair).await["Quota"].clone();
        assert_eq!(
            applied["Description"].as_str(),
            Some(row.description),
            "case {case}: the applied view of a quota reports its published sentence, got \
             {applied}"
        );
    }
}

/// RULE: a row its service meters carries the WHOLE `AWS/Usage` dimension set the usage is
/// published under, so a usage query built from the row selects that one series.
#[tokio::test]
async fn a_metered_row_carries_the_whole_usage_dimension_set() {
    let engine = emulator();
    let caller = client(&engine, "us-east-1");

    let mut metered = 0_usize;
    for row in ROWS {
        let Some(metric) = row.metric.as_ref() else {
            continue;
        };
        metered += 1;
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let listed = listed_row(&caller, row.service_code, row.quota_code).await;
        assert_eq!(
            listed["UsageMetric"],
            metric.published(),
            "case {case}: expected the whole series the quota's usage is published in, got \
             {listed}"
        );
    }
    assert_eq!(
        metered,
        2,
        "case the table: both metered rows must be asserted, got {metered}"
    );
}

/// RULE, as an invariant over the WHOLE published set of each of these services: every
/// sentence a row publishes is one non-empty line inside the modelled bound, and every
/// usage series a row publishes names its service and stays inside the modelled dimension
/// bound.
///
/// The per-service uniqueness of a sentence is a drift guard over THESE catalogs rather
/// than a rule AWS states: no row of these eight services shares another's sentence today,
/// so a sentence that appears twice here is a neighbour's text copied onto a row.
#[tokio::test]
async fn every_published_sentence_and_series_of_these_services_is_well_formed() {
    let engine = emulator();
    let caller = client(&engine, "ap-south-1");

    let mut described = 0_usize;
    let mut metered = 0_usize;
    for service_code in SERVICE_CODES {
        let listed = default_quotas(&caller, service_code).await;
        assert!(
            !listed.is_empty(),
            "case {service_code}: expected the service's published catalog, got no rows"
        );

        let mut sentences: Vec<&str> = Vec::new();
        for quota in &listed {
            let code = quota["QuotaCode"].as_str().unwrap_or_default();
            let case = format!("{service_code}/{code}");

            if let Some(sentence) = quota["Description"].as_str() {
                described += 1;
                assert!(
                    !sentence.is_empty()
                        && sentence.chars().count() <= DESCRIPTION_MAX
                        && !sentence.contains('\n'),
                    "case {case}: a published sentence is one non-empty line of at most \
                     {DESCRIPTION_MAX} characters, got {sentence:?}"
                );
                assert!(
                    !sentences.contains(&sentence),
                    "case {case}: no row of these catalogs shares another's sentence, but \
                     another row of this service publishes it too: {sentence:?}"
                );
                sentences.push(sentence);
            }

            let dimensions = &quota["UsageMetric"]["MetricDimensions"];
            if let Some(dimensions) = dimensions.as_object() {
                metered += 1;
                assert!(
                    dimensions.len() <= DIMENSIONS_MAX
                        && dimensions
                            .get("Service")
                            .and_then(Value::as_str)
                            .is_some_and(|service| !service.is_empty()),
                    "case {case}: a usage series names the service its usage is published \
                     under, in at most {DIMENSIONS_MAX} dimensions, got {quota}"
                );
            }
        }
    }

    // The sweep must actually reach described and metered rows, or the invariants would
    // pass on a catalog that published neither.
    assert!(
        described >= ROWS.len() && metered >= 2,
        "case the swept services: expected the published sentences and series of these \
         services, got {described} described and {metered} metered rows"
    );
}
