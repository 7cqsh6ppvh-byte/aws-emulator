// SPDX-License-Identifier: CC0-1.0

//! What the default-quota catalogs of `apigateway`, `appconfig` and `athena` publish under
//! each `QuotaCode` whose quota a source available here states.
//!
//! THE RULE: `QuotaCode` is the identity a client resolves a limit by, so the row published
//! under a code carries the `QuotaName`, `Value`, `Unit`, `Adjustable`, `Period`,
//! `UsageMetric` and `Description` of the quota that service publishes UNDER THAT CODE —
//! never a neighbouring quota's, and never with a published member left absent. Where a
//! service publishes a CLASS of rows, every row of the class carries the class's sentence
//! and series worded around ITS OWN plane, so no row borrows another's.
//!
//! The table below pins, field for field, every row of these three catalogs whose binding
//! or whose sentence a source available here states. It spans what the rule generalises
//! over rather than repeating one response: three service codes; counted planes beside
//! per-API rates, sizes, a length and a multiplier; `Unit` `None` beside kilobytes and
//! bytes; adjustable rows beside fixed ones; defaults from 1 to 10,000; rows published over
//! a one-second window, over an hour and over none; an `AWS/Usage` `ResourceCount` series
//! beside `CallCount` series of two different APIs; and sentences in each of the voices
//! these services publish — the counted-plane form, a phrase of the quota's own, the
//! resource's own description, and the two per-API class forms.
//!
//! The tests after the table assert the CLASS rules over the whole catalog of the service
//! that publishes each class, so the rule holds past the rows that motivated it: every AWS
//! AppConfig row carries the sentence that service publishes for its plane, and every
//! Athena replenishment row carries the token-bucket sentence of its own API.
//!
//! SOURCE for every expectation: AWS's published Service Quotas data for that service code,
//! and the recorded `ListAWSDefaultServiceQuotas` response of that code for which
//! `QuotaCode` publishes which quota and for the text, window, metric, limit and
//! adjustability of the rows it states. A member no source available here states is pinned
//! nowhere, with ONE row of the table the exception that proves the rule: `apigateway`
//! `L-A93447B8`, whose ADJUSTABILITY that listing states beside the plane it names for the
//! code,
//! is pinned beside the plane the row carries — pinning that the sourced member holds and
//! that the plane stays reachable under one code (the row table marks it as exactly that).
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`) is the one
//! `quota_workflow.rs` owns.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::quota_workflow::{
    call_count, client, default_quotas_by_code, emulator, resource_count, Metric,
};

/// The sentence Amazon Athena publishes for a per-API REPLENISHMENT-RATE row, which names
/// the ONE API whose token bucket that row's rate fills.
///
/// It is stated as a macro so a `const` row can carry it.
macro_rules! athena_replenishment_rate_sentence {
    ($api:literal) => {
        concat!(
            "Maximum call rate per second for ",
            $api,
            " API in this account in the current Region. For this API, the service adds \
             tokens to your account at a fixed rate. One token allows you to make one API \
             call. You accumulate tokens for an API up to a maximum of (Replenishment rate \
             quota of the API * Burst multiplier quota of the API)"
        )
    };
}

/// The sentence Amazon Athena publishes for a per-API BURST-MULTIPLIER row, which names
/// that row's own API in each of its three places.
macro_rules! athena_burst_multiplier_sentence {
    ($api:literal) => {
        concat!(
            "Multiplier factor to scale burst capacity for ",
            $api,
            " API based on the rate quota (Burst = Rate * BurstMultiplierQuota). ",
            $api,
            " Burst is the maximum number of ",
            $api,
            " API tokens you can accumulate in the account in the region"
        )
    };
}

/// One published default-quota row, as the rule says it must be served.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    /// The published sentence, where a source available here states its text; `None` pins
    /// that the row publishes none, which is what a row whose own sentence no source states
    /// carries.
    description: Option<&'static str>,
    /// `(PeriodValue, PeriodUnit)` of a quota published over a window.
    period: Option<(i32, &'static str)>,
    /// The series usage of the quota is published under, for a metered row.
    metric: Option<Metric>,
}

/// The rows this suite pins, one block per service code.
const ROWS: &[Row] = &[
    // apigateway — the account's request rate, the private APIs of a Region and the
    // ProductPages of ONE PortalProduct, under the codes the recorded listing binds them
    // to, beside the five planes whose published sentence that listing states and the
    // account's custom domain names, whose code it publishes as ADJUSTABLE.
    Row {
        service_code: "apigateway",
        quota_code: "L-8A5B8E43",
        quota_name: "Throttle rate",
        value: 10_000.0,
        unit: "None",
        adjustable: true,
        description: Some(
            "The maximum number of requests per second that your APIs can receive in this \
             account in the current region",
        ),
        period: None,
        metric: None,
    },
    Row {
        service_code: "apigateway",
        quota_code: "L-A966AB5C",
        quota_name: "Private APIs",
        value: 600.0,
        unit: "None",
        adjustable: false,
        description: Some(
            "The maximum number of private APIs that you can create in this account in the \
             current region",
        ),
        period: None,
        metric: None,
    },
    Row {
        service_code: "apigateway",
        quota_code: "L-154598D1",
        quota_name: "ProductPages per PortalProduct",
        value: 40.0,
        unit: "None",
        adjustable: true,
        description: Some("The maximum number of ProductPages per PortalProduct"),
        period: None,
        metric: None,
    },
    Row {
        service_code: "apigateway",
        quota_code: "L-8F8AAAFE",
        quota_name: "Maximum Authorizers per Portal",
        value: 1.0,
        unit: "None",
        adjustable: false,
        description: Some("The maximum number of authorizer per portal"),
        period: None,
        metric: None,
    },
    Row {
        service_code: "apigateway",
        quota_code: "L-AA0FF27B",
        quota_name: "Regional APIs",
        value: 600.0,
        unit: "None",
        adjustable: false,
        description: Some(
            "The maximum number of regional APIs that you can create in this account in \
             the current region",
        ),
        period: None,
        metric: None,
    },
    Row {
        service_code: "apigateway",
        quota_code: "L-5244589D",
        quota_name: "Method ARN Length",
        value: 1600.0,
        unit: "Bytes",
        adjustable: false,
        description: Some("ARN length of a method with authorization"),
        period: None,
        metric: None,
    },
    Row {
        service_code: "apigateway",
        quota_code: "L-F8BD84D3",
        quota_name: "Portals per account",
        value: 15.0,
        unit: "None",
        adjustable: true,
        description: Some("The maximum number of Portals per account"),
        period: None,
        metric: None,
    },
    Row {
        service_code: "apigateway",
        quota_code: "L-FD0EB744",
        quota_name: "WebSocket message payload size",
        value: 128.0,
        unit: "Kilobytes",
        adjustable: false,
        description: Some("Maximum WebSocket message payload size."),
        period: None,
        metric: None,
    },
    Row {
        service_code: "apigateway",
        quota_code: "L-A93447B8",
        quota_name: "Custom Domain Names",
        value: 120.0,
        unit: "None",
        adjustable: true,
        description: None,
        period: None,
        metric: None,
    },
    // The usage plans of ONE API key and the result size of an AWS Lambda authorizer, under
    // the codes the recorded listing binds them to: a count published as adjustable beside a
    // size in kilobytes published as fixed.
    Row {
        service_code: "apigateway",
        quota_code: "L-985EB478",
        quota_name: "Usage plans per API key",
        value: 10.0,
        unit: "None",
        adjustable: true,
        description: None,
        period: None,
        metric: None,
    },
    Row {
        service_code: "apigateway",
        quota_code: "L-20859C74",
        quota_name: "AWS Lambda authorizer result size",
        value: 8.0,
        unit: "Kilobytes",
        adjustable: false,
        description: None,
        period: None,
        metric: None,
    },
    // The subnets of a V2 VPC link, with the sentence that listing states for the plane.
    Row {
        service_code: "apigateway",
        quota_code: "L-668C9B28",
        quota_name: "Subnets per VPC link(V2)",
        value: 10.0,
        unit: "None",
        adjustable: true,
        description: Some(
            "The maximum number of subnets per V2 VPC link in this account in the current \
             Region",
        ),
        period: None,
        metric: None,
    },
    // appconfig — every row of the catalog, each with the sentence this service publishes
    // for its plane: the resource planes described by what the resource they count IS and
    // metered over an hour, and the planes with a numeric ceiling stating that ceiling.
    Row {
        service_code: "appconfig",
        quota_code: "L-08D2C632",
        quota_name: "Maximum number of treatments per experiment",
        value: 5.0,
        unit: "None",
        adjustable: true,
        description: Some(
            "The maximum number of treatments in a single experiment definition, excluding \
             the control. The current maximum approval limit is 50 treatments per \
             experiment. Using fewer treatments maximizes statistical power. Limit \
             increase requests will be automatically approved for values less than or \
             equal to 15.",
        ),
        period: None,
        metric: None,
    },
    Row {
        service_code: "appconfig",
        quota_code: "L-48F9B951",
        quota_name: "Configuration size limit in AWS AppConfig hosted configuration store",
        value: 2048.0,
        unit: "Kilobytes",
        adjustable: true,
        description: Some(
            "The current maximum approval limit of a hosted configuration is 4,000 \
             Kilobytes per version. There is no additional cost to use hosted \
             configurations. To reduce configuration size, remove unnecessary \
             configuration data, or segment data across multiple configuration profiles.",
        ),
        period: None,
        metric: None,
    },
    Row {
        service_code: "appconfig",
        quota_code: "L-A52E46BE",
        quota_name: "Maximum number of environments per application",
        value: 20.0,
        unit: "None",
        adjustable: true,
        description: Some(
            "For each application, you define one or more environments. An environment is \
             a logical deployment group of AWS AppConfig targets, such as applications in \
             a Beta or Production environment. You can also define environments for \
             application subcomponents such as the Web, Mobile and Back-end components for \
             your application.",
        ),
        period: Some((1, "HOUR")),
        metric: Some(resource_count("AWS AppConfig", "EnvironmentsPerApplication")),
    },
    Row {
        service_code: "appconfig",
        quota_code: "L-A5FC0339",
        quota_name: "Deployment size limit",
        value: 2048.0,
        unit: "Kilobytes",
        adjustable: true,
        description: Some(
            "The current maximum approval limit of an AWS AppConfig deployment is 4,000 \
             Kilobytes per deployment.",
        ),
        period: None,
        metric: None,
    },
    Row {
        service_code: "appconfig",
        quota_code: "L-B858C085",
        quota_name: "Maximum number of experiment definitions per application",
        value: 50.0,
        unit: "None",
        adjustable: true,
        description: Some(
            "An experiment definition configures A/B testing for a feature flag within an \
             application.",
        ),
        period: None,
        metric: None,
    },
    Row {
        service_code: "appconfig",
        quota_code: "L-EEB0151E",
        quota_name: "Maximum number of applications",
        value: 100.0,
        unit: "None",
        adjustable: true,
        description: Some(
            "An application in AWS AppConfig is a logical unit of code that provides \
             capabilities for your customers. For example, an application can be a \
             microservice that runs on Amazon EC2 instances, a mobile application \
             installed by your users, a serverless application using Amazon API Gateway \
             and AWS Lambda, or any system you run on behalf of others.",
        ),
        period: Some((1, "HOUR")),
        metric: Some(resource_count("AWS AppConfig", "Application")),
    },
    Row {
        service_code: "appconfig",
        quota_code: "L-F59D302B",
        quota_name: "Maximum number of deployment strategies",
        value: 20.0,
        unit: "None",
        adjustable: true,
        description: Some(
            "A deployment strategy defines how configuration deploys, or rolls out, across \
             a collection of instances within a specific application environment.",
        ),
        period: Some((1, "HOUR")),
        metric: Some(resource_count("AWS AppConfig", "DeploymentStrategy")),
    },
    // athena — the replenishment rate of `CreateNamedQuery` calls and the burst multiplier
    // on `BatchGetNamedQuery` calls under the codes the recorded listing binds them to, the
    // `ListNamedQueries` rate at the rate it states for its code, a rate published at a
    // hundred calls a second, and the account's workgroup plane: metered by the service's
    // resource count over no window of its own.
    Row {
        service_code: "athena",
        quota_code: "L-76AFE6F2",
        quota_name: "Replenishment rate of CreateNamedQuery API calls",
        value: 5.0,
        unit: "None",
        adjustable: true,
        description: Some(athena_replenishment_rate_sentence!("CreateNamedQuery")),
        period: Some((1, "SECOND")),
        metric: Some(call_count("Athena", "CreateNamedQuery")),
    },
    Row {
        service_code: "athena",
        quota_code: "L-82E47245",
        quota_name: "Replenishment rate of ListNamedQueries API calls",
        value: 5.0,
        unit: "None",
        adjustable: true,
        description: Some(athena_replenishment_rate_sentence!("ListNamedQueries")),
        period: Some((1, "SECOND")),
        metric: Some(call_count("Athena", "ListNamedQueries")),
    },
    Row {
        service_code: "athena",
        quota_code: "L-07F4444F",
        quota_name: "Replenishment rate of GetQueryResults API calls",
        value: 100.0,
        unit: "None",
        adjustable: true,
        description: Some(athena_replenishment_rate_sentence!("GetQueryResults")),
        period: Some((1, "SECOND")),
        metric: Some(call_count("Athena", "GetQueryResults")),
    },
    Row {
        service_code: "athena",
        quota_code: "L-AC64E3A0",
        quota_name: "Burst multiplier quota for BatchGetNamedQuery API",
        value: 2.0,
        unit: "None",
        adjustable: false,
        description: Some(athena_burst_multiplier_sentence!("BatchGetNamedQuery")),
        period: None,
        metric: None,
    },
    Row {
        service_code: "athena",
        quota_code: "L-4FF11DD3",
        quota_name: "Replenishment rate of StartQueryExecution API calls",
        value: 100.0,
        unit: "None",
        adjustable: true,
        description: Some(athena_replenishment_rate_sentence!("StartQueryExecution")),
        period: Some((1, "SECOND")),
        metric: Some(call_count("Athena", "StartQueryExecution")),
    },
    Row {
        service_code: "athena",
        quota_code: "L-E20AD6B8",
        quota_name: "On-demand DPUs per account",
        value: 4.0,
        unit: "None",
        adjustable: true,
        description: None,
        period: None,
        metric: None,
    },
    Row {
        service_code: "athena",
        quota_code: "L-FD9D80C2",
        quota_name: "Maximum number of workgroups per account",
        value: 1000.0,
        unit: "None",
        adjustable: false,
        description: Some("The maximum number of workgroups that can be created in an account."),
        period: None,
        metric: Some(resource_count("Athena", "WorkGroup")),
    },
];

/// Every pinned code publishes the quota its own code carries — name, limit, unit,
/// adjustability, window, series and sentence — through the listing and through the single
/// default read alike, and the applied plane resolves the same quota under it.
#[tokio::test]
async fn a_sourced_row_carries_the_quota_published_under_its_own_code() {
    let engine = emulator();
    let caller = client(&engine, "eu-west-2");

    // One walk of each service's catalog is shared by every row of that service.
    let mut catalogs: BTreeMap<&str, BTreeMap<String, Value>> = BTreeMap::new();
    for row in ROWS {
        if !catalogs.contains_key(row.service_code) {
            let walked = default_quotas_by_code(&caller, row.service_code).await;
            catalogs.insert(row.service_code, walked);
        }
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let pair = json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code});
        let listed = catalogs[row.service_code]
            .get(row.quota_code)
            .unwrap_or_else(|| panic!("case {case}: expected the code to be published"));
        let read = caller.ok("GetAWSDefaultServiceQuota", pair.clone()).await["Quota"].clone();
        assert_eq!(
            &read, listed,
            "case {case}: the listing carries the record the single read returns, got {read} \
             and {listed}"
        );

        assert_eq!(
            (
                read["QuotaName"].clone(),
                read["Value"].clone(),
                read["Unit"].clone(),
                read["Adjustable"].clone(),
            ),
            (
                json!(row.quota_name),
                json!(row.value),
                json!(row.unit),
                json!(row.adjustable),
            ),
            "case {case}: expected the row published under this code, got {read}"
        );
        assert_eq!(
            read["Description"],
            match row.description {
                Some(sentence) => json!(sentence),
                None => Value::Null,
            },
            "case {case}: expected the sentence published under this code, got {read}"
        );
        match row.period {
            Some((value, unit)) => assert_eq!(
                read["Period"],
                json!({"PeriodValue": value, "PeriodUnit": unit}),
                "case {case}: expected the published window, got {read}"
            ),
            None => assert!(
                read.get("Period").is_none_or(Value::is_null),
                "case {case}: this quota is published over no window, got {read}"
            ),
        }
        match &row.metric {
            Some(metric) => assert_eq!(
                read["UsageMetric"],
                metric.published(),
                "case {case}: expected the series usage of this quota is published under, \
                 got {read}"
            ),
            None => assert!(
                read.get("UsageMetric").is_none_or(Value::is_null),
                "case {case}: this quota publishes no usage metric, got {read}"
            ),
        }

        let applied = caller.ok("GetServiceQuota", pair).await["Quota"].clone();
        assert_eq!(
            (
                applied["QuotaName"].clone(),
                applied["Value"].clone(),
                applied["Description"].clone(),
            ),
            (
                json!(row.quota_name),
                json!(row.value),
                read["Description"].clone(),
            ),
            "case {case}: the applied read resolves the same quota at its default value, \
             got {applied}"
        );
    }
}

/// Over the WHOLE AWS AppConfig catalog: every row carries the sentence this service
/// publishes for its plane, and a sentence belongs to one plane.
#[tokio::test]
async fn every_appconfig_row_publishes_its_own_sentence() {
    let engine = emulator();
    let caller = client(&engine, "ap-northeast-1");

    let catalog = default_quotas_by_code(&caller, "appconfig").await;
    let mut sentences: BTreeSet<&str> = BTreeSet::new();
    for (code, quota) in &catalog {
        let case = format!("appconfig/{code}");
        let sentence = quota["Description"].as_str().unwrap_or_else(|| {
            panic!("case {case}: this service publishes a sentence for every row: {quota}")
        });
        assert!(
            !sentence.trim().is_empty(),
            "case {case}: a published sentence states what the limit governs, got \
             {sentence:?}"
        );
        assert!(
            sentences.insert(sentence),
            "case {case}: a sentence belongs to one plane, got {sentence:?} twice in \
             {catalog:?}"
        );
    }
    assert!(
        catalog.len() >= 8,
        "case appconfig: the service publishes its whole catalog, got {}",
        catalog.len()
    );
}

/// Over the WHOLE Amazon Athena catalog: every per-API replenishment row carries the
/// token-bucket sentence of ITS OWN API, and one API's rate is published under one code.
#[tokio::test]
async fn every_athena_replenishment_row_states_its_own_token_bucket() {
    let engine = emulator();
    let caller = client(&engine, "sa-east-1");

    let catalog = default_quotas_by_code(&caller, "athena").await;
    let mut rated: BTreeSet<&str> = BTreeSet::new();
    for (code, quota) in &catalog {
        let case = format!("athena/{code}");
        let name = quota["QuotaName"].as_str().unwrap_or_default();
        let Some(api) = name
            .strip_prefix("Replenishment rate of ")
            .and_then(|rest| rest.strip_suffix(" API calls"))
        else {
            continue;
        };
        assert!(
            rated.insert(api),
            "case {case}: one code publishes one API's rate, got {api:?} twice in {catalog:?}"
        );
        let sentence = quota["Description"].as_str().unwrap_or_else(|| {
            panic!("case {case}: this class carries the token-bucket sentence: {quota}")
        });
        assert_eq!(
            sentence,
            format!(
                "Maximum call rate per second for {api} API in this account in the current \
                 Region. For this API, the service adds tokens to your account at a fixed \
                 rate. One token allows you to make one API call. You accumulate tokens \
                 for an API up to a maximum of (Replenishment rate quota of the API * \
                 Burst multiplier quota of the API)"
            ),
            "case {case}: the sentence names this row's own API, got {sentence:?}"
        );
    }
    assert!(
        rated.len() >= 11,
        "case athena: the per-API rates are a class of rows, got {}",
        rated.len()
    );
}
