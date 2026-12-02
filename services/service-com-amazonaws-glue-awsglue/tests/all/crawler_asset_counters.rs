// SPDX-License-Identifier: CC0-1.0

//! The ASSET counters `GetCrawlerMetrics` reports beside the table counters.
//!
//! RULE: every `CrawlerMetrics` entry reports the catalog objects the crawler's last finished
//! crawl wrote, as the asset counters `AssetsCreated`, `AssetsUpdated` and `AssetsDeleted`
//! beside the table counters `TablesCreated`, `TablesUpdated` and `TablesDeleted` — always
//! present and always a number, so a client reading the wider counters never reads nothing.
//! A crawl of this service catalogues its targets as TABLES and writes no other kind of
//! catalog object, so the assets one wrote are those tables; a crawler none of whose crawls
//! has finished wrote nothing and reports zero.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The tables below differ along what the rule generalises over: how many crawlers the
//! request asks about, whether a crawler has finished a crawl at all, and how many tables
//! the crawl that finished wrote.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::crawler_runs::{
    already_past, emulator_with_s3, given_crawler_over, given_database, set_due_instant, stage,
    DATABASE,
};
use crate::wire::ok;

/// The asset counters, beside the table counters each of them is the wider reading of.
const ASSET_COUNTERS: [&str; 3] = ["AssetsCreated", "AssetsUpdated", "AssetsDeleted"];
const TABLE_COUNTERS: [&str; 3] = ["TablesCreated", "TablesUpdated", "TablesDeleted"];

/// The metrics of the crawlers `names` selects, in the order the service reported them.
async fn metrics_of(router: &MultiServiceRouter, names: &[&str]) -> Vec<Value> {
    let body = ok(
        router,
        "GetCrawlerMetrics",
        &json!({ "CrawlerNameList": names }),
    )
    .await;
    body.get("CrawlerMetricsList")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("GetCrawlerMetrics must report a CrawlerMetricsList, got {body}"))
        .clone()
}

/// One counter of one metric, which must be PRESENT: the service reports a number for each
/// of them whatever the crawler has done.
fn counter(case: &str, metric: &Value, member: &str) -> i64 {
    metric
        .get(member)
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} number, got {metric}"))
}

/// A crawler that has finished no crawl reports every asset counter, and each of them is
/// zero — it has written nothing to count.
///
/// The rows differ along how many crawlers the request asks about, so the rule is asserted
/// per entry of the list and not only on a single-entry answer. The recorded reference case —
/// one crawler, asked about by name, that has not run — is the first row.
#[tokio::test]
async fn a_crawler_that_has_not_crawled_reports_zero_assets() {
    let (router, _engine) = emulator_with_s3();
    given_database(&router, DATABASE).await;
    for name in ["asset-alpha", "asset-beta", "asset-gamma"] {
        given_crawler_over(
            &router,
            name,
            json!([{ "Path": format!("s3://assets-bucket/{name}/") }]),
            json!({}),
        )
        .await;
    }

    // (case, the names the request selects)
    let rows: &[(&str, &[&str])] = &[
        ("one crawler", &["asset-alpha"]),
        ("two crawlers", &["asset-alpha", "asset-beta"]),
        (
            "every stored crawler",
            &["asset-alpha", "asset-beta", "asset-gamma"],
        ),
    ];

    for (case, names) in rows {
        let metrics = metrics_of(&router, names).await;
        assert_eq!(
            metrics.len(),
            names.len(),
            "case {case:?}: expected one metric per selected crawler, got {metrics:?}"
        );
        for metric in &metrics {
            for member in ASSET_COUNTERS {
                let actual = counter(case, metric, member);
                assert_eq!(
                    actual, 0,
                    "case {case:?}: a crawler that has finished no crawl wrote nothing, so \
                     expected {member} 0, got {actual} in {metric}"
                );
            }
        }
    }
}

/// One row of the finished-crawl table: the case, the objects staged under the crawler's
/// target, and how many tables the crawl writes out of them.
type CrawlCase<'row> = (&'row str, &'row [(&'row str, &'row str)], i64);

/// Once a crawl has FINISHED, the asset counters report the catalog objects it wrote — the
/// same objects the table counters report, because a crawl of this service writes tables and
/// nothing else.
///
/// The rows differ along how many tables the crawl that finished wrote, which is what the
/// counters generalise over: one target, and several targets grouped into several tables.
#[tokio::test]
async fn a_finished_crawl_reports_the_objects_it_wrote_as_assets() {
    // (case, the objects staged under the crawler's target, how many tables the crawl writes)
    let rows: &[CrawlCase<'_>] = &[
        (
            "one table",
            &[("orders/dt=2024-01-01/part-0.csv", "id,total\n1,10\n")],
            1,
        ),
        (
            "two tables",
            &[
                ("orders/dt=2024-01-01/part-0.csv", "id,total\n1,10\n"),
                ("returns/dt=2024-01-01/part-0.csv", "id,reason\n1,late\n"),
            ],
            2,
        ),
    ];

    for (index, (case, objects, expected)) in rows.iter().enumerate() {
        let (router, engine) = emulator_with_s3();
        given_database(&router, DATABASE).await;
        let bucket = format!("asset-counter-{index}");
        stage(&router, &bucket, objects).await;
        let name = format!("asset-crawler-{index}");
        given_crawler_over(
            &router,
            &name,
            json!([{ "Path": format!("s3://{bucket}/") }]),
            json!({}),
        )
        .await;

        ok(&router, "StartCrawler", &json!({ "Name": name })).await;
        // The finish the clock owes the crawl is made due rather than waited for.
        set_due_instant(&engine, already_past());

        let metrics = metrics_of(&router, &[name.as_str()]).await;
        let metric = metrics
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: the crawler's metrics must be reported"));
        for (assets, tables) in ASSET_COUNTERS.iter().zip(TABLE_COUNTERS.iter()) {
            let reported_assets = counter(case, metric, assets);
            let reported_tables = counter(case, metric, tables);
            assert_eq!(
                reported_assets, reported_tables,
                "case {case:?}: the crawl wrote only tables, so expected {assets} to be the \
                 {tables} count {reported_tables}, got {reported_assets} in {metric}"
            );
        }
        let created = counter(case, metric, "AssetsCreated");
        assert_eq!(
            created, *expected,
            "case {case:?}: expected the crawl to report {expected} created asset(s), got \
             {created} in {metric}"
        );
        for member in ["AssetsUpdated", "AssetsDeleted"] {
            let actual = counter(case, metric, member);
            assert_eq!(
                actual, 0,
                "case {case:?}: a first crawl updated and deleted nothing, so expected \
                 {member} 0, got {actual} in {metric}"
            );
        }
    }
}
