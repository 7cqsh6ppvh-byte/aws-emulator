// SPDX-License-Identifier: CC0-1.0

//! End-to-end suite for the table a `ListDataCellsFilter` request has to name.
//!
//! RULE: a data cells filter listing is ABOUT a table, so the request states that table and
//! the Data Catalog the table belongs to, and this operation applies no default to that
//! catalog: a request that states no `Table`, or a `Table` whose `CatalogId` is null, absent
//! or empty, names no table whose filters could be listed and is refused with the modelled
//! `InvalidInputException` — HTTP 400, the shape named in `x-amzn-errortype`, and the
//! service's sentence for a member that carries no value, whose one variable part is that
//! member's own name — instead of being served against the caller's own account catalog or
//! against every filter the store holds.
//!
//! The refused rows differ along what the rule generalises over: how the request fails to
//! state the catalog (no `Table` member, a `Table` carrying only the database, a `Table`
//! carrying the database and the table, a `Table` whose catalog is the empty string), which
//! way the table itself is named (by `Name`, by `TableWildcard`, by neither), and what else
//! the request carries beside the table (a page size, a continuation token) — none of which
//! makes the catalog optional.
//!
//! The served rows are the other half: with the catalog stated, the same listing answers the
//! filters on the table named, whichever catalog, database and table that is, and whether
//! or not any filter is stored under it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The one copy of the harness this crate's suites share: the Glue+LakeFormation emulator,
// the `restJson1` wire path and the error-code extractor.
use crate::glue_catalog::{account_catalog, emulator, error_code, lake_formation_response};

/// The sentence Lake Formation refuses a member that carries no value with: fixed text whose
/// one variable part is the offending request member's own name.
fn empty_member_message(member: &str) -> String {
    format!("{member} should not be null or empty")
}

/// The member a refusal about the catalog of a listed table names: `TableResource`'s own
/// `CatalogId` (`smithy_query(query="shape",shape="TableResource")`).
const CATALOG_ID: &str = "CatalogId";

/// One stored filter, as a `CreateDataCellsFilter` request writes it.
fn filter(catalog: &str, database: &str, table: &str, name: &str) -> Value {
    json!({
        "TableCatalogId": catalog,
        "DatabaseName": database,
        "TableName": table,
        "Name": name,
        "ColumnNames": ["order_id"],
        "RowFilter": { "AllRowsWildcard": {} },
    })
}

