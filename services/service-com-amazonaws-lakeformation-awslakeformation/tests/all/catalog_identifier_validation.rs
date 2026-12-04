// SPDX-License-Identifier: CC0-1.0

//! End-to-end suite for the table a `ListDataCellsFilter` request has to name.
//!
//! RULE: a data cells filter listing NARROWS as far as its optional `Table` member asks — a
//! `Table` naming a table reports that table's filters and one naming `TableWildcard` reports
//! the database's — and a request that states NO `Table` reports the filters of the caller's
//! own Data Catalog, the account-id default the model documents for a catalog identifier. A
//! STATED `Table`, though, names a table the way every other call about a data cells filter
//! names one: by the catalog that holds it as much as by its database and its name, since
//! `DataCellsFilter$TableCatalogId` and `GetDataCellsFilterRequest$TableCatalogId` are both
//! `@required` (`smithy_query(query="shape",shape="DataCellsFilter")`) — no member of that
//! identity is defaulted. So a `Table` that names neither a table nor the wildcard, names
//! both, states no `CatalogId`, or states any of those members with no content at all names
//! nothing a filter could be on, and is refused with the modelled `InvalidInputException`
//! (HTTP 400, the shape named in `x-amzn-errortype`, and the sentence of the condition it
//! met).
//!
//! The refused rows differ along what the rule generalises over: how the `Table` names no
//! table (only its database, its catalog and database, both a table and the wildcard), how it
//! fails to state an identifier (the member left out, empty, a space, a tab) and what else the
//! request carries beside it (a page size, a continuation token) — none of which supplies the
//! table.
//!
//! The served rows are the other half: the same listing answers the filters on the table
//! named, whichever catalog, database and table that is, whether or not any filter is stored
//! under it, and a request stating no `Table` at all is answered the caller's own catalog.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The one copy of the harness this crate's suites share: the Glue+LakeFormation emulator,
// the `restJson1` wire path and the error-code extractor.
use crate::glue_catalog::{
    account_catalog, emulator, error_code, lake_formation_response, member_states_nothing,
};

/// The sentence this service refuses a `Table` that names neither a table nor the wildcard
/// with: "At least one of `TableResource$Name` or `TableResource$TableWildcard` is required."
/// (`smithy_query(query="doc",shape="TableResource",member="TableWildcard")`).
const TABLE_NAMES_NEITHER: &str = "Table must name either Name or TableWildcard";

/// And the sentence it refuses a `Table` that names BOTH with.
const TABLE_NAMES_BOTH: &str = "Table name and table wildcard cannot both be present.";

