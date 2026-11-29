// SPDX-License-Identifier: CC0-1.0

//! `UpdateDatabase` and the name the submitted definition carries.
//!
//! The rule under test: a Data Catalog database's NAME is its identity, so an update whose
//! `DatabaseInput$Name` is not the `Name` the request addresses asks for a rename and is
//! refused with the operation's modelled `InvalidInputException` carrying the fixed sentence
//! `Database cannot be renamed` — which interpolates no part of the request. Nothing is
//! written: the addressed database keeps the definition it had, its tables stay under it,
//! and the submitted name resolves to no database. An update that submits the SAME name,
//! in any casing the catalog folds to it, is an ordinary update and is served.
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: the form of
//! the submitted name (another name nothing holds, a name another database holds, a prefix
//! or extension of the addressed name, a name at the modelled length bound, another casing
//! of the addressed name), what the definition carries beside the name, and whether the
//! addressed database holds tables.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator, error_code, error_message, ok};

/// The whole message a refused rename carries: the fixed sentence this refusal is, with no
/// variable part at all.
const CANNOT_BE_RENAMED: &str = "Database cannot be renamed";

/// The error code it is refused under: the `InvalidInputException` the operation models
/// ("the input provided was not valid"), `smithy_query operation=UpdateDatabase`.
const INVALID_INPUT_CODE: &str = "InvalidInputException";

/// The longest `NameString` the model accepts, which is what `UpdateDatabase$Name` and
/// `DatabaseInput$Name` target: "len 1..255" (`smithy_query operation=UpdateDatabase`).
const MAX_NAME_LENGTH: usize = 255;

/// Create a database from `database_input`.
async fn create_database(router: &MultiServiceRouter, database_input: &Value) {
    ok(
        router,
        "CreateDatabase",
        &json!({ "DatabaseInput": database_input }),
    )
    .await;
}

/// The `Database` body `GetDatabase` reports for `name`.
async fn get_database(router: &MultiServiceRouter, name: &str) -> Value {
    ok(router, "GetDatabase", &json!({ "Name": name })).await["Database"].clone()
}

/// `UpdateDatabase` addressing `name` with `database_input`, as `(status, body)`.
async fn update_database(
    router: &MultiServiceRouter,
    name: &str,
    database_input: &Value,
) -> (u16, Value) {
    call(
        router,
        "UpdateDatabase",
        &json!({ "Name": name, "DatabaseInput": database_input }),
    )
    .await
}

