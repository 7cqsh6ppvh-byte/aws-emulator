// SPDX-License-Identifier: CC0-1.0

//! Which endpoint serves the databases and tables a create wrote into the Data Catalog.
//!
//! RULE: the Glue Data Catalog is REGIONAL — a database, and the tables it holds, belong to
//! the catalog of the Region whose endpoint created it — so every operation that addresses
//! one by name resolves it only through that endpoint, and an operation served through any
//! other Region's endpoint finds no such database and refuses exactly as it does for a name
//! nothing ever created. The same name is free in every other Region, and a create under it
//! there is a second, independent database.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The rows differ along what the rule generalises over: the OPERATION that addresses the
//! database (a read of the database, a listing of its tables, a read of one table, a write
//! into it, an update of it, a delete of it), the Region pair the create and the call are
//! served in, and whether the other Region holds a database of that name at all.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call_in_region, emulator, error_code, error_message, ok, table_names, REGION};

/// The Region the catalog under test is written through: the harness's own.
const HOME_REGION: &str = REGION;

/// Another Region's endpoint, served by this same emulator — the one that holds nothing of
/// what the home Region's catalog was written.
const OTHER_REGION: &str = "eu-west-1";

/// A third one, so the rule is not read as a property of one pair of Regions.
const THIRD_REGION: &str = "ap-southeast-2";

/// The database the rows address.
const DATABASE: &str = "regional_catalog_db";

/// The table it holds.
const TABLE: &str = "events";

/// The miss every surface that addresses an absent database by NAME words: fixed text
/// around the `DatabaseName` the request sent, folded the way the catalog stores it.
fn database_not_found(database: &str) -> String {
    format!("Database {database} not found.")
}

/// The miss the single-table read words both of ITS misses with: the one fixed sentence
/// that names neither the table nor the database (`GetTable`'s own recorded refusal).
const TABLE_ENTITY_NOT_FOUND: &str = "Entity Not Found";

/// Create `database` through `region`'s endpoint, with one table in it.
async fn given_database_with_a_table(router: &MultiServiceRouter, region: &str, database: &str) {
    for (operation, body) in [
        ("CreateDatabase", json!({ "DatabaseInput": { "Name": database } })),
        (
            "CreateTable",
            json!({ "DatabaseName": database, "TableInput": { "Name": TABLE } }),
        ),
    ] {
        let (status, body) = call_in_region(router, region, operation, &body).await;
        assert_eq!(
            status, 200,
            "{operation} in {region} must answer 200, got {status} with {body}"
        );
    }
}

/// Every operation that addresses the database `DATABASE` by name, with the request that
/// addresses it and the refusal it words for a database the catalog does not hold:
/// `(case, operation, body, message)`.
fn addressing_operations() -> Vec<(&'static str, &'static str, Value, String)> {
    vec![
        (
            "a read of the database",
            "GetDatabase",
            json!({ "Name": DATABASE }),
            database_not_found(DATABASE),
        ),
        (
            "a listing of its tables",
            "GetTables",
            json!({ "DatabaseName": DATABASE }),
            database_not_found(DATABASE),
        ),
        (
            "a listing of its tables under a page size",
            "GetTables",
            json!({ "DatabaseName": DATABASE, "MaxResults": 1 }),
            database_not_found(DATABASE),
        ),
        (
            // This read words both of its misses as one entity miss, so the absent
            // database earns that sentence rather than the templated one.
            "a read of one of its tables",
            "GetTable",
            json!({ "DatabaseName": DATABASE, "Name": TABLE }),
            TABLE_ENTITY_NOT_FOUND.to_string(),
        ),
        (
            "a listing of one table's versions",
            "GetTableVersions",
            json!({ "DatabaseName": DATABASE, "TableName": TABLE }),
            database_not_found(DATABASE),
        ),
        (
            "a write of a table into it",
            "CreateTable",
            json!({ "DatabaseName": DATABASE, "TableInput": { "Name": "written" } }),
            database_not_found(DATABASE),
        ),
        (
            "an update of one of its tables",
            "UpdateTable",
            json!({ "DatabaseName": DATABASE, "TableInput": { "Name": TABLE } }),
            database_not_found(DATABASE),
        ),
        (
            "a delete of one of its tables",
            "DeleteTable",
            json!({ "DatabaseName": DATABASE, "Name": TABLE }),
            database_not_found(DATABASE),
        ),
        (
            "an update of the database",
            "UpdateDatabase",
            json!({ "Name": DATABASE, "DatabaseInput": { "Name": DATABASE } }),
            database_not_found(DATABASE),
        ),
        (
            "a delete of the database",
            "DeleteDatabase",
            json!({ "Name": DATABASE }),
            database_not_found(DATABASE),
        ),
    ]
}

