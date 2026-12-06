// SPDX-License-Identifier: CC0-1.0

//! What a continuation token the service did not issue for THIS walk costs a read
//! of a warehouse's CATALOGUE.
//!
//! RULE under test: a reader that pages a warehouse's catalogue — its databases
//! (`ListDatabases`), a database's schemas (`ListSchemas`), a schema's tables
//! (`ListTables`) and a table's columns (`DescribeTable`) — refuses a `NextToken`
//! it did not issue FOR THE WALK THE REQUEST DESCRIBES as `ValidationException`
//! at HTTP 400 carrying the one fixed sentence of the catalogue family, whatever
//! ELSE the request carries: the token is judged on its own, so the page size,
//! the name patterns, the warehouse selector and the authorization method beside
//! it change neither the status, nor the error code, nor the words. A token this
//! service really DID mint, for ANOTHER catalogue walk, is no better than a
//! forged one — and the refusal costs the caller nothing else: the token the
//! walk itself issued keeps resolving to the page it was minted for, and the
//! catalogue the reader reports is left as it was.
//!
//! The suites beside this one pin the DISTINCTNESS of the three families'
//! sentences (`unissued_token_sentence_per_family`), the same request-shape
//! independence for a listing of the service's OWN records
//! (`own_record_listing_token_refusal`) and every reader's family sentence over
//! each FORM a forged value can take (`refusals_and_pagination`); what is pinned
//! HERE is that for a CATALOGUE read the sentence depends on neither the rest of
//! the request nor on whether the rejected value was forged or minted for a
//! neighbouring walk.

use serde_json::{json, Value};

use super::emulator::{error_code, list, Emulator};

/// The provisioned cluster most requests in this suite are made against.
const CLUSTER: &str = "my-cluster";

/// A second warehouse of the same Region, so a token can be presented to a walk
/// of a DIFFERENT warehouse's catalogue.
const OTHER_CLUSTER: &str = "other-cluster";

/// A serverless workgroup, the other warehouse selector the catalogue readers
/// model (`smithy_query(query="operation",operation="ListDatabases,ListSchemas,ListTables")`).
const WORKGROUP: &str = "my-workgroup";

/// The database [`Emulator::run`] submits against, which every walk below pages
/// the catalogue of.
const DEV: &str = "dev";

/// A second database of the same warehouse, so a token can be presented to a
/// walk of a DIFFERENT database's catalogue.
const LEDGER: &str = "ledger";

/// The fixed words a CATALOGUE read refuses a continuation token it did not
/// issue with (`crate::state::INVALID_CATALOG_PAGINATION_TOKEN_MESSAGE`).
const CATALOGUE: &str = "Invalid pagination token provided.";

/// The forms a value this service never minted a token with can take. The rows
/// differ along the FORM of the value, not along its spelling: a plain word, the
/// empty string, hexadecimal that decodes to bytes but to no cursor, hexadecimal
/// that decodes to a cursor of another family, something base64-shaped, a
/// cursor-looking string that was never encoded, and one far longer than any
/// token this service issues.
const FORGED: [&str; 7] = [
    "page-two-of-nothing",
    "",
    // hex of "abcde": decodable as bytes, but no cursor.
    "6162636465",
    // hex of "rows:5": a cursor of the RESULT-reading family.
    "726f77733a35",
    "c2ltMnJlYWwtbmV2ZXItaXNzdWVk",
    "databases:1",
    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
];

/// The `Message` an error body carries, or `None` when it carries none.
fn message(response: &Value) -> Option<&str> {
    response["Message"].as_str()
}

/// The provisioned-cluster selector, authorized with temporary credentials.
fn cluster() -> Value {
    json!({"ClusterIdentifier": CLUSTER, "DbUser": "awsuser"})
}

/// The second warehouse's selector.
fn other_cluster() -> Value {
    json!({"ClusterIdentifier": OTHER_CLUSTER, "DbUser": "awsuser"})
}

/// The serverless-workgroup selector.
fn workgroup() -> Value {
    json!({"WorkgroupName": WORKGROUP, "DbUser": "awsuser"})
}

/// A request about `target`, reading the catalogue of `database`.
fn connect(target: &Value, database: &str) -> Value {
    let mut request = target.clone();
    request["Database"] = json!(database);
    request
}

/// Run `sql` against `database` of `target` — the only way a database of this
/// emulator comes into existence, and what fills the catalogue the walks below
/// page.
async fn run_on(emulator: &Emulator, target: &Value, database: &str, sql: &str) {
    let mut request = connect(target, database);
    request["Sql"] = json!(sql);
    let answered = emulator.execute_and_wait(&request).await;
    assert_eq!(
        answered["Status"], "FINISHED",
        "case {database:?} {sql:?}: the statement building the catalogue must finish, got \
         {answered}"
    );
}