/// A submitted name that is not the addressed one is refused with the fixed sentence, and
/// the refused update writes nothing: the database keeps its own name and definition, the
/// table it holds stays under it, and the submitted name resolves to no database.
///
/// The rows differ along the FORM of the submitted name and along what the submitted
/// definition carries beside it.
#[tokio::test]
async fn an_update_that_submits_another_name_is_refused() {
    let longest = "d".repeat(MAX_NAME_LENGTH);
    // (case, the submitted name, the rest of the submitted definition)
    let cases: Vec<(&str, String, Value)> = vec![
        (
            // The recorded shape: a plain move to a name nothing holds.
            "a name nothing holds",
            "rename_target".to_string(),
            json!({ "Description": "moved" }),
        ),
        (
            "a name holding only the addressed name's prefix",
            "rename_sourc".to_string(),
            json!({}),
        ),
        (
            "the addressed name with one more character",
            "rename_source2".to_string(),
            json!({ "LocationUri": "s3://bucket/moved/" }),
        ),
        (
            "a name at the modelled length bound",
            longest,
            json!({ "Parameters": { "tier": "gold" } }),
        ),
        (
            "a single-character name",
            "d".to_string(),
            json!({ "Description": "moved to one character" }),
        ),
        (
            "a name another database already holds",
            "rename_occupied".to_string(),
            json!({ "Description": "moved onto a taken name" }),
        ),
    ];

    for (case, submitted, rest) in &cases {
        let router = emulator();
        create_database(
            &router,
            &json!({ "Name": "rename_source", "Description": "the stored definition" }),
        )
        .await;
        ok(
            &router,
            "CreateTable",
            &json!({
                "DatabaseName": "rename_source",
                "TableInput": { "Name": "events" }
            }),
        )
        .await;
        create_database(&router, &json!({ "Name": "rename_occupied" })).await;

        let mut submitted_input = rest.clone();
        submitted_input["Name"] = json!(submitted);
        let (status, body) = update_database(&router, "rename_source", &submitted_input).await;
        assert_eq!(
            status, 400,
            "case {case}: a rename must be refused, got {status} with {body}"
        );
        assert!(
            error_code(&body).contains(INVALID_INPUT_CODE),
            "case {case}: expected {INVALID_INPUT_CODE}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            CANNOT_BE_RENAMED,
            "case {case}: expected the fixed rename sentence, got {body}"
        );

        // Nothing was written: the database still reports the definition its create stored.
        let kept = get_database(&router, "rename_source").await;
        assert_eq!(
            kept["Name"].as_str(),
            Some("rename_source"),
            "case {case}: the database must keep its name, got {kept}"
        );
        assert_eq!(
            kept["Description"].as_str(),
            Some("the stored definition"),
            "case {case}: a refused rename must write no member, got {kept}"
        );
        for member in ["LocationUri", "Parameters"] {
            assert!(
                kept.get(member).is_none(),
                "case {case}: a refused rename must not write {member}, got {kept}"
            );
        }

        // Its table is still readable under it, reporting it as its database.
        let table = ok(
            &router,
            "GetTable",
            &json!({ "DatabaseName": "rename_source", "Name": "events" }),
        )
        .await;
        assert_eq!(
            table["Table"]["DatabaseName"].as_str(),
            Some("rename_source"),
            "case {case}: the table must stay under the database that holds it, got {table}"
        );

        // And the submitted name holds nothing new: a name nothing held is still a miss,
        // and a name another database held still reports THAT database, untouched.
        let (status, read) = call(&router, "GetDatabase", &json!({ "Name": submitted })).await;
        if submitted == "rename_occupied" {
            assert_eq!(
                status, 200,
                "case {case}: the other database must still be readable, got {status} with \
                 {read}"
            );
            assert!(
                read["Database"].get("Description").is_none(),
                "case {case}: a refused rename must not write the destination, got {read}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case}: the submitted name must resolve to no database, got {status} \
                 with {read}"
            );
            assert!(
                error_code(&read).contains("EntityNotFoundException"),
                "case {case}: expected EntityNotFoundException, got {read}"
            );
        }
    }
}

/// An update that submits the database's OWN name is served and writes the submitted
/// definition, whatever casing either name is spelled in: the catalog folds both, so the
/// two name the same database and no rename is asked for.
///
/// The rows differ along the casing of the addressed and the submitted name, and along the
/// members the submitted definition carries.
#[tokio::test]
async fn an_update_that_submits_the_same_name_is_served() {
    // (case, the name the request addresses, the name the definition submits)
    let cases: Vec<(&str, &str, &str)> = vec![
        ("both as created", "same_name_db", "same_name_db"),
        ("the submitted name in upper case", "same_name_db", "SAME_NAME_DB"),
        ("the addressed name in mixed case", "Same_Name_DB", "same_name_db"),
        ("both in mixed case", "Same_Name_DB", "sAME_nAME_db"),
    ];

    for (case, addressed, submitted) in &cases {
        let router = emulator();
        create_database(
            &router,
            &json!({ "Name": "same_name_db", "Description": "before" }),
        )
        .await;

        let (status, body) = update_database(
            &router,
            addressed,
            &json!({ "Name": submitted, "Description": "after" }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: an update that keeps the name must be served, got {status} with \
             {body}"
        );

        let read = get_database(&router, "same_name_db").await;
        assert_eq!(
            read["Description"].as_str(),
            Some("after"),
            "case {case}: the served update must be read back, got {read}"
        );
        assert_eq!(
            read["Name"].as_str(),
            Some("same_name_db"),
            "case {case}: the database keeps the folded name it is stored under, got {read}"
        );
    }
}
