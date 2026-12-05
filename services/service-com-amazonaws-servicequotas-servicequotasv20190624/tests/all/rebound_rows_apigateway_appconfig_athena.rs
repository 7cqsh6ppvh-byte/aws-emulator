// SPDX-License-Identifier: CC0-1.0

//! The rows the `apigateway`, `appconfig` and `athena` default-quota catalogs publish under
//! the codes a recorded listing of those service codes states a quota, a member or a
//! sentence for.
//!
//! THE RULE: every member of a published default-quota row — `QuotaName`, `Value`, `Unit`,
//! `Adjustable`, `Description`, `Period` and `UsageMetric` — belongs to the ONE quota the
//! row's own `QuotaCode` publishes, and is served whole: a sentence reaches the client with
//! every clause it is published with, and a quota published as a RATE carries both the
//! window it is measured over and the series its usage is read from.
//!
//! The table below pins, field for field, the rows whose binding, adjustability or sentence
//! a source available here states, and it spans what the rule generalises over rather than
//! repeating one response: three service codes; counted planes beside a per-API rate, a size
//! and a length; `Unit` `None` beside kilobytes; adjustable rows beside fixed ones; defaults
//! from 4 to 2,048; rows published over no window, over one second and over an hour; no
//! usage series beside an `AWS/Usage` `CallCount` and a `ResourceCount`; and sentences in
//! each voice these services publish — none at all, the counted-plane phrase, the per-API
//! token-bucket form and a resource sentence closed with the guidance clauses AWS appends.
//!
//! The tests after the table assert the rule past those rows: the adjustability a listing
//! states for a code holds for that code either way round, a sentence reaches the listing,
//! the single default read and both applied readers byte for byte, and every rate row of
//! these catalogs is measured over its own window by the series of its own API.
//!
//! SOURCE for every expectation: AWS's published Service Quotas data for that service code,
//! and the recorded `ListAWSDefaultServiceQuotas` response of that code for which
//! `QuotaCode` publishes which quota and for the text, window, series, limit and
//! adjustability of the rows and members it states. A member no source available here states
//! is pinned nowhere.
//!
//! The harness (`client`, `emulator`, `default_quotas`, `default_quotas_by_code`,
//! `walk_pages`) is the one `quota_workflow.rs` owns.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::quota_workflow::{
    call_count, client, default_quotas, default_quotas_by_code, emulator, resource_count,
    walk_pages, Client, Metric,
};

/// The catalogs this suite walks.
const SERVICE_CODES: &[&str] = &["apigateway", "appconfig", "athena"];

/// The sentence Amazon Athena publishes for a per-API REPLENISHMENT-RATE row, which names
/// the ONE API whose token bucket that row's rate fills.
///
/// It is stated as a macro so a `const` row can carry it.
macro_rules! replenishment_rate_sentence {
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

/// One published row, as the rule says it has to be served.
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
    // apigateway — the account's custom domain names, the usage plans of ONE API key and
    // the result size of an AWS Lambda authorizer, under the codes the recorded listing
    // binds them to, beside the stage-variable NAME length displaced onto the code the
    // usage-plan binding vacated, at the adjustability that listing states for it.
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
    Row {
        service_code: "apigateway",
        quota_code: "L-65B5C802",
        quota_name: "Stage Variable Name Length",
        value: 64.0,
        unit: "None",
        adjustable: true,
        description: None,
        period: None,
        metric: None,
    },
    // The subnets of a V2 VPC link, with the sentence the listing states for the plane: the
    // counted-plane phrase this service words for the account and the current Region.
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
    // appconfig — the two planes with a numeric ceiling, each with the WHOLE sentence this
    // service publishes for it: the ceiling, and then the guidance clauses AWS closes it
    // with. The configuration-profile plane beside them is of the metered resource class and
    // closes its sentence the same way.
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
        quota_code: "L-FA210A1F",
        quota_name: "Maximum number of configuration profiles per application",
        value: 100.0,
        unit: "None",
        adjustable: true,
        description: Some(
            "A configuration profile contains metadata about a particular set of \
             configuration data used by your application. To reduce the number of \
             configuration profiles required per application, split configuration profiles \
             across multiple applications. Limit increase requests will be automatically \
             approved for values less than or equal to 500.",
        ),
        period: Some((1, "HOUR")),
        metric: Some(resource_count(
            "AWS AppConfig",
            "ConfigurationProfilesPerApplication",
        )),
    },
    // athena — the StartQueryExecution rate under the code the recorded listing binds it to,
    // at the rate it states for that code and with the window and series of its class; the
    // on-demand DPUs of an account, which it publishes over no window at all; and the two
    // rows the bindings left to fill: the rate under the code that listing publishes a
    // windowed, metered row for, and the Region's data catalogs under the code the
    // StartQueryExecution binding vacated.
    Row {
        service_code: "athena",
        quota_code: "L-4FF11DD3",
        quota_name: "Replenishment rate of StartQueryExecution API calls",
        value: 100.0,
        unit: "None",
        adjustable: true,
        description: Some(replenishment_rate_sentence!("StartQueryExecution")),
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
        quota_code: "L-B13EED8E",
        quota_name: "Replenishment rate of ListQueryExecutions API calls",
        value: 20.0,
        unit: "None",
        adjustable: true,
        description: Some(replenishment_rate_sentence!("ListQueryExecutions")),
        period: Some((1, "SECOND")),
        metric: Some(call_count("Athena", "ListQueryExecutions")),
    },
    Row {
        service_code: "athena",
        quota_code: "L-E80DC288",
        quota_name: "Data catalogs per Region",
        value: 1000.0,
        unit: "None",
        adjustable: true,
        description: None,
        period: None,
        metric: None,
    },
];

