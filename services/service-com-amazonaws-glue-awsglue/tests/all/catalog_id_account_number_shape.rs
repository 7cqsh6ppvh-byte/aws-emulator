// SPDX-License-Identifier: CC0-1.0

//! What a `CatalogId`'s SPELLING decides, and what it does not: the digit COUNT of the
//! account-number prefix an id opens with.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! RULE under test: the grammar verdict on a `CatalogId` is a verdict on the REQUEST and is
//! decided only by the id's spelling — that it opens with an account number and carries only
//! the characters a catalog id is written with — while how many digits that prefix carries
//! decides WHICH account's Data Catalog the id designates, which is a question resolution
//! answers against the store. So a number that is no account number is a WELL-FORMED id
//! designating no catalog: it earns the catalog miss (HTTP 400 `EntityNotFoundException`
//! with the catalog-miss sentence) on the surfaces that report one, and never the
//! invalid-input refusal that states the grammar, which stays the answer for an id that is
//! not spelled as a catalog id at all.
//!
//! The rows differ along the LENGTH of the digit run (one digit up to a run far longer than
//! an account number, crossing the twelve-digit account number from both sides), along
//! whether a catalog path follows it, and along which surface answers — crossed with the
//! two ids whose spelling the rule leaves untouched: the caller's own account number, which
//! serves the entity, and another account's, which is the authorization refusal.
//!
//! [`crate::data_catalog_id_grammar`] tables the grammar verdict itself across the same
//! surfaces; this suite pins the ONE axis that is not part of it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator, error_code, error_message, ok, ACCOUNT_ID};

/// The whole `Message` a WELL-FORMED `CatalogId` that designates no catalog this endpoint
/// serves earns. Fixed text: it names no part of the request.
const CATALOG_NOT_FOUND: &str = "Catalog not found.";

/// The whole `Message` an id that is no catalog id at all earns, which no row of the digit
/// axis may answer.
const CATALOG_ID_INVALID: &str = "Catalog id is invalid. The catalog id must be prepended \
     with the account id prefix and can only contain lowercase letters, numbers, \
     underscores, and slashes.";

/// The database every request addresses, so the only thing a row varies is the `CatalogId`.
const DATABASE: &str = "orders_db";

/// The table inside it.
const TABLE: &str = "orders";

/// An emulator holding one database with one table in the account's own Data Catalog.
async fn emulator_with_entities() -> MultiServiceRouter {
    let router = emulator();
    ok(
        &router,
        "CreateDatabase",
        &json!({ "DatabaseInput": { "Name": DATABASE } }),
    )
    .await;
    ok(
        &router,
        "CreateTable",
        &json!({ "DatabaseName": DATABASE, "TableInput": { "Name": TABLE } }),
    )
    .await;
    router
}

/// The surfaces that resolve a `CatalogId` and can report BOTH verdicts, i.e. whose modelled
/// error set carries `InvalidInputException` beside `EntityNotFoundException`
/// (`smithy_query query="operation" operation="GetTables,GetDatabase"`). `GetTables` is the
/// one the recorded refusal was observed on; the others share the resolution path.
fn both_verdict_requests() -> Vec<(&'static str, Value)> {
    vec![
        ("GetTables", json!({ "DatabaseName": DATABASE })),
        ("GetDatabase", json!({ "Name": DATABASE })),
        ("GetDatabases", json!({})),
        (
            "GetTable",
            json!({ "DatabaseName": DATABASE, "Name": TABLE }),
        ),
        ("DeleteDatabase", json!({ "Name": DATABASE })),
    ]
}

/// The same request, addressed at `catalog_id`.
fn addressed_at(request: &Value, catalog_id: &str) -> Value {
    let mut body = request.clone();
    body["CatalogId"] = json!(catalog_id);
    body
}

/// Every digit run that is no account number, in the two forms an id takes: the number
/// alone, and the number followed by the path of a catalog inside it.
///
/// The lengths span the account number from both sides — one digit, far too few, one too
/// few, one too many, and a run far longer than any account number — because the rule is
/// that the COUNT does not enter the grammar verdict at all, not that one particular wrong
/// count does not.
fn digit_runs_that_are_no_account_number() -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    for (case, digits) in [
        ("one digit", "7".to_string()),
        ("far too few digits", "12345".to_string()),
        ("one digit too few", "1".repeat(11)),
        ("one digit too many", "1".repeat(13)),
        ("far more digits than any account number", "9".repeat(30)),
    ] {
        rows.push((case, digits.clone()));
        rows.push((case, format!("{digits}:analytics")));
        rows.push((case, format!("{digits}/inner")));
    }
    rows
}

/// A digit run that is no account number is spelled the way a catalog id is, so it is
/// resolved rather than refused on the request: it designates no catalog this endpoint
/// serves, which is the catalog MISS on every surface that reports one.
#[tokio::test]
async fn a_digit_run_that_is_no_account_number_earns_the_catalog_miss() {
    let router = emulator_with_entities().await;

    for (case, catalog_id) in digit_runs_that_are_no_account_number() {
        for (operation, request) in both_verdict_requests() {
            let label = format!("{case} ({catalog_id:?}) via {operation}");
            let (status, body) =
                call(&router, operation, &addressed_at(&request, &catalog_id)).await;
            assert_eq!(
                status, 400,
                "case {label}: expected 400, got {status} with {body}"
            );
            assert!(
                error_code(&body).ends_with("EntityNotFoundException"),
                "case {label}: expected EntityNotFoundException, got {} in {body}",
                error_code(&body)
            );
            assert_eq!(
                error_message(&body),
                CATALOG_NOT_FOUND,
                "case {label}: expected {CATALOG_NOT_FOUND:?}, got {:?}",
                error_message(&body)
            );
        }
    }

    // Not one of those calls touched the store: the database is still served out of the
    // account's own Data Catalog, with the table it was created holding.
    let served = ok(&router, "GetDatabase", &json!({ "Name": DATABASE })).await;
    assert_eq!(
        served["Database"]["Name"].as_str(),
        Some(DATABASE),
        "a refused call must leave the database as it was, got {served}"
    );
    let tables = ok(&router, "GetTables", &json!({ "DatabaseName": DATABASE })).await;
    assert_eq!(
        tables["TableList"][0]["Name"].as_str(),
        Some(TABLE),
        "a refused call must leave the table as it was, got {tables}"
    );
}

