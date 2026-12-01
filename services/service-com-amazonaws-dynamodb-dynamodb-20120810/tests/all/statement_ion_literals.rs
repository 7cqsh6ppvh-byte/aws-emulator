// SPDX-License-Identifier: CC0-1.0

//! How a statement that spells an ION LITERAL is refused.
//!
//! RULE under test: PartiQL embeds Ion with `` `backticks` ``, and this surface stores
//! DynamoDB attribute values rather than Ion values — every attribute value is a name-value
//! pair whose name is one of the `AttributeValue` union's data types
//! (`smithy_query(query="shape", shape="AttributeValue")`) — so a literal of Ion's own type
//! system denotes no value an item can hold. It is refused HTTP 400 `ValidationException`
//! stating "Ion Literals are not supported: " and then the ION TYPE the literal denotes,
//! the key of the document that holds it, and where the statement spells it as
//! `<line>:<column>:<width>` — never as a statement the parser could not read at all.
//!
//! The rows differ along what the rule generalises over: the Ion TYPE the literal denotes
//! (the data model's types, each over the spellings Ion defines for it), the DOCUMENT the
//! literal stands in (the statement's own and a nested one), the statement KIND carrying it
//! (`INSERT`, `UPDATE`) and WHERE in the text it sits — every expected position is computed
//! from the statement the row sends, so a row asserts the rule rather than a transcribed
//! number. The type each literal denotes is Ion's own for that text, read by Amazon's
//! implementation of the format rather than decided here.
//!
//! The controls are the same statements with a PartiQL literal in that position, which are
//! served, a backtick run the statement never closes, which stops the scan inside it, and
//! a run that is no ONE Ion value, which denotes no value to name a type for — both of
//! which carry no phrase at all.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, describe_when_active, emulator, error_code, message, ok};

/// The table every statement addresses: one string partition key, one seeded item.
const TABLE: &str = "StatementIonLiterals";

/// The emulator with the table and one item in place.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    ok(
        &router,
        "CreateTable",
        json!({"TableName": TABLE, "BillingMode": "PAY_PER_REQUEST",
               "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
               "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}]}),
    )
    .await;
    describe_when_active(&router, TABLE, TABLE).await;
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE, "Item": {"pk": {"S": "seed"}, "n": {"N": "1"}}}),
    )
    .await;
    router
}

/// Where `run` sits in `statement`, as a positioned refusal reports it:
/// `<line>:<column>:<width>`, counted in characters from 1 — computed from the statement
/// the row sends rather than written out.
fn position_of(statement: &str, run: &str) -> String {
    let offset = statement
        .find(run)
        .unwrap_or_else(|| panic!("{statement:?} should spell {run:?}"));
    let line = statement[..offset].matches('\n').count() + 1;
    let line_start = statement[..offset]
        .rfind('\n')
        .map_or(0, |break_at| break_at + 1);
    let column = statement[line_start..offset].chars().count() + 1;
    format!("{line}:{column}:{}", run.chars().count())
}

/// The whole message an Ion literal earns.
fn ion_literal(ion_type: &str, key: &str, at: &str) -> String {
    format!("Ion Literals are not supported: {ion_type} under key {key} at {at}")
}

/// Drive one statement and answer what it was refused with.
async fn refused(router: &MultiServiceRouter, case: &str, statement: &str) -> String {
    let (status, answered) =
        call(router, "ExecuteStatement", json!({"Statement": statement})).await;
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected 400 ValidationException, got {status} with {answered}"
    );
    message(&answered)
}

