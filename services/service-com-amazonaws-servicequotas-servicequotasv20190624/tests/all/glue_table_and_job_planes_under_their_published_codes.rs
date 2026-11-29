// SPDX-License-Identifier: CC0-1.0

//! The `glue` codes whose published quota is a TABLE, JOB, DEVELOPMENT-ENDPOINT or
//! TAG-EXPRESSION plane.
//!
//! THE RULE: a row published under a `QuotaCode` carries the `QuotaName`, `Value`, `Unit`,
//! `Adjustable`, `GlobalQuota`, `Period`, `UsageMetric` and `Description` of the quota the
//! service publishes UNDER THAT CODE — the service's own wording, never a paraphrase and
//! never a neighbouring quota's — so a code whose published quota is a COUNTED plane carries
//! that plane's limit over no window and with no call-count metric, and the per-API request
//! rate the catalog had served under it, whose own code no source states, is published under
//! no code at all.
//!
//! The table spans what the rule generalises over rather than repeating one row: a plane
//! counted per TABLE, per DATABASE, per JOB, per DEVELOPMENT ENDPOINT and per ACCOUNT; rows
//! that displaced a per-API request rate beside one that displaced a counted plane and one
//! that keeps the plane it carried and corrects only its LIMIT; a sentence published with a
//! closing period beside one the service publishes without one; and values from 50 to
//! 200,000. It includes codes this catalog was not filed about (`L-5E4153CA`, `L-2C3F5401`)
//! so the rule is asserted beyond the cited cases.
//!
//! Each row is read BOTH through `ListAWSDefaultServiceQuotas` and through
//! `GetAWSDefaultServiceQuota`, and driven through `RequestServiceQuotaIncrease`, because
//! the code is the only key those calls take. The harness (`client`, `emulator`,
//! `default_quotas_by_code`) is the one `quota_workflow.rs` owns.

use serde_json::{json, Value};

use crate::quota_workflow::{client, default_quotas_by_code, emulator};

/// One row of the `glue` catalog, as the service publishes it under its own code.
struct Row {
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    description: &'static str,
}

/// The rows this suite pins.
///
/// SOURCE: the recorded `ListAWSDefaultServiceQuotas` response of `glue`, which states the
/// quota published under each of these codes together with that quota's name, limit and
/// sentence: `L-071ABE08` the table versions of ONE table ('Max table versions per table',
/// 100,000), `L-B8497671` the tables of ONE DATABASE ('Max tables per database', 200,000),
/// `L-F574AED9` the job runs ONE JOB may have running at once ('Max concurrent job runs per
/// job', 4000), `L-76EC689B` the data processing units of ONE DEVELOPMENT ENDPOINT ('Max
/// DPUs per dev endpoint', 50), `L-EAC30D24` the account's named tag expressions (25,000),
/// `L-5E4153CA` the job runs the ACCOUNT may have running at once (2000) and `L-2C3F5401`
/// the partitions of one table, whose limit the "AWS Glue endpoints and quotas" table of the
/// AWS General Reference publishes.
const ROWS: &[Row] = &[
    // The two planes of the Data Catalog's tables: the versions ONE TABLE may hold, and the
    // tables ONE DATABASE may hold. Each carries its own code, so neither borrows the
    // other's name, limit or sentence.
    Row {
        quota_code: "L-071ABE08",
        quota_name: "Max table versions per table",
        value: 100_000.0,
        description: "The maximum number of table versions per table.",
    },
    Row {
        quota_code: "L-B8497671",
        quota_name: "Max tables per database",
        value: 200_000.0,
        description: "The maximum number of tables per database.",
    },
    // The two job-concurrency planes, counted per JOB and per ACCOUNT.
    Row {
        quota_code: "L-F574AED9",
        quota_name: "Max concurrent job runs per job",
        value: 4000.0,
        description: "The maximum number of concurrent job runs for a job.",
    },
    Row {
        quota_code: "L-5E4153CA",
        quota_name: "Max concurrent job runs per account",
        value: 2000.0,
        description: "The maximum number of concurrent job runs in your account.",
    },
    // A compute plane counted per DEVELOPMENT ENDPOINT rather than per account.
    Row {
        quota_code: "L-76EC689B",
        quota_name: "Max DPUs per dev endpoint",
        value: 50.0,
        description: "The maximum number of DPUs in your development endpoint.",
    },
    // The account's named tag expressions: a row whose name and sentence this catalog
    // already carried — the sentence published WITHOUT a closing period — and whose LIMIT
    // the recorded listing states.
    Row {
        quota_code: "L-EAC30D24",
        quota_name: "Max Named Tag Expressions",
        value: 25_000.0,
        description: "The maximum number of named tag expression allowed per account",
    },
    // A per-table plane the catalog already published under its own code, read here so the
    // rule is asserted over a row this fix did not touch as well.
    Row {
        quota_code: "L-2C3F5401",
        quota_name: "Max partitions per table",
        value: 10_000_000.0,
        description: "The maximum number of partitions per table.",
    },
];

/// The per-API request rates these bindings DISPLACED, and the names the catalog had served
/// the displaced planes under: each names no `QuotaCode` any source available here states,
/// so it is published under no code of the service at all rather than under a neighbour's.
const DISPLACED_QUOTA_NAMES: &[&str] = &[
    "Rate of GetDatabases requests",
    "Rate of UpdateDatabase requests",
    "Tables per database",
    "Table versions per table",
];

