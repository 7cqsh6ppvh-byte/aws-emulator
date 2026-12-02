// SPDX-License-Identifier: CC0-1.0

//! What a continuation token the service did not issue costs the WALK it was
//! presented to, and that the sentence it is refused with is the one of its own
//! FAMILY of reader.
//!
//! RULE under test: a reader refuses a `NextToken` it did not issue as
//! `ValidationException` at HTTP 400 with the fixed sentence of the family it
//! belongs to — a read of the warehouse's CATALOGUE says "Invalid pagination token
//! provided.", a listing of the service's OWN records (statements, sessions) says
//! "Invalid token value", and a read of one statement's RESULT says "Failed to
//! process fetch result token." The three are distinct, so the family a rejected
//! token was presented to is readable off the refusal; and the refusal costs the
//! caller nothing else: a token the service DID issue keeps resolving to the page it
//! was minted for afterwards.
//!
//! The suite beside this one (`refusals_and_pagination`) is where every reader that
//! takes a token is held to its family's sentence over each FORM a forged value can
//! take; what is pinned HERE is the distinctness of the three sentences, read off
//! three real refusals rather than off a constant, and the walk the service issued
//! surviving one.

use serde_json::{json, Value};

use super::emulator::{error_code, Emulator};

/// The provisioned cluster every request in this suite is made against.
const CLUSTER: &str = "my-cluster";

/// The fixed words a CATALOGUE read refuses a token it did not issue with.
const CATALOGUE: &str = "Invalid pagination token provided.";

/// The fixed words a listing of the service's OWN records refuses one with.
const RECORDS: &str = "Invalid token value";

/// The fixed words a statement RESULT read refuses one with.
const RESULT: &str = "Failed to process fetch result token.";

/// A value no reader of this service ever minted a token with.
const FORGED: &str = "never-issued-by-this-service";

/// A request connecting to `database` of the cluster with temporary credentials.
fn connect(database: &str) -> Value {
    json!({"ClusterIdentifier": CLUSTER, "Database": database, "DbUser": "awsuser"})
}

/// The `Message` an error body carries, or `None` when it carries none.
fn message(response: &Value) -> Option<&str> {
    response["Message"].as_str()
}

/// Create `database` the only way a database comes into existence here: by running
/// a statement against it.
async fn create_database(emulator: &Emulator, database: &str) {
    let mut request = connect(database);
    request["Sql"] = json!("CREATE TABLE marker (id INTEGER)");
    let response = emulator.execute_and_wait(&request).await;
    assert_eq!(
        response["Status"], "FINISHED",
        "case {database:?}: the statement creating the database must finish, got {response}"
    );
}

/// Present `operation` with a token no reader issued and answer the sentence it was
/// refused with, having held the refusal to HTTP 400 `ValidationException`.
async fn refusal_sentence(emulator: &Emulator, operation: &str, base: &Value) -> String {
    let mut request = base.clone();
    request["NextToken"] = json!(FORGED);
    let (status, response) = emulator.call(operation, &request).await;
    assert_eq!(
        (status, error_code(&response)),
        (400, "ValidationException".to_string()),
        "case {operation}: an unissued token must be refused 400 ValidationException, got \
         {status} {response}"
    );
    message(&response)
        .unwrap_or_else(|| panic!("case {operation}: the refusal must carry a Message, got {response}"))
        .to_string()
}

#[tokio::test]
async fn the_three_families_refuse_an_unissued_token_in_three_distinct_sentences() {
    let emulator = Emulator::new();
    create_database(&emulator, "dev").await;
    let rows = emulator.run("SELECT 1 AS one").await;

    // One reader of each family, so the three sentences compared below are three
    // answers this emulator gave and not three constants of this file.
    let families: [(&str, &str, Value, &str); 3] = [
        ("the catalogue", "ListDatabases", connect("dev"), CATALOGUE),
        ("the service's own records", "ListStatements", json!({}), RECORDS),
        (
            "a statement's result",
            "GetStatementResult",
            json!({"Id": rows}),
            RESULT,
        ),
    ];

    let mut answered: Vec<String> = Vec::with_capacity(families.len());
    for (family, operation, base, stated) in &families {
        let sentence = refusal_sentence(&emulator, operation, base).await;
        assert_eq!(
            sentence, *stated,
            "case {family} ({operation}): expected {stated:?}, got {sentence:?}"
        );
        answered.push(sentence);
    }

    let mut distinct = answered.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        answered.len(),
        "the families must refuse an unissued token in distinct sentences, got {answered:?}"
    );
}

#[tokio::test]
async fn a_refused_token_leaves_the_walk_the_service_issued_alone() {
    let emulator = Emulator::new();
    // Two databases, so the first page of a one-name walk cannot be the last and
    // the listing issues the token that resumes it.
    create_database(&emulator, "dev").await;
    create_database(&emulator, "ledger").await;

    let mut first = connect("dev");
    first["MaxResults"] = json!(1);
    let page = emulator.ok("ListDatabases", &first).await;
    let issued = page["NextToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("a filled page must carry the token that resumes the walk: {page}")
        })
        .to_string();

    // A forged token presented between the two pages is refused in the catalogue
    // family's sentence and changes nothing about the walk.
    let refused = refusal_sentence(&emulator, "ListDatabases", &connect("dev")).await;
    assert_eq!(
        refused, CATALOGUE,
        "case \"a forged token mid-walk\": expected {CATALOGUE:?}, got {refused:?}"
    );

    // The token the listing DID issue still resolves, twice, to the same page.
    let mut resumed = connect("dev");
    resumed["MaxResults"] = json!(1);
    resumed["NextToken"] = json!(issued);
    let second = emulator.ok("ListDatabases", &resumed).await;
    let again = emulator.ok("ListDatabases", &resumed).await;
    assert_eq!(
        second["Databases"], again["Databases"],
        "case \"an issued token after a refusal\": a token the service issued must keep \
         resolving to the same page, got {second} then {again}"
    );
    assert_ne!(
        second["Databases"], page["Databases"],
        "case \"an issued token after a refusal\": the resumed page must continue the walk, got \
         {second} after {page}"
    );
}