/// A database created through one Region's endpoint is addressed by no other: every
/// operation that resolves it by name is refused there with the catalog's own
/// `EntityNotFoundException`, naming the database the request asked for.
#[tokio::test]
async fn a_database_is_addressed_only_through_the_endpoint_that_created_it() {
    for away in [OTHER_REGION, THIRD_REGION] {
        let router = emulator();
        given_database_with_a_table(&router, HOME_REGION, DATABASE).await;

        for (case, operation, body, expected) in addressing_operations() {
            let (status, answer) = call_in_region(&router, away, operation, &body).await;
            assert_eq!(
                status, 400,
                "case {case} via {operation} in {away}: the database was created in \
                 {HOME_REGION} and must be absent here, got {status} with {answer}"
            );
            assert!(
                error_code(&answer).ends_with("EntityNotFoundException"),
                "case {case} via {operation} in {away}: expected EntityNotFoundException, got \
                 {} in {answer}",
                error_code(&answer)
            );
            assert_eq!(
                error_message(&answer),
                expected,
                "case {case} via {operation} in {away}: unexpected wording"
            );
        }

        // Nothing above moved or removed anything: the home endpoint still serves the
        // database and the table it was created with.
        let page = ok(
            &router,
            "GetTables",
            &json!({ "DatabaseName": DATABASE }),
        )
        .await;
        assert_eq!(
            table_names(&page),
            vec![TABLE.to_string()],
            "case the home endpoint after the refusals in {away}: expected the one created \
             table, got {page}"
        );
    }
}