/// Every pinned row carries the quota published under its own code — a counted plane, so
/// over no window and with no call-count metric — through the listing, through the
/// code-keyed default read and through the applied read alike.
#[tokio::test]
async fn a_glue_table_or_job_plane_carries_the_facts_published_under_its_code() {
    let engine = emulator();
    let caller = client(&engine, "eu-central-1");

    let catalog = default_quotas_by_code(&caller, "glue").await;
    for row in ROWS {
        let case = format!("glue/{}", row.quota_code);
        let pair = json!({"ServiceCode": "glue", "QuotaCode": row.quota_code});
        let listed = catalog.get(row.quota_code).unwrap_or_else(|| {
            panic!(
                "case {case}: expected the code to be published, got the codes {:?}",
                catalog.keys().collect::<Vec<_>>()
            )
        });
        let read = caller.ok("GetAWSDefaultServiceQuota", pair.clone()).await["Quota"].clone();
        assert_eq!(
            &read, listed,
            "case {case}: the listing carries the record the single read returns, got {read} \
             and {listed}"
        );

        assert_eq!(
            read["QuotaName"],
            json!(row.quota_name),
            "case {case}: expected the quota name published under this code, {:?}, got {:?}",
            row.quota_name,
            read["QuotaName"]
        );
        assert_eq!(
            read["Description"],
            json!(row.description),
            "case {case}: expected the sentence published under this code, {:?}, got {:?}",
            row.description,
            read["Description"]
        );
        assert_eq!(
            read["Value"].as_f64(),
            Some(row.value),
            "case {case}: expected the limit published under this code, {}, got {:?}",
            row.value,
            read["Value"]
        );
        assert_eq!(
            read["Unit"],
            json!("None"),
            "case {case}: a counted plane is published in no unit of measure, got {:?}",
            read["Unit"]
        );
        assert_eq!(
            read["Adjustable"],
            json!(true),
            "case {case}: expected the published adjustability, got {:?}",
            read["Adjustable"]
        );
        assert_eq!(
            read["GlobalQuota"],
            json!(false),
            "case {case}: these quotas are counted per Region, got {:?}",
            read["GlobalQuota"]
        );
        // A counted plane is not a throttle: it is published over no window and metered by
        // no API's call count, which is what tells it apart from the rate row this code
        // had carried.
        assert!(
            read.get("Period").is_none_or(Value::is_null),
            "case {case}: a counted plane is published over no window, got {:?}",
            read["Period"]
        );
        assert!(
            read.get("UsageMetric").is_none_or(Value::is_null),
            "case {case}: a counted plane publishes no call-count metric, got {:?}",
            read["UsageMetric"]
        );

        // The applied plane is keyed on the same code, and an increase is minted against
        // the quota published under it: the code is what a client acts on.
        let applied = caller.ok("GetServiceQuota", pair.clone()).await["Quota"].clone();
        assert_eq!(
            (applied["QuotaName"].clone(), applied["Value"].as_f64()),
            (json!(row.quota_name), Some(row.value)),
            "case {case}: the applied read resolves the same quota at its default value, got \
             {applied}"
        );

        let mut increase = pair.clone();
        increase["DesiredValue"] = json!(row.value * 2.0);
        let requested =
            caller.ok("RequestServiceQuotaIncrease", increase).await["RequestedQuota"].clone();
        assert_eq!(
            (
                requested["QuotaCode"].clone(),
                requested["QuotaName"].clone(),
                requested["DesiredValue"].as_f64(),
            ),
            (
                json!(row.quota_code),
                json!(row.quota_name),
                Some(row.value * 2.0)
            ),
            "case {case}: an increase is minted against the quota published under the code it \
             names, got {requested}"
        );

        let after = caller.ok("GetAWSDefaultServiceQuota", pair).await["Quota"].clone();
        assert_eq!(
            &after, listed,
            "case {case}: the published default is unchanged by a request, got {after}"
        );
    }
}

/// A quota whose own `QuotaCode` no source states is published under NO code: neither the
/// displaced request rates nor the names this catalog had served the rebound planes under
/// appear anywhere in the catalog, and every pinned plane is published under exactly one
/// code.
#[tokio::test]
async fn a_displaced_glue_rate_or_name_is_published_under_no_code() {
    let engine = emulator();
    let caller = client(&engine, "ap-southeast-2");

    let catalog = default_quotas_by_code(&caller, "glue").await;
    for name in DISPLACED_QUOTA_NAMES {
        let carried: Vec<&String> = catalog
            .iter()
            .filter(|(_, quota)| quota["QuotaName"] == json!(name))
            .map(|(code, _)| code)
            .collect();
        assert!(
            carried.is_empty(),
            "case glue/{name:?}: a quota whose own code no source states is published under \
             no code, got it under {carried:?}"
        );
    }

    for row in ROWS {
        let carried: Vec<&String> = catalog
            .iter()
            .filter(|(_, quota)| quota["QuotaName"] == json!(row.quota_name))
            .map(|(code, _)| code)
            .collect();
        assert_eq!(
            carried,
            vec![&row.quota_code.to_string()],
            "case glue/{}: this plane is published under one code only, got it under \
             {carried:?}",
            row.quota_name
        );
    }
}
