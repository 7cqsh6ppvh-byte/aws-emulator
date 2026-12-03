// SPDX-License-Identifier: CC0-1.0

//! The form a crawler's execution `Role` is REPORTED in, whichever form the write named it
//! by.
//!
//! RULE under test: **a write names a crawler's execution role by "the IAM role or Amazon
//! Resource Name (ARN) of an IAM role" (`CreateCrawler$Role`, `UpdateCrawler$Role`), so the
//! member admits two forms of the same thing; every read of the crawler reports the NAME IAM
//! holds that role under — the resource segment an IAM role ARN of THIS account carries after
//! its path — while a value that names no role of this account carries no name this service
//! may claim and is reported exactly as it was written.**
//!
//! Without it a client that compares a read-back `Role` against the role name it asked for
//! never matches, and code that recovers a name from the value gets a different string
//! depending on whether the crawler was written by name or by ARN.
//!
//! The rows differ along what the rule generalises over — the FORM of the value the write
//! carries: a bare name, an ARN of this account's role at the account root, the same under
//! the path a service role lives at, one under a deeper path, one whose account field is
//! empty (which names no OTHER account), an ARN of another account, and a value that merely
//! CONTAINS a `/` without being an ARN, which is a name and is not split. The same rows are
//! driven through the create and through the update, because both write the same member of
//! the same definition, and each read-back is taken from all three readers of a crawler
//! definition (`GetCrawler`, `GetCrawlers`, `BatchGetCrawlers`), which cannot disagree about
//! one record.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is the HTTP behaviour and not a direct call into a handler.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{emulator, ok, ACCOUNT_ID};

/// The Amazon S3 prefix every crawler here is given to crawl — the smallest input that
/// satisfies "at least one crawl target must be specified" (`CreateCrawler`).
const TARGET_PATH: &str = "s3://crawler-role-forms/data/";

/// An account id that is NOT this emulator's, for the row whose ARN names another account's
/// role. Twelve digits, as an account id is.
const OTHER_ACCOUNT: &str = "210987654321";

/// One row: the value the write carries in `Role`, and the value every read must report.
struct Row {
    case: &'static str,
    /// The segment this row's crawler names are built from, so no two rows collide.
    slug: &'static str,
    /// The `Role` the write states.
    written: String,
    /// The `Role` every read of that crawler must then report.
    reported: String,
}

/// The rows: every form the member admits, built from this emulator's own account id so no
/// row is pinned to one recorded account.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a bare role name",
            slug: "bare-name",
            written: "GlueCrawlerRole".to_string(),
            reported: "GlueCrawlerRole".to_string(),
        },
        Row {
            case: "an ARN of this account's role at the account root",
            slug: "root-arn",
            written: format!("arn:aws:iam::{ACCOUNT_ID}:role/GlueCrawlerRole"),
            reported: "GlueCrawlerRole".to_string(),
        },
        Row {
            case: "an ARN of this account's role under the service-role path",
            slug: "service-role-arn",
            written: format!(
                "arn:aws:iam::{ACCOUNT_ID}:role/service-role/AWSGlueServiceRole-crawl"
            ),
            reported: "AWSGlueServiceRole-crawl".to_string(),
        },
        Row {
            case: "an ARN of this account's role under a deeper path",
            slug: "deep-path-arn",
            written: format!("arn:aws:iam::{ACCOUNT_ID}:role/team/data/eu/CrawlerRole"),
            reported: "CrawlerRole".to_string(),
        },
        Row {
            case: "an ARN whose account field is empty, which names no other account",
            slug: "accountless-arn",
            written: "arn:aws:iam:::role/AccountlessCrawlerRole".to_string(),
            reported: "AccountlessCrawlerRole".to_string(),
        },
        Row {
            case: "an ARN of another account's role, which names no role of this account",
            slug: "foreign-arn",
            written: format!("arn:aws:iam::{OTHER_ACCOUNT}:role/ForeignCrawlerRole"),
            reported: format!("arn:aws:iam::{OTHER_ACCOUNT}:role/ForeignCrawlerRole"),
        },
        Row {
            case: "a value that is no ARN at all, so the slash in it is part of the name",
            slug: "slashed-name",
            written: "service-role/GlueCrawlerRole".to_string(),
            reported: "service-role/GlueCrawlerRole".to_string(),
        },
    ]
}