/// The ADJUSTABILITY the recorded listing of `apigateway` states for a code whose quota it
/// names no plane for: a member of the row that code publishes, which holds whichever plane
/// the row carries.
///
/// The rows differ in both directions — a code published as adjustable beside codes
/// published as fixed — so the pinning is of the stated member rather than of this catalog's
/// default for a counted plane.
const PUBLISHED_ADJUSTABILITY: &[(&str, bool)] = &[
    ("L-E8693075", true),
    ("L-3A613F94", false),
    ("L-45CC0E8B", false),
    ("L-60AC41CD", false),
    ("L-85120D8E", false),
    ("L-CDF5615A", false),
    ("L-E1465507", false),
    ("L-E9EEB922", false),
    ("L-FB4F0270", false),
];

/// The applied listing of `service_code`, walked to its end.
async fn applied_quotas(caller: &Client, service_code: &str) -> Vec<Value> {
    walk_pages(
        caller,
        "ListServiceQuotas",
        &json!({"ServiceCode": service_code}),
        "Quotas",
        None,
    )
    .await
}

/// Every pinned code publishes the quota its own code carries — name, limit, unit,
/// adjustability, window, series and sentence — through the listing and through the single
/// default read alike, and the applied plane resolves the same quota under it.
#[tokio::test]
async fn a_rebound_row_carries_the_quota_published_under_its_own_code() {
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

/// The adjustability a listing states for a code is the adjustability that code publishes,
/// either way round, and an adjustable code is one an increase request is accepted for while
/// a fixed one is refused.
#[tokio::test]
async fn the_adjustability_published_under_a_code_holds_for_that_code() {
    let engine = emulator();
    let caller = client(&engine, "us-east-2");

    let catalog = default_quotas_by_code(&caller, "apigateway").await;
    for (quota_code, adjustable) in PUBLISHED_ADJUSTABILITY {
        let case = format!("apigateway/{quota_code}");
        let row = catalog
            .get(*quota_code)
            .unwrap_or_else(|| panic!("case {case}: expected the code to be published"));
        assert_eq!(
            row["Adjustable"],
            json!(adjustable),
            "case {case}: expected the adjustability published under this code, got {row}"
        );

        let mut body = json!({"ServiceCode": "apigateway", "QuotaCode": quota_code});
        body["DesiredValue"] = json!(row["Value"].as_f64().unwrap_or_default() + 1.0);
        if *adjustable {
            let requested = caller.ok("RequestServiceQuotaIncrease", body).await
                ["RequestedQuota"]
                .clone();
            assert_eq!(
                (requested["QuotaCode"].clone(), requested["QuotaName"].clone()),
                (json!(quota_code), row["QuotaName"].clone()),
                "case {case}: the request is recorded against the quota asked for, got \
                 {requested}"
            );
        } else {
            let (status, message) = caller.refused("RequestServiceQuotaIncrease", body).await;
            assert_eq!(
                status, 400,
                "case {case}: a quota published as fixed takes no increase request, got \
                 {status} {message}"
            );
        }
    }
}

/// A published sentence reaches every reader WHOLE: the listing, the single default read and
/// both applied readers carry the same text, clause for clause, however many sentences it
/// runs to.
#[tokio::test]
async fn a_published_sentence_reaches_every_reader_whole() {
    let engine = emulator();
    let caller = client(&engine, "ap-northeast-1");

    // A sentence that runs past its first full stop is the case this rule turns on, so the
    // walk counts them and the assertion below holds the class is covered.
    let mut multi_clause = 0_usize;
    for service_code in SERVICE_CODES {
        let defaults = default_quotas(&caller, service_code).await;
        let applied: BTreeMap<String, Value> = applied_quotas(&caller, service_code)
            .await
            .into_iter()
            .map(|quota| {
                let code = quota["QuotaCode"].as_str().unwrap_or_default().to_string();
                (code, quota)
            })
            .collect();

        for quota in &defaults {
            let code = quota["QuotaCode"].as_str().unwrap_or_default();
            let case = format!("{service_code}/{code}");
            let pair = json!({"ServiceCode": service_code, "QuotaCode": code});
            let published = quota["Description"].clone();

            let read = caller.ok("GetAWSDefaultServiceQuota", pair.clone()).await["Quota"].clone();
            assert_eq!(
                read["Description"], published,
                "case {case}: the single default read carries the published sentence, got \
                 {read}"
            );
            let applied_read = caller.ok("GetServiceQuota", pair).await["Quota"].clone();
            assert_eq!(
                applied_read["Description"], published,
                "case {case}: the applied read carries the published sentence, got \
                 {applied_read}"
            );
            let applied_listed = applied
                .get(code)
                .unwrap_or_else(|| panic!("case {case}: the applied listing publishes the code"));
            assert_eq!(
                applied_listed["Description"], published,
                "case {case}: the applied listing carries the published sentence, got \
                 {applied_listed}"
            );

            if let Some(sentence) = published.as_str() {
                assert!(
                    !sentence.trim().is_empty(),
                    "case {case}: a published sentence states what the limit governs, got \
                     {sentence:?}"
                );
                if sentence.trim_end_matches('.').contains(". ") {
                    multi_clause += 1;
                }
            }
        }
    }
    assert!(
        multi_clause >= 3,
        "case catalog: these catalogs publish sentences that run past their first full \
         stop, got {multi_clause}"
    );
}

/// Every RATE row of these catalogs is published over its own window and metered by the
/// series of its own API, and every code of them resolves exactly one row whose name no
/// other row of the service borrows.
#[tokio::test]
async fn a_rate_row_carries_the_window_and_the_series_of_its_own_api() {
    let engine = emulator();
    let caller = client(&engine, "sa-east-1");

    let mut rated = 0_usize;
    for service_code in SERVICE_CODES {
        let catalog = default_quotas_by_code(&caller, service_code).await;
        let mut names: BTreeMap<&str, &String> = BTreeMap::new();
        let mut apis: BTreeSet<&str> = BTreeSet::new();
        for (code, quota) in &catalog {
            let case = format!("{service_code}/{code}");
            let name = quota["QuotaName"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: a row without a name: {quota}"));
            if let Some(first) = names.insert(name, code) {
                panic!(
                    "case {case}: a published name belongs to one quota, got {name:?} under \
                     {code} and under {first}"
                );
            }

            let Some(api) = name
                .strip_prefix("Replenishment rate of ")
                .and_then(|rest| rest.strip_suffix(" API calls"))
            else {
                continue;
            };
            assert!(
                apis.insert(api),
                "case {case}: one code publishes one API's rate, got {api:?} twice"
            );
            rated += 1;
            assert_eq!(
                quota["Period"],
                json!({"PeriodValue": 1, "PeriodUnit": "SECOND"}),
                "case {case}: a rate is published over the one-second window of its class, \
                 got {quota}"
            );
            assert_eq!(
                (
                    quota["UsageMetric"]["MetricNamespace"].clone(),
                    quota["UsageMetric"]["MetricName"].clone(),
                    quota["UsageMetric"]["MetricStatisticRecommendation"].clone(),
                    quota["UsageMetric"]["MetricDimensions"]["Resource"].clone(),
                    quota["UsageMetric"]["MetricDimensions"]["Type"].clone(),
                ),
                (
                    json!("AWS/Usage"),
                    json!("CallCount"),
                    json!("Sum"),
                    json!(api),
                    json!("API"),
                ),
                "case {case}: a rate is metered by the calls of its OWN API, got {quota}"
            );
        }
    }
    assert!(
        rated >= 11,
        "case athena: the per-API rates are a class of rows, got {rated}"
    );
}