/// RULE: the refusal names the Ion type the literal denotes, over the types of the Ion
/// data model and over the spellings Ion defines for each of them.
#[tokio::test]
async fn an_ion_literal_is_refused_naming_the_ion_type_it_denotes() {
    let router = seeded().await;

    // (case, the literal as the statement spells it, the Ion type it denotes)
    let literals: Vec<(&str, &str, &str)> = vec![
        ("an integer", "`1`", "INT"),
        ("a negative integer", "`-7`", "INT"),
        ("a hexadecimal integer", "`0x1F`", "INT"),
        ("a binary integer", "`0b1010`", "INT"),
        ("an integer with digit separators", "`1_000`", "INT"),
        ("a float", "`1.5e0`", "FLOAT"),
        ("an infinity", "`+inf`", "FLOAT"),
        ("a negative infinity", "`-inf`", "FLOAT"),
        ("a not-a-number", "`nan`", "FLOAT"),
        ("a decimal", "`1.5d0`", "DECIMAL"),
        ("a real number, which Ion reads as a decimal", "`1.5`", "DECIMAL"),
        ("the null literal", "`null`", "NULL"),
        ("a typed null, which carries its own type", "`null.int`", "INT"),
        ("a boolean", "`true`", "BOOL"),
        ("a string", "`\"text\"`", "STRING"),
        ("a long string", "`'''text'''`", "STRING"),
        ("a symbol", "`'quoted'`", "SYMBOL"),
        ("a bare symbol", "`symbol`", "SYMBOL"),
        ("an annotated value, which is its own type", "`ann::5`", "INT"),
        ("a timestamp", "`2020-01-02T`", "TIMESTAMP"),
        ("a blob", "`{{aGk=}}`", "BLOB"),
        ("a clob", "`{{\"text\"}}`", "CLOB"),
        ("a list", "`[1, 2]`", "LIST"),
        ("an s-expression", "`(1 2)`", "SEXP"),
        ("a struct", "`{a: 1}`", "STRUCT"),
    ];

    for (case, literal, ion_type) in literals {
        let statement =
            format!("INSERT INTO \"{TABLE}\" VALUE {{'pk': 'ion', 'n': {literal}}}");
        let stated = refused(&router, case, &statement).await;
        let expected = ion_literal(ion_type, "root", &position_of(&statement, literal));
        assert_eq!(
            stated, expected,
            "case {case:?} ({statement:?}): expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE, the other side of it: a backtick run that is no ONE Ion value denotes no value for
/// a refusal to name, so it is the lexical defect the run is — the fixed text with no
/// phrase after it.
#[tokio::test]
async fn a_run_that_is_no_ion_value_is_the_lexical_defect_it_is() {
    let router = seeded().await;

    for (case, literal) in [
        ("a bare word carrying a dash, which Ion reads as two values", "`a-b`"),
        ("text outside Ion's identifier characters", "`ünïcode`"),
        ("two values in one run", "`1 2`"),
        ("an unclosed Ion container", "`[1`"),
    ] {
        let statement =
            format!("INSERT INTO \"{TABLE}\" VALUE {{'pk': 'ion', 'n': {literal}}}");
        let stated = refused(&router, case, &statement).await;
        assert_eq!(
            stated, "Statement wasn't well formed, can't be processed: ",
            "case {case:?} ({statement:?}): expected the fixed text with no phrase, got \
             {stated:?}"
        );
    }
}

/// RULE: the key the refusal names is the DOCUMENT the literal stands in, and the rule
/// holds wherever a statement spells a value.
#[tokio::test]
async fn the_refusal_names_the_document_the_literal_stands_in() {
    let router = seeded().await;

    // (case, the statement, the literal, the key the refusal must name)
    let rows: Vec<(&str, String, &str, &str)> = vec![
        (
            "the statement's own document",
            format!("INSERT INTO \"{TABLE}\" VALUE {{'pk': 'ion', 'n': `1`}}"),
            "`1`",
            "root",
        ),
        (
            "a nested document",
            format!("INSERT INTO \"{TABLE}\" VALUE {{'pk': 'ion', 'm': {{'inner': `1`}}}}"),
            "`1`",
            "m",
        ),
        (
            "a member of a list",
            format!("INSERT INTO \"{TABLE}\" VALUE {{'pk': 'ion', 'l': [`1`]}}"),
            "`1`",
            "l",
        ),
        (
            "the value an update assigns",
            format!("UPDATE \"{TABLE}\" SET n = `1` WHERE pk = 'seed'"),
            "`1`",
            "root",
        ),
        (
            "a literal spelled on a second line",
            format!("INSERT INTO \"{TABLE}\"\nVALUE {{'pk': 'ion', 'n': `1`}}"),
            "`1`",
            "root",
        ),
    ];

    for (case, statement, literal, key) in rows {
        let stated = refused(&router, case, &statement).await;
        let expected = ion_literal("INT", key, &position_of(&statement, literal));
        assert_eq!(
            stated, expected,
            "case {case:?} ({statement:?}): expected {expected:?}, got {stated:?}"
        );
    }
}

/// The CONTROLS: the same positions with a PartiQL literal are served, and a backtick run
/// the statement never closes is the run the scan stopped inside — which carries no phrase.
#[tokio::test]
async fn the_same_statements_without_an_ion_literal_are_served() {
    let router = seeded().await;

    ok(
        &router,
        "ExecuteStatement",
        json!({"Statement":
               format!("INSERT INTO \"{TABLE}\" VALUE {{'pk': 'served', 'n': 1}}")}),
    )
    .await;
    let read = ok(
        &router,
        "ExecuteStatement",
        json!({"Statement": format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'served'")}),
    )
    .await;
    assert_eq!(
        read["Items"][0]["n"],
        json!({"N": "1"}),
        "case a PartiQL number in the same position: expected the item written, got {read}"
    );

    ok(
        &router,
        "ExecuteStatement",
        json!({"Statement":
               format!("UPDATE \"{TABLE}\" SET n = 2 WHERE pk = 'seed'")}),
    )
    .await;

    // A run the statement never closes: the scan stops inside it, so there is no token to
    // name and the refusal states the fixed text with no phrase after it.
    let stated = refused(
        &router,
        "a backtick run the statement never closes",
        &format!("INSERT INTO \"{TABLE}\" VALUE {{'pk': 'ion', 'n': `1}}"),
    )
    .await;
    assert_eq!(
        stated, "Statement wasn't well formed, can't be processed: ",
        "case an unclosed Ion run: expected the fixed text with no phrase, got {stated:?}"
    );
}
