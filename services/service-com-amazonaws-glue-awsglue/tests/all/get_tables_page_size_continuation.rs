// SPDX-License-Identifier: CC0-1.0

//! The PAGE SIZE a continued `GetTables` listing serves, and the continuation token that
//! carries it.
//!
//! RULE: `MaxResults` is "the maximum number of tables to return in a single response", and a
//! listing's continuation token names the position AND the page size the listing was started
//! with — so a call that just hands the token back is served another page of that same size,
//! with a `NextToken` while selected tables remain, and only a continuation that names a
//! `MaxResults` of its own changes the size from there on. The size the client asked for is
//! therefore the size of every page of the walk, and the walk ends exactly when the selection
//! does.
//!
//! The rows differ along what the rule generalises over: how many tables the database holds,
//! the page size the listing is started with, whether an `Expression` narrows the selection,
//! and whether the continuation names a page size of its own.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{emulator, ok, table_names};

/// The database the rows below page over.
const DATABASE: &str = "continued_page_warehouse";

/// The tables it holds, in the order the catalog keeps them in (its own name order), so the
/// page a walk serves is predictable.
const TABLES: [&str; 5] = [
    "cloudfront_access_logs",
    "elb_logs",
    "flow_logs",
    "s3_access_logs",
    "vpc_flow_logs",
];

/// A catalog holding the first `count` of [`TABLES`] in [`DATABASE`].
async fn given_tables(router: &MultiServiceRouter, count: usize) {
    ok(
        router,
        "CreateDatabase",
        &json!({ "DatabaseInput": { "Name": DATABASE } }),
    )
    .await;
    for table in TABLES.iter().take(count) {
        ok(
            router,
            "CreateTable",
            &json!({ "DatabaseName": DATABASE, "TableInput": { "Name": table } }),
        )
        .await;
    }
}

/// One page of the listing: the request as `request` states it, continued from `token` where
/// one is given.
async fn page(
    router: &MultiServiceRouter,
    request: &Value,
    token: Option<&str>,
) -> (Vec<String>, Option<String>) {
    let mut body = request.clone();
    if let Some(token) = token {
        body["NextToken"] = json!(token);
    }
    let answered = ok(router, "GetTables", &body).await;
    let next = answered
        .get("NextToken")
        .and_then(Value::as_str)
        .map(str::to_string);
    (table_names(&answered), next)
}

/// One row of the walk table.
struct WalkCase {
    /// What this row varies, named in every assertion it drives.
    case: &'static str,
    /// How many of [`TABLES`] the database holds.
    stored: usize,
    /// The page size the listing is STARTED with, or `None` where it names none.
    started_with: Option<i64>,
    /// The `Expression` that narrows the selection, where the row carries one.
    expression: Option<&'static str>,
    /// The sizes of the pages the walk must serve, in order.
    pages: &'static [usize],
    /// The tables the walk must report, in order.
    reported: &'static [&'static str],
}

/// The rows: a page size that divides the selection and one that does not, the smallest page,
/// a page as large as the selection, a listing that names no size at all, and a filtered
/// listing whose pages are cut from the MATCHES.
const WALKS: &[WalkCase] = &[
    WalkCase {
        case: "one table per page over five",
        stored: 5,
        started_with: Some(1),
        expression: None,
        pages: &[1, 1, 1, 1, 1],
        reported: &TABLES,
    },
    WalkCase {
        case: "two tables per page over five",
        stored: 5,
        started_with: Some(2),
        expression: None,
        pages: &[2, 2, 1],
        reported: &TABLES,
    },
    WalkCase {
        case: "a page as large as the selection",
        stored: 3,
        started_with: Some(3),
        expression: None,
        pages: &[3],
        reported: &["cloudfront_access_logs", "elb_logs", "flow_logs"],
    },
    WalkCase {
        case: "a listing that names no page size",
        stored: 3,
        started_with: None,
        expression: None,
        pages: &[3],
        reported: &["cloudfront_access_logs", "elb_logs", "flow_logs"],
    },
    WalkCase {
        case: "one match per page of a filtered listing",
        stored: 5,
        started_with: Some(1),
        // In this pattern language `*` stands for any run of characters, including none
        // (`GetTablesRequest$Expression`), so this selects the two tables whose names end in
        // `flow_logs`.
        expression: Some("*flow_logs"),
        pages: &[1, 1],
        reported: &["flow_logs", "vpc_flow_logs"],
    },
];