/// A listing of the DATABASES of a Region reports the ones created through its own
/// endpoint, and none of another's.
#[tokio::test]
async fn a_database_listing_reports_the_databases_of_its_own_region() {
    let router = emulator();
    given_database_with_a_table(&router, HOME_REGION, DATABASE).await;
    let elsewhere = "regional_catalog_db_elsewhere";
    given_database_with_a_table(&router, OTHER_REGION, elsewhere).await;

    // (the Region the listing is served in, the database it must report, the one it must not)
    for (region, held, absent) in [
        (HOME_REGION, DATABASE, elsewhere),
        (OTHER_REGION, elsewhere, DATABASE),
    ] {
        let (status, answer) =
            call_in_region(&router, region, "GetDatabases", &json!({})).await;
        assert_eq!(
            status, 200,
            "case {region}: a database listing must be served, got {status} with {answer}"
        );
        let names: Vec<String> = answer["DatabaseList"]
            .as_array()
            .unwrap_or_else(|| panic!("case {region}: expected a DatabaseList, got {answer}"))
            .iter()
            .map(|database| {
                database["Name"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {region}: a database carries a Name"))
                    .to_string()
            })
            .collect();
        assert!(
            names.iter().any(|name| name == held),
            "case {region}: expected the listing to hold {held:?}, got {names:?}"
        );
        assert!(
            !names.iter().any(|name| name == absent),
            "case {region}: {absent:?} belongs to another Region's catalog, got {names:?}"
        );
    }
}

/// One name is free in every Region: a create under a name another Region already holds is
/// served, and the two databases are independent — each endpoint serves the tables written
/// through it and none of the other's.
#[tokio::test]
async fn one_name_names_an_independent_database_in_each_region() {
    let router = emulator();
    given_database_with_a_table(&router, HOME_REGION, DATABASE).await;

    // The same name, through another endpoint: a create, not the already-exists refusal.
    let (status, answer) = call_in_region(
        &router,
        OTHER_REGION,
        "CreateDatabase",
        &json!({ "DatabaseInput": { "Name": DATABASE } }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the same name in {OTHER_REGION}: the name is free there, got {status} with \
         {answer}"
    );

    // The fresh database holds nothing: the table written through the home endpoint is not
    // in it.
    let (status, page) =
        call_in_region(&router, OTHER_REGION, "GetTables", &json!({ "DatabaseName": DATABASE }))
            .await;
    assert_eq!(
        status, 200,
        "case the fresh database's tables: expected a listing, got {status} with {page}"
    );
    assert_eq!(
        table_names(&page),
        Vec::<String>::new(),
        "case the fresh database's tables: a database created here holds nothing yet, got \
         {page}"
    );

    // A table written through the away endpoint belongs to ITS catalog, and the home
    // endpoint goes on serving its own.
    let (status, answer) = call_in_region(
        &router,
        OTHER_REGION,
        "CreateTable",
        &json!({ "DatabaseName": DATABASE, "TableInput": { "Name": "away_table" } }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case a table written in {OTHER_REGION}: expected 200, got {status} with {answer}"
    );
    for (region, expected) in [
        (HOME_REGION, vec![TABLE.to_string()]),
        (OTHER_REGION, vec!["away_table".to_string()]),
    ] {
        let (status, page) =
            call_in_region(&router, region, "GetTables", &json!({ "DatabaseName": DATABASE }))
                .await;
        assert_eq!(
            status, 200,
            "case the tables of {region}: expected a listing, got {status} with {page}"
        );
        assert_eq!(
            table_names(&page),
            expected,
            "case the tables of {region}: expected {expected:?}, got {:?}",
            table_names(&page)
        );
    }

    // And a delete reaches only the database of the endpoint it was served through.
    let (status, answer) =
        call_in_region(&router, OTHER_REGION, "DeleteDatabase", &json!({ "Name": DATABASE })).await;
    assert_eq!(
        status, 200,
        "case the delete in {OTHER_REGION}: expected 200, got {status} with {answer}"
    );
    let page = ok(&router, "GetTables", &json!({ "DatabaseName": DATABASE })).await;
    assert_eq!(
        table_names(&page),
        vec![TABLE.to_string()],
        "case the home endpoint after the away delete: its own database is untouched, got \
         {page}"
    );
}

/// The Region a record is stored under comes from the request, so the number of Regions one
/// catalog holds databases in is a count this store CAPS
/// ([`service_com_amazonaws_glue_awsglue::state::MAX_REGIONS_PER_CATALOG`]): a create served
/// in a further Region is refused with the operation's own limit error rather than growing
/// the store, and the Regions already held go on being served.
#[tokio::test]
async fn the_regions_one_catalog_holds_databases_in_are_capped() {
    let router = emulator();
    let ceiling = service_com_amazonaws_glue_awsglue::state::MAX_REGIONS_PER_CATALOG;

    // One database per Region, in Regions named so each is its own: the home Region first,
    // so the row that is refused is the one past the ceiling and not the first one.
    for index in 0..ceiling {
        let region = format!("us-probe-{index}");
        let (status, answer) = call_in_region(
            &router,
            &region,
            "CreateDatabase",
            &json!({ "DatabaseInput": { "Name": DATABASE } }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case Region {index} of {ceiling}: inside the ceiling, got {status} with {answer}"
        );
    }

    let (status, answer) = call_in_region(
        &router,
        "us-probe-past-the-ceiling",
        "CreateDatabase",
        &json!({ "DatabaseInput": { "Name": DATABASE } }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case one Region past the ceiling: the store must refuse it, got {status} with {answer}"
    );
    assert!(
        error_code(&answer).ends_with("ResourceNumberLimitExceededException"),
        "case one Region past the ceiling: expected the limit error, got {} in {answer}",
        error_code(&answer)
    );

    // The Regions already held are unaffected: each still serves its own database.
    for index in [0_usize, ceiling - 1] {
        let region = format!("us-probe-{index}");
        let (status, answer) =
            call_in_region(&router, &region, "GetDatabase", &json!({ "Name": DATABASE })).await;
        assert_eq!(
            status, 200,
            "case Region {index} after the refusal: still served, got {status} with {answer}"
        );
    }
}

/// The database a Data Catalog HAS is one per Region: the `default` database answers a read
/// through every endpoint, whether or not anything has been written through it.
#[tokio::test]
async fn the_catalogs_own_default_database_answers_in_every_region() {
    let router = emulator();
    // One Region is written through, so the others are answered from a catalog that has had
    // a write somewhere.
    given_database_with_a_table(&router, HOME_REGION, DATABASE).await;

    for region in [HOME_REGION, OTHER_REGION, THIRD_REGION] {
        let (status, answer) =
            call_in_region(&router, region, "GetDatabase", &json!({ "Name": "default" })).await;
        assert_eq!(
            status, 200,
            "case {region}: a Data Catalog HAS its default database, got {status} with {answer}"
        );
        assert_eq!(
            answer["Database"]["Name"].as_str(),
            Some("default"),
            "case {region}: expected the default database, got {answer}"
        );
    }
}