/// The digit axis never reaches the grammar sentence: whatever the count, the refusal is the
/// miss, and an operation whose model declares no `InvalidInputException` answers that same
/// miss — so no surface states the grammar for an id spelled as a number.
#[tokio::test]
async fn a_digit_run_is_never_answered_with_the_grammar_sentence() {
    let router = emulator_with_entities().await;

    // `DeleteConnection` models only the entity miss and the timeout
    // (`smithy_query query="operation" operation="DeleteConnection"`), so it is the surface
    // that can state no grammar verdict at all.
    let operations: Vec<(&str, Value)> = both_verdict_requests()
        .into_iter()
        .chain([(
            "DeleteConnection",
            json!({ "ConnectionName": "no-such-connection" }),
        )])
        .collect();

    for (case, catalog_id) in digit_runs_that_are_no_account_number() {
        for (operation, request) in &operations {
            let label = format!("{case} ({catalog_id:?}) via {operation}");
            let (status, body) =
                call(&router, operation, &addressed_at(request, &catalog_id)).await;
            assert_eq!(
                status, 400,
                "case {label}: expected 400, got {status} with {body}"
            );
            assert_ne!(
                error_message(&body),
                CATALOG_ID_INVALID,
                "case {label}: a value spelled as a number is no grammar fault, got {body}"
            );
            assert_eq!(
                error_message(&body),
                CATALOG_NOT_FOUND,
                "case {label}: expected {CATALOG_NOT_FOUND:?}, got {:?}",
                error_message(&body)
            );
        }
    }
}

/// The two ids the rule leaves exactly as they were: the caller's OWN account number, which
/// is the Data Catalog that serves the entity, and another account's, whose catalog is
/// reachable only through its own resource policy and so is the authorization refusal. The
/// digit count is what tells those two from the ids above, which is the resolution question
/// it answers.
#[tokio::test]
async fn an_account_number_keeps_the_answer_its_account_earns() {
    let router = emulator_with_entities().await;

    let served = ok(
        &router,
        "GetTables",
        &json!({ "CatalogId": ACCOUNT_ID, "DatabaseName": DATABASE }),
    )
    .await;
    assert_eq!(
        served["TableList"][0]["Name"].as_str(),
        Some(TABLE),
        "case the caller's own account number: the entity must be served, got {served}"
    );

    for (case, catalog_id) in [
        ("another account's Data Catalog", "210987654321".to_string()),
        (
            "a catalog of another account",
            "210987654321:analytics".to_string(),
        ),
    ] {
        let (status, body) = call(
            &router,
            "GetTables",
            &json!({ "CatalogId": &catalog_id, "DatabaseName": DATABASE }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case}: expected 400 for {catalog_id:?}, got {status} with {body}"
        );
        assert!(
            error_code(&body).ends_with("AccessDeniedException"),
            "case {case}: expected AccessDeniedException for {catalog_id:?}, got {} in {body}",
            error_code(&body)
        );
    }
}

/// The miss a digit run earns is decided against the STORE, so it is the same answer the
/// id's spelling earns before and after a catalog of that name is registered — and once one
/// IS registered under that very id, the request reaches the entity lookup inside it instead
/// of the catalog miss. That is what makes the verdict a resolution and not a grammar one.
#[tokio::test]
async fn a_digit_run_resolves_against_the_catalogs_this_account_holds() {
    let router = emulator_with_entities().await;
    let catalog_name = "7";

    let (status, body) = call(
        &router,
        "GetTables",
        &json!({ "CatalogId": catalog_name, "DatabaseName": DATABASE }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case before the create: expected 400, got {status} with {body}"
    );
    assert_eq!(
        error_message(&body),
        CATALOG_NOT_FOUND,
        "case before the create: expected the catalog miss, got {body}"
    );

    // Register a catalog under that id, the only way `CreateCatalog` registers one: a
    // federation at a source one of AWS's own managed integrations registered.
    ok(
        &router,
        "CreateCatalog",
        &json!({
            "Name": catalog_name,
            "CatalogInput": {
                "FederatedCatalog": {
                    "Identifier": format!("arn:aws:s3tables:us-east-1:{ACCOUNT_ID}:bucket/held"),
                    "ConnectionName": "aws:s3tables",
                },
            },
        }),
    )
    .await;

    let (status, body) = call(
        &router,
        "GetTables",
        &json!({
            "CatalogId": format!("{ACCOUNT_ID}:{catalog_name}"),
            "DatabaseName": DATABASE,
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case after the create: expected 400, got {status} with {body}"
    );
    assert_eq!(
        error_message(&body),
        format!("Database {DATABASE} not found."),
        "case after the create: expected the entity miss inside that catalog, got {body}"
    );
}