/// The `Crawler` structure `GetCrawler` reports for `name`.
async fn get_crawler(router: &MultiServiceRouter, name: &str) -> Value {
    let body = ok(router, "GetCrawler", &json!({ "Name": name })).await;
    body.get("Crawler")
        .cloned()
        .unwrap_or_else(|| panic!("GetCrawler must report a Crawler, got {body}"))
}

/// The `Role` each of the three readers of a crawler DEFINITION reports for `name`, keyed by
/// the operation that answered it: one record cannot be reported two ways.
async fn reported_roles(
    case: &str,
    router: &MultiServiceRouter,
    name: &str,
) -> Vec<(&'static str, String)> {
    let crawler = get_crawler(router, name).await;
    let listed = ok(router, "GetCrawlers", &json!({})).await;
    let batched = ok(
        router,
        "BatchGetCrawlers",
        &json!({ "CrawlerNames": [name] }),
    )
    .await;
    let from_list = |operation: &'static str, body: &Value| -> (&'static str, String) {
        let found = body
            .get("Crawlers")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: {operation} must report a Crawlers list, got {body}"))
            .iter()
            .find(|crawler| crawler.get("Name").and_then(Value::as_str) == Some(name))
            .cloned()
            .unwrap_or_else(|| {
                panic!("case {case:?}: {operation} must report the crawler {name:?}, got {body}")
            });
        (operation, role_of(case, operation, &found))
    };
    vec![
        ("GetCrawler", role_of(case, "GetCrawler", &crawler)),
        from_list("GetCrawlers", &listed),
        from_list("BatchGetCrawlers", &batched),
    ]
}

/// The `Role` member of one reported `Crawler`.
fn role_of(case: &str, operation: &str, crawler: &Value) -> String {
    crawler
        .get("Role")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("case {case:?}: {operation} must report the crawler's Role, got {crawler}")
        })
        .to_string()
}

/// RULE: see the module header — what a CREATE names the role by does not change the form a
/// read reports, which is the name IAM holds the role under.
#[tokio::test]
async fn a_created_crawlers_role_is_reported_by_the_name_iam_holds_it_under() {
    let router = emulator();
    for row in rows() {
        let Row {
            case,
            slug,
            written,
            reported,
        } = row;
        let name = format!("crawler-role-create-{slug}");
        ok(
            &router,
            "CreateCrawler",
            &json!({
                "Name": name,
                "Role": written,
                "DatabaseName": "crawler_role_forms",
                "Targets": { "S3Targets": [{ "Path": TARGET_PATH }] },
            }),
        )
        .await;

        for (operation, answered) in reported_roles(case, &router, &name).await {
            assert_eq!(
                answered, reported,
                "case {case:?}: a crawler written with Role {written:?} must be reported by \
                 {operation} with Role {reported:?}, got {answered:?}"
            );
        }
    }
}

/// RULE: see the module header — the same holds for the role an UPDATE leaves on the
/// crawler, which writes the same member of the same definition.
#[tokio::test]
async fn an_updated_crawlers_role_is_reported_by_the_name_iam_holds_it_under() {
    let router = emulator();
    let name = "crawler-role-update";
    // The crawler starts life with a role named by an ARN, so every row below is a rewrite
    // of a value that was already normalised once.
    ok(
        &router,
        "CreateCrawler",
        &json!({
            "Name": name,
            "Role": format!("arn:aws:iam::{ACCOUNT_ID}:role/InitialCrawlerRole"),
            "DatabaseName": "crawler_role_forms",
            "Targets": { "S3Targets": [{ "Path": TARGET_PATH }] },
        }),
    )
    .await;
    assert_eq!(
        role_of(
            "the crawler the updates are applied to",
            "GetCrawler",
            &get_crawler(&router, name).await
        ),
        "InitialCrawlerRole",
        "the crawler the updates are applied to must open with the name of the role its \
         create named by ARN"
    );

    for row in rows() {
        let Row {
            case,
            slug: _,
            written,
            reported,
        } = row;
        ok(
            &router,
            "UpdateCrawler",
            &json!({ "Name": name, "Role": written }),
        )
        .await;

        for (operation, answered) in reported_roles(case, &router, name).await {
            assert_eq!(
                answered, reported,
                "case {case:?}: a crawler updated to Role {written:?} must be reported by \
                 {operation} with Role {reported:?}, got {answered:?}"
            );
        }
    }
}