/// The catalogue every case below reads: on the cluster, `dev` with a created
/// schema and two tables, beside a second database; each walk then has a page
/// after its first.
async fn catalogued() -> Emulator {
    let emulator = Emulator::new();
    for sql in [
        "CREATE SCHEMA sales",
        "CREATE TABLE sales.orders (id INTEGER)",
        "CREATE TABLE people (id INTEGER)",
    ] {
        emulator.run(sql).await;
    }
    run_on(&emulator, &cluster(), LEDGER, "CREATE TABLE entries (id INTEGER)").await;
    emulator
}

/// Present `operation` with `token` beside the members of `base`, and hold the
/// answer to the catalogue family's refusal.
async fn assert_refused(
    emulator: &Emulator,
    case: &str,
    operation: &str,
    base: &Value,
    token: &str,
) {
    let mut request = base.clone();
    request["NextToken"] = json!(token);
    let (status, response) = emulator.call(operation, &request).await;
    assert_eq!(
        status, 400,
        "case {case} ({operation} {token:?}): expected 400, got {status} {response}"
    );
    assert_eq!(
        error_code(&response),
        "ValidationException",
        "case {case} ({operation} {token:?}): expected ValidationException, got {response}"
    );
    assert_eq!(
        message(&response),
        Some(CATALOGUE),
        "case {case} ({operation} {token:?}): expected {CATALOGUE:?}, got {response}"
    );
}

/// Walk the first page of `operation`'s listing one entry at a time and answer
/// the token that listing ISSUED to resume it.
async fn issued_token(emulator: &Emulator, case: &str, operation: &str, base: &Value) -> String {
    let mut request = base.clone();
    request["MaxResults"] = json!(1);
    let page = emulator.ok(operation, &request).await;
    page["NextToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case} ({operation}): a page filled to the size asked for must carry the \
                 token that resumes the walk, got {page}"
            )
        })
        .to_string()
}

/// RULE: the refusal of a token no catalogue read issued does not depend on what
/// else the request carries — every page size the member admits, every name
/// pattern the operation documents, either warehouse selector and either
/// authorization method answer the same status, the same code and the same words.
#[tokio::test]
async fn an_unissued_catalogue_token_is_refused_in_the_same_words_whatever_else_the_request_carries(
) {
    let emulator = catalogued().await;
    // The same database on the serverless selector, so the rows that name a
    // workgroup reach their token check rather than an absent endpoint.
    run_on(&emulator, &workgroup(), DEV, "CREATE TABLE marker (id INTEGER)").await;

    // Each row is a catalogue reader and a request shape that reaches its token
    // check: the bare connection, each published bound of `MaxResults` (range
    // 0..1000 on every catalogue reader's `MaxResults`), each name pattern the
    // operation documents, the other warehouse selector, and the authorization
    // that names no method at all — the caller's own temporary credentials.
    // Source for the members and the bound:
    // `smithy_query(query="operation",operation="ListDatabases,ListSchemas,ListTables,DescribeTable")`.
    let mut shapes: Vec<(&str, Value)> = vec![
        ("ListDatabases", connect(&cluster(), DEV)),
        ("ListDatabases", with(&cluster(), DEV, "MaxResults", json!(0))),
        ("ListDatabases", with(&cluster(), DEV, "MaxResults", json!(1))),
        (
            "ListDatabases",
            with(&cluster(), DEV, "MaxResults", json!(1000)),
        ),
        ("ListDatabases", connect(&workgroup(), DEV)),
        (
            "ListDatabases",
            connect(&json!({"ClusterIdentifier": CLUSTER}), DEV),
        ),
        ("ListSchemas", connect(&cluster(), DEV)),
        ("ListSchemas", with(&cluster(), DEV, "MaxResults", json!(0))),
        (
            "ListSchemas",
            with(&cluster(), DEV, "MaxResults", json!(1000)),
        ),
        (
            "ListSchemas",
            with(&cluster(), DEV, "SchemaPattern", json!("s%")),
        ),
        ("ListSchemas", connect(&workgroup(), DEV)),
        ("ListTables", connect(&cluster(), DEV)),
        ("ListTables", with(&cluster(), DEV, "MaxResults", json!(0))),
        (
            "ListTables",
            with(&cluster(), DEV, "MaxResults", json!(1000)),
        ),
        (
            "ListTables",
            with(&cluster(), DEV, "SchemaPattern", json!("sal_s")),
        ),
        (
            "ListTables",
            with(&cluster(), DEV, "TablePattern", json!("%o%")),
        ),
        ("ListTables", connect(&workgroup(), DEV)),
        ("DescribeTable", connect(&cluster(), DEV)),
        (
            "DescribeTable",
            with(&cluster(), DEV, "Table", json!("people")),
        ),
        (
            "DescribeTable",
            with(&cluster(), DEV, "MaxResults", json!(1000)),
        ),
    ];
    // The reader of one table's columns, addressed by both of its name filters.
    let mut both_filters = connect(&cluster(), DEV);
    both_filters["Schema"] = json!("sales");
    both_filters["Table"] = json!("orders");
    shapes.push(("DescribeTable", both_filters));

    for (operation, base) in &shapes {
        for token in FORGED {
            assert_refused(&emulator, "an unissued token", operation, base, token).await;
        }
    }

    // The control the refusals are read against: every one of those shapes,
    // asked for its page with NO token, is served — so what each refusal above
    // is about is the token and never the shape it arrived in.
    for (operation, base) in &shapes {
        let served = emulator.ok(operation, base).await;
        assert!(
            served.get("Message").is_none(),
            "case a token-less request ({operation} {base}): it must be served, got {served}"
        );
    }
}

