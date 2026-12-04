// SPDX-License-Identifier: CC0-1.0

//! That a row published under a `QuotaCode` carries the quota AWS publishes UNDER THAT
//! CODE — every member of it — read over the wire.
//!
//! The rule is asserted here as a CLASS invariant over whole catalogs rather than row by
//! row, so it holds for the rows these services publish today and for any row added to
//! them later:
//!
//! * Amazon Cognito User Pools throttles its API by CATEGORY, so EVERY row of
//!   `cognito-idp` whose name states a category's rate carries that category's own
//!   one-second window, that category's `AWS/Usage` call count, and the class sentence
//!   that matches the row's own `Adjustable` flag — the provisionable wording for a rate
//!   AWS lets an account provision within the quota, the shared-quota wording for a fixed
//!   one. A row of that service that states no rate carries neither window nor call count.
//! * Amazon Comprehend publishes a per-operation THROTTLE, so EVERY row of `comprehend`
//!   whose name states one carries the class sentence naming THAT operation and no window
//!   or metric block at all, while a row that counts resources carries no class sentence.
//! * A capacity plane and a throttle rate are different quotas, so a code AWS publishes a
//!   counted plane under answers that plane: the AWS Glue data-quality concurrency planes
//!   are asserted against each other rather than against one recorded row, and no row of
//!   that catalog carries the call rate a sourced binding displaced.
//!
//! Each row's own published facts — name, value, unit, adjustability, sentence, window,
//! metric, context and ARN — are asserted through `GetAWSDefaultServiceQuota`,
//! `GetServiceQuota` and the listing by `recorded_default_catalog_rows.rs`'s `assert_row`,
//! over the table that suite owns, so the row data has ONE home; this suite drives it for
//! `cognito-idp` at a Region neither suite reads it at.
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`, `codes_publishing`) is the
//! one `quota_workflow.rs` owns, and the Cognito category sentence is the one
//! `cognito_user_pool_default_quotas.rs` owns, so the class's wording has one home.

use serde_json::{json, Value};

use crate::cognito_user_pool_default_quotas::category_sentence;
use crate::quota_workflow::{client, codes_publishing, default_quotas_by_code, emulator};
use crate::recorded_default_catalog_rows::{assert_row, rows_of};

/// The `AWS/Usage` `Service` dimension Amazon Cognito User Pools publishes its call counts
/// under.
const COGNITO_USAGE_SERVICE: &str = "Cognito User Pool";

/// The category a `cognito-idp` row's name states the rate of, for a row that states one:
/// `Rate of <Category> requests`, with the account plane spelled out in the name where AWS
/// serves the category's rate for the whole account.
fn category_of(quota_name: &str) -> Option<&str> {
    quota_name
        .strip_prefix("Rate of ")?
        .strip_suffix(" requests")
        .or_else(|| {
            quota_name
                .strip_prefix("Rate of ")?
                .strip_suffix(" requests per account")
        })
}

/// The operation an Amazon Comprehend THROTTLE row's name states the rate of.
fn throttled_operation(quota_name: &str) -> Option<&str> {
    quota_name.strip_suffix(" throttle limit in transactions per second")
}

/// RULE: every category rate `cognito-idp` publishes carries that category's own window,
/// call count and class sentence, and a row of that service that is not a rate carries
/// neither a window nor a call count.
#[tokio::test]
async fn every_cognito_user_pool_category_rate_carries_its_own_class_facts() {
    let engine = emulator();
    let caller = client(&engine, "eu-west-2");

    let catalog = default_quotas_by_code(&caller, "cognito-idp").await;
    let mut rates = 0_usize;
    let mut counts = 0_usize;

    for (code, quota) in &catalog {
        let case = format!("cognito-idp/{code}");
        let name = quota["QuotaName"].as_str().unwrap_or_default();
        let Some(category) = category_of(name) else {
            counts += 1;
            assert!(
                quota.get("Period").is_none_or(Value::is_null)
                    && quota.get("UsageMetric").is_none_or(Value::is_null),
                "case {case}: a row that states no rate is published over no window and with no \
                 call count, got {quota}"
            );
            continue;
        };
        rates += 1;
        let adjustable = quota["Adjustable"].as_bool().unwrap_or_default();
        assert_eq!(
            quota["Description"],
            json!(category_sentence(category, adjustable)),
            "case {case}: expected the class sentence for category {category:?} at \
             Adjustable={adjustable}, got {quota}"
        );
        assert_eq!(
            quota["Period"],
            json!({"PeriodValue": 1, "PeriodUnit": "SECOND"}),
            "case {case}: a category rate is published over a one-second window, got {quota}"
        );
        assert_eq!(
            quota["UsageMetric"],
            json!({
                "MetricNamespace": "AWS/Usage",
                "MetricName": "CallCount",
                "MetricStatisticRecommendation": "Sum",
                "MetricDimensions": {
                    "Service": COGNITO_USAGE_SERVICE,
                    "Class": "None",
                    "Resource": category,
                    "Type": "API",
                },
            }),
            "case {case}: a category rate is metered by that category's call count, got {quota}"
        );
        assert!(
            quota["Value"].as_f64().unwrap_or_default() > 0.0,
            "case {case}: a published rate is a positive number of requests per second, got \
             {quota}"
        );
    }

    // Both branches of the rule are driven by the catalog: the categories AWS serves per
    // user pool and for the whole account, adjustable and fixed, beside the service's
    // resource counts.
    assert!(
        rates >= 9 && counts >= 2,
        "case cognito-idp: the rule must be asserted over the rates AND the counts of the \
         catalog, got {rates} rates and {counts} counts"
    );
    for plane in ["", " per account"] {
        assert!(
            catalog
                .values()
                .any(|quota| quota["QuotaName"]
                    .as_str()
                    .is_some_and(|name| name.ends_with(&format!("requests{plane}")))),
            "case cognito-idp: the catalog must publish a category rate on the{plane} plane"
        );
    }
    for adjustable in [true, false] {
        assert!(
            catalog.values().any(|quota| category_of(
                quota["QuotaName"].as_str().unwrap_or_default()
            )
            .is_some()
                && quota["Adjustable"] == json!(adjustable)),
            "case cognito-idp: the rule must be asserted on a category rate published as \
             Adjustable={adjustable}"
        );
    }
}

/// RULE: every per-operation throttle `comprehend` publishes carries the class sentence
/// naming THAT operation, with no window and no metric; a row of that service that counts
/// resources carries no class sentence.
#[tokio::test]
async fn every_comprehend_throttle_names_its_own_operation() {
    let engine = emulator();
    let caller = client(&engine, "sa-east-1");

    let catalog = default_quotas_by_code(&caller, "comprehend").await;
    let mut throttles = 0_usize;
    let mut others = 0_usize;

    for (code, quota) in &catalog {
        let case = format!("comprehend/{code}");
        let name = quota["QuotaName"].as_str().unwrap_or_default();
        let served = quota["Description"].as_str();
        match throttled_operation(name) {
            Some(operation) => {
                throttles += 1;
                assert_eq!(
                    served,
                    Some(
                        format!(
                            "The maximum number of {operation} requests allowed per account per \
                             second, in the current Region"
                        )
                        .as_str()
                    ),
                    "case {case}: expected the throttle class sentence naming {operation:?}, got \
                     {quota}"
                );
                assert!(
                    quota.get("Period").is_none_or(Value::is_null)
                        && quota.get("UsageMetric").is_none_or(Value::is_null),
                    "case {case}: this service states the window in the quota's own name, so the \
                     row publishes neither a window nor a metric, got {quota}"
                );
            }
            None => {
                others += 1;
                assert!(
                    served.is_none_or(|sentence| !sentence.contains("requests allowed per account \
                                                                    per second")),
                    "case {case}: a row that is not a throttle must not carry the throttle \
                     class's sentence, got {quota}"
                );
            }
        }
    }

    assert!(
        throttles >= 6 && others >= 3,
        "case comprehend: the rule must be asserted over the throttles AND the rows that are \
         not throttles, got {throttles} and {others}"
    );
}

/// RULE: a code AWS publishes a counted CONCURRENCY plane under answers that plane — the
/// two AWS Glue data-quality planes are published as counts of the runs an account may
/// have in flight, under codes of their own, and the call rate a sourced binding displaced
/// is published under no code at all.
#[tokio::test]
async fn the_glue_data_quality_concurrency_planes_are_published_as_counts() {
    let engine = emulator();
    let caller = client(&engine, "us-east-1");

    let catalog = default_quotas_by_code(&caller, "glue").await;

    // The class: the runs of a data quality ruleset an account may have going at once, one
    // row per kind of run, each a COUNT rather than a rate.
    let planes = [
        ("L-ACAC12B6", "recommendation"),
        ("L-C3952F6C", "evaluation"),
    ];
    let mut values: Vec<f64> = Vec::new();
    for (code, kind) in planes {
        let case = format!("glue/{code}");
        let quota = catalog
            .get(code)
            .unwrap_or_else(|| panic!("case {case}: the catalog must publish this code"));
        assert_eq!(
            quota["QuotaName"],
            json!(format!(
                "Max concurrent data quality ruleset {kind} runs per account"
            )),
            "case {case}: expected the {kind}-run plane of the account, got {quota}"
        );
        // The two rows of the class agree on the facts the class fixes. The EVALUATION
        // plane's figure is the one the recorded listing states under its code; the
        // RECOMMENDATION plane's own figure and sentence no source available here states,
        // so what is pinned for it is the acknowledged class fallback the row is built with
        // (`src/state/quota_rows.rs`) rather than a verified published fact — it is
        // replaced the moment that plane's own figure can be sourced.
        assert_eq!(
            quota["Description"],
            json!(format!(
                "The maximum number of concurrent data quality ruleset {kind} runs in your \
                 account."
            )),
            "case {case}: expected the sentence this service publishes for the class, got {quota}"
        );
        // Whatever its figure, the row published under the code is that PLANE and not a
        // request rate: the fault this pins is a code answering a per-API throttle, which
        // a name of the rate form and a window would show.
        let name = quota["QuotaName"].as_str().unwrap_or_default();
        assert!(
            !name.starts_with("Rate of") && !name.contains("transactions per second"),
            "case {case}: this code publishes a counted plane, not a request rate, got {quota}"
        );
        assert!(
            quota.get("Period").is_none_or(Value::is_null)
                && quota.get("UsageMetric").is_none_or(Value::is_null),
            "case {case}: a counted concurrency plane is published over no window and with no \
             call count, got {quota}"
        );
        assert_eq!(
            (quota["Unit"].clone(), quota["Adjustable"].clone()),
            (json!("None"), json!(true)),
            "case {case}: this service publishes its counted account planes as adjustable counts, \
             got {quota}"
        );
        values.push(quota["Value"].as_f64().unwrap_or_default());

        // The plane is published under THAT code and no other, so a client resolving it by
        // code reads one record.
        let claimants = codes_publishing(&catalog, quota["QuotaName"].as_str().unwrap_or_default());
        assert_eq!(
            claimants,
            vec![&code.to_string()],
            "case {case}: the plane is published under exactly one code, got {claimants:?}"
        );

        // And the code-keyed single read answers the same record the listing carries.
        let read = caller
            .ok(
                "GetAWSDefaultServiceQuota",
                json!({"ServiceCode": "glue", "QuotaCode": code}),
            )
            .await["Quota"]
            .clone();
        assert_eq!(
            &read, quota,
            "case {case}: the single read must answer the record the listing carries, got {read}"
        );
    }
    assert_eq!(
        values[0], values[1],
        "case glue data-quality class: the recommendation plane carries the limit of its own \
         class, which is the acknowledged fallback for a figure no source states, got {values:?}"
    );

    // The call rate a sourced binding displaced names no code of this catalog, so it is
    // published under none rather than under the plane's code.
    for displaced in ["Rate of CreateCrawler requests", "Rate of GetJob requests"] {
        let claimants = codes_publishing(&catalog, displaced);
        assert!(
            claimants.is_empty(),
            "case glue {displaced:?}: a rate whose own code no source states is published under \
             none, got {claimants:?}"
        );
    }
}

/// Every published row of Amazon Cognito User Pools reports its own facts at a Region the
/// suites that own the row table do not read it at: what travels with a `QuotaCode` is the
/// quota, not the call that read it.
#[tokio::test]
async fn a_cognito_user_pool_row_reports_the_same_facts_at_another_endpoint() {
    let engine = emulator();
    let region = "ap-southeast-2";
    let caller = client(&engine, region);

    let mut checked = 0_usize;
    for row in rows_of(&["cognito-idp"]) {
        assert_row(&caller, region, row).await;
        checked += 1;
    }

    assert!(
        checked >= 11,
        "case cognito-idp: the rule must be asserted over every row the catalog publishes, got \
         {checked}"
    );
}