/// The names of the filters one listing reports, with the status it answered.
async fn listed(router: &MultiServiceRouter, request: &Value) -> (u16, Vec<String>, Value) {
    let (status, _error_type, payload) =
        lake_formation_response(router, "ListDataCellsFilter", request).await;
    let mut names: Vec<String> = payload
        .get("DataCellsFilters")
        .and_then(Value::as_array)
        .map(|filters| {
            filters
                .iter()
                .map(|filter| {
                    filter
                        .get("Name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    (status, names, payload)
}

/// Seed the store with filters across two catalogs, two databases and two tables, so a
/// listing that confused any part of a filter's identity would report the wrong filters.
async fn seeded(router: &MultiServiceRouter, catalog: &str, other_catalog: &str) {
    for data in [
        filter(catalog, "sales", "orders", "eu-only"),
        filter(catalog, "sales", "orders", "us-only"),
        filter(catalog, "sales", "returns", "all"),
        filter(catalog, "marketing", "leads", "all"),
        filter(other_catalog, "sales", "orders", "eu-only"),
    ] {
        let (status, _error_type, payload) = lake_formation_response(
            router,
            "CreateDataCellsFilter",
            &json!({ "TableData": data }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case \"seed\": expected the create to answer 200, got {status} {payload:?}"
        );
    }
}

#[tokio::test]
async fn a_listing_that_states_no_catalog_for_its_table_is_refused() {
    let catalog = account_catalog();
    let router = emulator();
    seeded(&router, &catalog, "444455556666").await;

    // (case, the listing request) — each one failing to state the catalog of a table.
    let refused: Vec<(&str, Value)> = vec![
        ("no Table member at all", json!({})),
        (
            "a Table carrying only its database",
            json!({ "Table": { "DatabaseName": "sales" } }),
        ),
        (
            "a Table naming its table but no catalog",
            json!({ "Table": { "DatabaseName": "sales", "Name": "orders" } }),
        ),
        (
            "a Table wildcarding its tables but naming no catalog",
            json!({ "Table": { "DatabaseName": "sales", "TableWildcard": {} } }),
        ),
        (
            "a Table naming no catalog, with a page size",
            json!({
                "MaxResults": 2,
                "Table": { "DatabaseName": "sales", "Name": "orders" },
            }),
        ),
        (
            // The token is not even looked at: the table the listing is about is settled
            // first, so a request that names none is refused for that.
            "a Table naming no catalog, with a continuation token",
            json!({
                "NextToken": "not-a-token",
                "Table": { "DatabaseName": "sales", "Name": "orders" },
            }),
        ),
        (
            "a Table of a database that holds no filter, naming no catalog",
            json!({ "Table": { "DatabaseName": "empty", "TableWildcard": {} } }),
        ),
    ];

    for (case, request) in &refused {
        let (status, names, payload) = listed(&router, request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {payload:?}"
        );
        let code = error_code(&payload);
        assert_eq!(
            code, "InvalidInputException",
            "case {case:?}: expected InvalidInputException, got {code:?} {payload:?}"
        );
        let expected = empty_member_message(CATALOG_ID);
        let actual = payload.get("Message").and_then(Value::as_str);
        assert_eq!(
            actual,
            Some(expected.as_str()),
            "case {case:?}: expected Message {expected:?}, got {actual:?}"
        );
        assert!(
            names.is_empty(),
            "case {case:?}: expected no filter to be reported, got {names:?}"
        );
    }
}

#[tokio::test]
async fn a_listing_the_request_boundary_refuses_lists_nothing_either() {
    // The same rule, in the forms the modelled constraints themselves exclude, so the
    // request is refused before this operation's handler runs and the refusal is worded by
    // the request boundary rather than by this service: `CatalogId` is a `CatalogIdString`,
    // `@length(min: 1, max: 255)` (`smithy_query(query="shape",shape="CatalogIdString")`),
    // so the empty string carries no catalog identifier any more than an absent member
    // does, and a `Table` read as absent leaves its own required `DatabaseName` unstated.
    // Whichever side words it, the outcome the rule fixes is the same: HTTP 400, and no
    // filter enumerated.
    let catalog = account_catalog();
    let router = emulator();
    seeded(&router, &catalog, "444455556666").await;

    for (case, request) in [
        (
            "an empty catalog beside a named table",
            json!({ "Table": { "CatalogId": "", "DatabaseName": "sales", "Name": "orders" } }),
        ),
        (
            "an empty catalog beside a table wildcard",
            json!({ "Table": { "CatalogId": "", "DatabaseName": "sales", "TableWildcard": {} } }),
        ),
        (
            // A JSON null for a structure reads as an absent `Table`.
            "a null Table member",
            json!({ "Table": Value::Null }),
        ),
    ] {
        let (status, names, payload) = listed(&router, &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {payload:?}"
        );
        assert!(
            names.is_empty(),
            "case {case:?}: expected no filter to be reported, got {names:?}"
        );
    }
}

#[tokio::test]
async fn a_listing_that_states_its_catalog_reports_the_filters_on_the_table_it_names() {
    let catalog = account_catalog();
    let other = "444455556666";
    let router = emulator();
    seeded(&router, &catalog, other).await;

    // (case, the request, the names of the filters it must report). The rows differ along
    // which catalog, database and table the listing names, how the table is named, and
    // whether anything is stored under what it names.
    let served: Vec<(&str, Value, Vec<&str>)> = vec![
        (
            "one table of the account's own catalog",
            json!({
                "Table": { "CatalogId": catalog, "DatabaseName": "sales", "Name": "orders" },
            }),
            vec!["eu-only", "us-only"],
        ),
        (
            "the other table of that database",
            json!({
                "Table": { "CatalogId": catalog, "DatabaseName": "sales", "Name": "returns" },
            }),
            vec!["all"],
        ),
        (
            "every table of that database, by the wildcard",
            json!({
                "Table": { "CatalogId": catalog, "DatabaseName": "sales", "TableWildcard": {} },
            }),
            vec!["all", "eu-only", "us-only"],
        ),
        (
            "a table of another database",
            json!({
                "Table": { "CatalogId": catalog, "DatabaseName": "marketing", "Name": "leads" },
            }),
            vec!["all"],
        ),
        (
            "the same table in ANOTHER catalog",
            json!({ "Table": { "CatalogId": other, "DatabaseName": "sales", "Name": "orders" } }),
            vec!["eu-only"],
        ),
        (
            "a table that holds no filter",
            json!({
                "Table": { "CatalogId": catalog, "DatabaseName": "sales", "Name": "nothing" },
            }),
            Vec::new(),
        ),
        (
            "a database that holds no filter",
            json!({
                "Table": { "CatalogId": catalog, "DatabaseName": "empty", "TableWildcard": {} },
            }),
            Vec::new(),
        ),
        (
            "a catalog that holds no filter",
            json!({
                "Table": { "CatalogId": "777788889999", "DatabaseName": "sales", "Name": "orders" },
            }),
            Vec::new(),
        ),
    ];

    for (case, request, expected) in &served {
        let (status, names, payload) = listed(&router, request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {payload:?}"
        );
        assert_eq!(
            &names, expected,
            "case {case:?}: expected the filters {expected:?}, got {names:?} in {payload:?}"
        );
    }
}

#[tokio::test]
async fn a_paged_listing_of_a_named_catalogs_table_visits_every_filter_once() {
    // Paging is unaffected by the rule: the request that states its catalog is paged the
    // way it always was, and the token resumes strictly after the page it was answered
    // with.
    let catalog = account_catalog();
    let router = emulator();
    seeded(&router, &catalog, "444455556666").await;

    let page_size = 2;
    let mut seen: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    // The database holds three filters across two tables; the loop is bounded by the pages
    // those take plus one, so a token that never cleared cannot spin.
    for _ in 0..4 {
        let mut request = json!({
            "MaxResults": page_size,
            "Table": { "CatalogId": catalog, "DatabaseName": "sales", "TableWildcard": {} },
        });
        if let Some(resume) = &token {
            request["NextToken"] = json!(resume);
        }
        let (status, names, payload) = listed(&router, &request).await;
        assert_eq!(
            status, 200,
            "case \"a paged walk\": expected 200, got {status} {payload:?}"
        );
        assert!(
            names.len() <= page_size,
            "case \"a paged walk\": expected at most {page_size} filters a page, got {names:?}"
        );
        seen.extend(names);
        token = payload
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if token.is_none() {
            break;
        }
    }
    seen.sort();
    assert_eq!(
        seen,
        vec![
            "all".to_string(),
            "eu-only".to_string(),
            "us-only".to_string()
        ],
        "case \"a paged walk\": expected the pages to cover every filter of the database once, \
         got {seen:?}"
    );
    assert!(
        token.is_none(),
        "case \"a paged walk\": expected the walk to end without a token, got {token:?}"
    );
}