/// `base`'s connection to `database`, plus one more member.
fn with(target: &Value, database: &str, member: &str, value: Value) -> Value {
    let mut request = connect(target, database);
    request[member] = value;
    request
}

/// RULE: a token is a position in the walk it was issued for, so a token this
/// service really minted for ANOTHER catalogue walk — another reader, another
/// warehouse, another database, or the same listing under a different name
/// pattern — is refused exactly as a forged one is, in the catalogue family's
/// words; and each of those tokens still resolves on the walk it belongs to.
#[tokio::test]
async fn a_token_another_catalogue_walk_issued_is_refused_like_a_forged_one() {
    let emulator = catalogued().await;
    // The same database name on a second warehouse, so one warehouse's walk of
    // its databases can be presented to the other's.
    run_on(&emulator, &other_cluster(), DEV, "CREATE TABLE marker (id INTEGER)").await;

    // Each walk below is a real page this emulator served, so each token is one
    // it really issued.
    let dev_schemas = connect(&cluster(), DEV);
    let narrowed_schemas = with(&cluster(), DEV, "SchemaPattern", json!("s%"));
    let dev_tables = connect(&cluster(), DEV);
    let narrowed_tables = with(&cluster(), DEV, "TablePattern", json!("people"));
    let dev_columns = with(&cluster(), DEV, "Table", json!("people"));

    let databases_here = issued_token(
        &emulator,
        "the databases of this warehouse",
        "ListDatabases",
        &connect(&cluster(), DEV),
    )
    .await;
    let databases_there = issued_token(
        &emulator,
        "the databases of the other warehouse",
        "ListDatabases",
        &connect(&other_cluster(), DEV),
    )
    .await;
    let schemas = issued_token(&emulator, "the schemas of dev", "ListSchemas", &dev_schemas).await;
    let schemas_narrowed = issued_token(
        &emulator,
        "the schemas of dev under a pattern",
        "ListSchemas",
        &narrowed_schemas,
    )
    .await;
    let tables = issued_token(&emulator, "the tables of dev", "ListTables", &dev_tables).await;
    let tables_narrowed = issued_token(
        &emulator,
        "the tables of dev under a pattern",
        "ListTables",
        &narrowed_tables,
    )
    .await;
    let columns = issued_token(
        &emulator,
        "the columns of one table",
        "DescribeTable",
        &dev_columns,
    )
    .await;

    // Each row is a walk, and a token the service issued for a DIFFERENT one.
    // The rows differ along WHAT makes the walks different: the reader, the
    // warehouse, the database, the name pattern.
    let foreign: Vec<(&str, &str, Value, &String)> = vec![
        (
            "a databases walk's token on a schemas walk",
            "ListSchemas",
            dev_schemas.clone(),
            &databases_here,
        ),
        (
            "a schemas walk's token on a databases walk",
            "ListDatabases",
            connect(&cluster(), DEV),
            &schemas,
        ),
        (
            "another warehouse's databases walk",
            "ListDatabases",
            connect(&cluster(), DEV),
            &databases_there,
        ),
        (
            "a narrowed schemas walk's token on the whole one",
            "ListSchemas",
            dev_schemas.clone(),
            &schemas_narrowed,
        ),
        (
            "another database's schemas walk",
            "ListSchemas",
            connect(&cluster(), LEDGER),
            &schemas,
        ),
        (
            "a schemas walk's token on a tables walk",
            "ListTables",
            dev_tables.clone(),
            &schemas,
        ),
        (
            "a narrowed tables walk's token on the whole one",
            "ListTables",
            dev_tables.clone(),
            &tables_narrowed,
        ),
        (
            "another database's tables walk",
            "ListTables",
            connect(&cluster(), LEDGER),
            &tables,
        ),
        (
            "a column walk's token on a tables walk",
            "ListTables",
            dev_tables.clone(),
            &columns,
        ),
        (
            "a tables walk's token on a column walk",
            "DescribeTable",
            dev_columns.clone(),
            &tables,
        ),
    ];

    for (case, operation, base, token) in &foreign {
        assert_refused(&emulator, case, operation, base, token).await;
    }

    // And every one of those tokens is a real token: presented to the walk it
    // WAS minted for, it is served.
    let own: Vec<(&str, &str, Value, &String)> = vec![
        (
            "the databases of this warehouse",
            "ListDatabases",
            connect(&cluster(), DEV),
            &databases_here,
        ),
        (
            "the databases of the other warehouse",
            "ListDatabases",
            connect(&other_cluster(), DEV),
            &databases_there,
        ),
        (
            "the schemas of dev",
            "ListSchemas",
            dev_schemas,
            &schemas,
        ),
        (
            "the schemas of dev under a pattern",
            "ListSchemas",
            narrowed_schemas,
            &schemas_narrowed,
        ),
        ("the tables of dev", "ListTables", dev_tables, &tables),
        (
            "the tables of dev under a pattern",
            "ListTables",
            narrowed_tables,
            &tables_narrowed,
        ),
        (
            "the columns of one table",
            "DescribeTable",
            dev_columns,
            &columns,
        ),
    ];

    for (case, operation, base, token) in &own {
        let mut request = base.clone();
        request["MaxResults"] = json!(1);
        request["NextToken"] = json!(token);
        let page = emulator.ok(operation, &request).await;
        assert!(
            page.get("Message").is_none(),
            "case {case} ({operation}): the token this walk issued must resolve on it, got {page}"
        );
    }
}