/// The message a refusal body carries, under either of the two spellings a Lake Formation
/// refusal reaches the wire under.
///
/// A refusal a HANDLER raised is the modelled error shape, whose own member is `Message`
/// (`smithy_query(query="shape",shape="InvalidInputException")`); one the framework rendered
/// before any handler ran comes out of its pre-dispatch envelope, which spells the member
/// `message` and is not this service's to change (the note on `override_refusal` in the
/// service's own module records why). The rule under test is about the status, the error
/// shape and the sentence, so both spellings are read here rather than asserting the layer
/// that answered.
fn refusal_message(payload: &Value) -> Option<String> {
    payload
        .get("Message")
        .or_else(|| payload.get("message"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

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
async fn a_listing_that_names_no_table_is_refused() {
    let catalog = account_catalog();
    let router = emulator();
    seeded(&router, &catalog, "444455556666").await;

    // (case, the listing request, the sentence it earns) — each one naming no table.
    let refused: Vec<(&str, Value, String)> = vec![
        (
            "a Table carrying only its database",
            json!({ "Table": { "DatabaseName": "sales" } }),
            TABLE_NAMES_NEITHER.to_string(),
        ),
        (
            "a Table carrying its catalog and database and nothing else",
            json!({ "Table": { "CatalogId": catalog.clone(), "DatabaseName": "sales" } }),
            TABLE_NAMES_NEITHER.to_string(),
        ),
        (
            "a Table naming both a table and the wildcard",
            json!({
                "Table": {
                    "DatabaseName": "sales", "Name": "orders", "TableWildcard": {},
                },
            }),
            TABLE_NAMES_BOTH.to_string(),
        ),
        (
            "a Table naming no table, with a page size",
            json!({
                "MaxResults": 2,
                "Table": { "DatabaseName": "sales" },
            }),
            TABLE_NAMES_NEITHER.to_string(),
        ),
        (
            // The token is not even looked at: the table the listing is about is settled
            // first, so a request that names none is refused for that.
            "a Table naming no table, with a continuation token",
            json!({
                "NextToken": "not-a-token",
                "Table": { "DatabaseName": "sales" },
            }),
            TABLE_NAMES_NEITHER.to_string(),
        ),
    ];

    for (case, request, expected) in &refused {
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
async fn a_listing_whose_stated_table_states_no_catalog_is_refused() {
    // A STATED table is identified by the catalog that holds it: no member of a data cells
    // filter's identity is defaulted, so a `Table` that does not state a `CatalogId` with
    // content states an identity no filter has. The rows differ along HOW the request fails
    // to state one — the member left out, or stated with no content at all, which the
    // modelled `@pattern` lets through as a space or a tab — along how the table it names is
    // named, which database it is in, whether a filter is stored under it, and what else the
    // request carries beside the member.
    let catalog = account_catalog();
    let router = emulator();
    seeded(&router, &catalog, "444455556666").await;

    // (case, the `Table` the request states). Each is a table that would otherwise be served.
    let rows: Vec<(&str, Value)> = vec![
        (
            "the member left out, beside a named table",
            json!({ "DatabaseName": "sales", "Name": "orders" }),
        ),
        (
            "the member left out, beside the table wildcard",
            json!({ "DatabaseName": "sales", "TableWildcard": {} }),
        ),
        (
            "the member left out, for another database's table",
            json!({ "DatabaseName": "marketing", "Name": "leads" }),
        ),
        (
            "the member left out, for a table that holds no filter",
            json!({ "DatabaseName": "sales", "Name": "nothing" }),
        ),
        (
            "a catalog of one space",
            json!({ "CatalogId": " ", "DatabaseName": "sales", "Name": "orders" }),
        ),
        (
            "a catalog of several spaces",
            json!({ "CatalogId": "   ", "DatabaseName": "sales", "TableWildcard": {} }),
        ),
        (
            // `CatalogIdString`'s own pattern admits the tab
            // (`smithy_query(query="shape",shape="CatalogIdString")`), so it reaches this
            // operation exactly as a space does.
            "a catalog of one tab",
            json!({ "CatalogId": "\t", "DatabaseName": "sales", "Name": "orders" }),
        ),
    ];

    for (case, table) in &rows {
        // The member it fails to state is the one the refusal has to name, whatever else the
        // request carries: on its own, with a page size, and with a continuation token the
        // listing never reaches.
        for (carrying, extra) in [
            ("on its own", json!({})),
            ("with a page size", json!({ "MaxResults": 2 })),
            ("with a continuation token", json!({ "NextToken": "not-a-token" })),
        ] {
            let mut request = extra;
            request["Table"] = table.clone();
            let (status, names, payload) = listed(&router, &request).await;
            assert_eq!(
                status, 400,
                "case {case:?} {carrying}: expected 400, got {status} {payload:?}"
            );
            let code = error_code(&payload);
            assert_eq!(
                code, "InvalidInputException",
                "case {case:?} {carrying}: expected InvalidInputException, got {code:?} \
                 {payload:?}"
            );
            let expected = member_states_nothing("CatalogId");
            let actual = refusal_message(&payload);
            assert_eq!(
                actual.as_deref(),
                Some(expected.as_str()),
                "case {case:?} {carrying}: expected Message {expected:?}, got {actual:?}"
            );
            assert!(
                names.is_empty(),
                "case {case:?} {carrying}: expected no filter to be reported, got {names:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_listing_whose_stated_table_states_a_blank_database_or_table_is_refused() {
    // The same rule over the OTHER members of a stated table: `DatabaseName` and `Name`
    // target `NameString`, `@length(min: 1, max: 255)`
    // (`smithy_query(query="shape",shape="NameString")`), so one stated with no content
    // names no database and no table. Each row states a catalog that WOULD be served, so
    // what it measures is the member it leaves blank.
    let catalog = account_catalog();
    let router = emulator();
    seeded(&router, &catalog, "444455556666").await;

    // (case, the member the refusal must name, the `Table` the request states)
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a database of one space",
            "DatabaseName",
            json!({ "CatalogId": catalog, "DatabaseName": " ", "Name": "orders" }),
        ),
        (
            "a database of one tab, beside the table wildcard",
            "DatabaseName",
            json!({ "CatalogId": catalog, "DatabaseName": "\t", "TableWildcard": {} }),
        ),
        (
            "a table name of one space",
            "Name",
            json!({ "CatalogId": catalog, "DatabaseName": "sales", "Name": " " }),
        ),
        (
            "a table name of several spaces",
            "Name",
            json!({ "CatalogId": catalog, "DatabaseName": "sales", "Name": "  " }),
        ),
    ];

    for (case, member, table) in &rows {
        let (status, names, payload) = listed(&router, &json!({ "Table": table })).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {payload:?}"
        );
        let code = error_code(&payload);
        assert_eq!(
            code, "InvalidInputException",
            "case {case:?}: expected InvalidInputException, got {code:?} {payload:?}"
        );
        let expected = member_states_nothing(member);
        let actual = refusal_message(&payload);
        assert_eq!(
            actual.as_deref(),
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
async fn a_listing_the_request_boundary_refuses_states_the_same_refusal() {
    // One form of the same failure is excluded by the modelled constraints themselves, so the
    // request is turned away before this operation's handler runs: `CatalogId` is a
    // `CatalogIdString`, `@length(min: 1, max: 255)`
    // (`smithy_query(query="shape",shape="CatalogIdString")`), so the EMPTY STRING is no
    // value the member can carry. Whichever layer catches it, the answer is the one this
    // service's rule states — HTTP 400, the modelled `InvalidInputException` in
    // `x-amzn-errortype`, the sentence naming the member — and no filter is enumerated. A
    // `Table` sent as JSON null is a `Table` whose own required `DatabaseName` is unstated,
    // which the boundary refuses for that member instead.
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
            "an empty database name",
            json!({ "Table": { "CatalogId": catalog, "DatabaseName": "", "Name": "orders" } }),
        ),
        (
            "an empty table name",
            json!({ "Table": { "CatalogId": catalog, "DatabaseName": "sales", "Name": "" } }),
        ),
    ] {
        let (status, names, payload) = listed(&router, &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {payload:?}"
        );
        let code = error_code(&payload);
        assert_eq!(
            code, "InvalidInputException",
            "case {case:?}: expected InvalidInputException, got {code:?} {payload:?}"
        );
        // The member the request emptied is the one named, read through the two spellings a
        // refusal body carries it under: a handler's answer carries the error shape's own
        // `Message` member, while the envelope the framework renders a pre-handler refusal
        // from carries `message` (see the service's own note on that envelope).
        let member = if request["Table"]["CatalogId"] == json!("") {
            "CatalogId"
        } else if request["Table"]["DatabaseName"] == json!("") {
            "DatabaseName"
        } else {
            "Name"
        };
        let expected = member_states_nothing(member);
        let actual = refusal_message(&payload);
        assert_eq!(
            actual.as_deref(),
            Some(expected.as_str()),
            "case {case:?}: expected Message {expected:?}, got {actual:?}"
        );
        assert!(
            names.is_empty(),
            "case {case:?}: expected no filter to be reported, got {names:?}"
        );
    }

    // A `Table` sent as JSON null carries no `DatabaseName`, so it is refused too — and
    // lists nothing either.
    let (status, names, payload) = listed(&router, &json!({ "Table": Value::Null })).await;
    assert_eq!(
        status, 400,
        "case \"a null Table member\": expected 400, got {status} {payload:?}"
    );
    assert!(
        names.is_empty(),
        "case \"a null Table member\": expected no filter to be reported, got {names:?}"
    );
}

#[tokio::test]
async fn a_listing_that_states_no_table_reports_the_callers_own_catalog() {
    // `Table` is OPTIONAL ("A table in the Glue Data Catalog.",
    // `smithy_query(query="doc",shape="ListDataCellsFilterRequest",member="Table")`), so a
    // request that omits it narrows the listing by nothing beyond the catalog it is in: the
    // caller's own, the catalog `CatalogId`'s documented default names. The rows differ along
    // the FORM the omission takes — the member left out, and the member left out beside a page
    // size wide enough for the whole listing.
    let catalog = account_catalog();
    let other = "444455556666";
    let router = emulator();
    seeded(&router, &catalog, other).await;

    // Every filter the seed stored in the CALLER's catalog, across two databases and two
    // tables, and none of the other catalog's.
    let mut expected = vec![
        "all".to_string(),
        "all".to_string(),
        "eu-only".to_string(),
        "us-only".to_string(),
    ];
    expected.sort();

    for (case, request) in [
        ("the member left out", json!({})),
        ("the member left out, with a page size", json!({ "MaxResults": 50 })),
    ] {
        let (status, names, payload) = listed(&router, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {payload:?}"
        );
        assert_eq!(
            names, expected,
            "case {case:?}: expected every filter of the caller's catalog {expected:?}, got \
             {names:?} in {payload:?}"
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