/// A continuation that hands the token back and nothing else is served pages of the size the
/// listing was started with, until the selection is exhausted.
#[tokio::test]
async fn a_continued_listing_keeps_the_page_size_it_was_started_with() {
    for row in WALKS {
        let case = row.case;
        let router = emulator();
        given_tables(&router, row.stored).await;

        let mut request = json!({ "DatabaseName": DATABASE });
        if let Some(size) = row.started_with {
            request["MaxResults"] = json!(size);
        }
        if let Some(expression) = row.expression {
            request["Expression"] = json!(expression);
        }
        // Every call after the first carries the token and NOTHING else of the paging: the
        // page size it is served is the one the listing was started with.
        let continued = match row.expression {
            Some(expression) => json!({ "DatabaseName": DATABASE, "Expression": expression }),
            None => json!({ "DatabaseName": DATABASE }),
        };

        let mut served: Vec<usize> = Vec::new();
        let mut reported: Vec<String> = Vec::new();
        let (first, mut token) = page(&router, &request, None).await;
        served.push(first.len());
        reported.extend(first);
        while let Some(cursor) = token.clone() {
            let (next, following) = page(&router, &continued, Some(&cursor)).await;
            assert!(
                !next.is_empty(),
                "case {case}: a page a token continues to must report tables, got none"
            );
            served.push(next.len());
            reported.extend(next);
            token = following;
            assert!(
                served.len() <= row.pages.len(),
                "case {case}: the walk must serve {} page(s), got {served:?}",
                row.pages.len()
            );
        }

        assert_eq!(
            served,
            row.pages.to_vec(),
            "case {case}: every page of the walk is the size the listing was started with, \
             got {served:?}"
        );
        assert_eq!(
            reported,
            row.reported
                .iter()
                .map(|table| (*table).to_string())
                .collect::<Vec<String>>(),
            "case {case}: the walk must report the selection exactly once, in order"
        );
    }
}

/// A continuation that DOES name a page size is served that size from there on, which is what
/// makes the size travelling in the token the default rather than a ceiling.
#[tokio::test]
async fn a_continuation_naming_its_own_page_size_is_served_that_size() {
    // (case, the size the listing is started with, the size the continuation names, the sizes
    // of the two pages that follow)
    let rows: [(&str, i64, i64, &[usize]); 3] = [
        ("a larger page asked for part way through", 1, 3, &[3, 1]),
        ("a smaller page asked for part way through", 3, 1, &[1, 1]),
        ("the same page size asked for again", 2, 2, &[2, 1]),
    ];

    for (case, started_with, then, following) in rows {
        let router = emulator();
        given_tables(&router, 5).await;

        let (first, token) = page(
            &router,
            &json!({ "DatabaseName": DATABASE, "MaxResults": started_with }),
            None,
        )
        .await;
        assert_eq!(
            i64::try_from(first.len()).unwrap_or_default(),
            started_with,
            "case {case}: the first page is the size the request asked for, got {first:?}"
        );
        let mut token = token;
        for expected in following {
            let cursor = token.clone().unwrap_or_else(|| {
                panic!("case {case}: tables remain, so the listing must continue")
            });
            let (served, next) = page(
                &router,
                &json!({ "DatabaseName": DATABASE, "MaxResults": then }),
                Some(&cursor),
            )
            .await;
            assert_eq!(
                served.len(),
                *expected,
                "case {case}: a continuation naming {then} must be served that many tables, \
                 got {served:?}"
            );
            token = next;
        }
        assert!(
            token.is_none(),
            "case {case}: the last page of the walk carries no token, got {token:?}"
        );
    }
}