/// RULE: the refusal costs the caller nothing but the rejected call — the token
/// the walk DID issue keeps resolving to the page it was minted for, and the
/// catalogue the reader reports is the same before and after.
#[tokio::test]
async fn a_refused_catalogue_token_leaves_the_walk_the_listing_issued_alone() {
    let emulator = catalogued().await;

    // Each row is a catalogue listing, the request that walks it, and the member
    // its page arrives in.
    let walks: [(&str, Value, &str); 3] = [
        ("ListDatabases", connect(&cluster(), DEV), "Databases"),
        ("ListSchemas", connect(&cluster(), DEV), "Schemas"),
        ("ListTables", connect(&cluster(), DEV), "Tables"),
    ];

    for (operation, base, member) in &walks {
        let whole = emulator.ok(operation, base).await;
        assert!(
            list(&whole, member).len() > 1,
            "case {operation}: the catalogue must hold more than one {member} entry for a walk to \
             have a second page, got {whole}"
        );

        let mut paging = base.clone();
        paging["MaxResults"] = json!(1);
        let first = emulator.ok(operation, &paging).await;
        let issued = first["NextToken"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {operation}: a filled page must carry the token that resumes the walk, got {first}")
            })
            .to_string();

        // Every form of a token the service did not issue, presented mid-walk.
        for token in FORGED {
            assert_refused(&emulator, "a forged token mid-walk", operation, &paging, token).await;
        }

        // The token the walk issued still resolves — twice, to the same page,
        // and to a page that continues the walk rather than restarting it.
        let mut resumed = paging.clone();
        resumed["NextToken"] = json!(issued);
        let second = emulator.ok(operation, &resumed).await;
        let again = emulator.ok(operation, &resumed).await;
        assert_eq!(
            second[*member], again[*member],
            "case {operation} \"an issued token after a refusal\": it must keep resolving to the \
             same page, got {second} then {again}"
        );
        assert_ne!(
            second[*member], first[*member],
            "case {operation} \"an issued token after a refusal\": the resumed page must continue \
             the walk, got {second} after {first}"
        );

        // And nothing of the catalogue was consumed, hidden or created by the
        // refusals.
        let afterwards = emulator.ok(operation, base).await;
        assert_eq!(
            afterwards[*member], whole[*member],
            "case {operation}: the refusals must leave the catalogue the reader reports alone, \
             got {afterwards} after {whole}"
        );
    }
}
