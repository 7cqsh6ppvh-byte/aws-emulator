// SPDX-License-Identifier: CC0-1.0

//! What a VALUE a PartiQL statement carries is held to, and how a call in its `SET` clause
//! is refused for the number of arguments it was given — both driven end to end over the
//! wire.
//!
//! Two rules, each asserted over the class it generalises over:
//!
//! * the documented nesting quota is 32 levels of attribute nesting
//!   (<https://docs.aws.amazon.com/amazondynamodb/latest/developerguide/Limits.html>), counted
//!   from the ATTRIBUTE a value is stored under — so a document at the quota is stored and
//!   reads back whole, whichever surface wrote it and whether the statement spelled it or
//!   bound it to a `?` marker, and one level past it is refused with the quota's fixed
//!   sentence — the quota and the clause that says what about the item was too deeply nested,
//!   stated bare, without the validation envelope a write's clause carries;
//! * `set_add`, `set_delete` and `list_append` each take exactly two arguments
//!   (<https://docs.aws.amazon.com/amazondynamodb/latest/developerguide/ql-reference.update.html>),
//!   and a call given any other number is refused with the function's name in upper case and
//!   the position the statement spells the CALL at — its line, column and token width, every
//!   part of it a fact of the text the request sent.
//!
//! Every position a row expects is COMPUTED from the statement it sends, and every depth is
//! built from the quota rather than written down, so a row asserts the rule and not one
//! transcribed figure.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, emulator, error_code, message, ok};
use crate::table_items::create_active_table;

/// The table every row writes to: one string partition key.
const TABLE: &str = "PartiqlValueRules";

/// The documented ceiling on attribute nesting: "DynamoDB supports nested attributes up to
/// 32 levels deep" (the Developer Guide's limits page).
const MAX_NESTING_LEVELS: usize = 32;

/// AWS's fixed sentence for a value that nests past the quota, as a STATEMENT earns it: the
/// quota's own sentence — the quota and its detail clause — stated bare, the way this surface
/// states every refusal about a statement, without the validation envelope the item API's
/// clause carries.
const NESTING_EXCEEDED: &str = "Nesting Levels have exceeded supported limits: Attributes in \
                                the item have nested levels beyond supported limit";

/// A value nesting `levels` levels deep: `levels - 1` wrapping maps around one scalar leaf,
/// which is the level the leaf itself stands at.
fn nested(levels: usize) -> Value {
    let mut value = json!({"S": "leaf"});
    for _ in 1..levels {
        value = json!({"M": {"k": value}});
    }
    value
}

/// The same document as a statement SPELLS it: `levels - 1` tuple literals around the leaf.
fn spelled(levels: usize) -> String {
    let mut text = "'leaf'".to_string();
    for _ in 1..levels {
        text = format!("{{'k': {text}}}");
    }
    text
}

/// Where `run` sits in `statement`, as a positioned refusal reports it:
/// `<line>:<column>:<length>`, counted in characters from 1 over the ONE TOKEN the refused
/// call opens at.
fn position_of(statement: &str, run: &str) -> String {
    let offset = statement
        .find(run)
        .unwrap_or_else(|| panic!("the run {run:?} is not in the statement {statement:?}"));
    let line = 1 + statement[..offset].matches('\n').count();
    let line_start = statement[..offset]
        .rfind('\n')
        .map_or(0, |break_at| break_at + 1);
    let column = 1 + statement[line_start..offset].chars().count();
    format!("{line}:{column}:{}", run.chars().count())
}

/// The emulator holding that table, with one item carrying a set and a list to change.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE, "Item": {
            "pk": {"S": "seed"},
            "tags": {"SS": ["a"]},
            "parts": {"L": [{"S": "zero"}]},
        }}),
    )
    .await;
    router
}

/// The 400 `ValidationException` message one refused call carries.
async fn refused(router: &MultiServiceRouter, case: &str, body: Value) -> String {
    let (status, answered) = call(router, "ExecuteStatement", body).await;
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected a 400 ValidationException, got {status} with {answered}"
    );
    message(&answered)
}

/// The item `partition` holds, read back through `GetItem`.
async fn stored(router: &MultiServiceRouter, partition: &str) -> Value {
    let read = ok(
        router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": partition}}}),
    )
    .await;
    read.get("Item").cloned().unwrap_or(Value::Null)
}

#[tokio::test]
async fn a_statement_stores_a_document_at_the_documented_nesting_quota() {
    let router = seeded().await;

    // The rows differ along the depth (one inside the quota, the quota itself) and along how
    // the statement carries the document: bound to a `?` marker, spelled out as a literal,
    // and assigned by an UPDATE rather than carried by an INSERT.
    for levels in [MAX_NESTING_LEVELS - 1, MAX_NESTING_LEVELS] {
        let partition = format!("bound-{levels}");
        let answered = call(
            &router,
            "ExecuteStatement",
            json!({
                "Statement": format!("INSERT INTO \"{TABLE}\" VALUE {{'pk': ?, 'v': ?}}"),
                "Parameters": [{"S": partition.clone()}, nested(levels)],
            }),
        )
        .await;
        assert_eq!(
            answered.0, 200,
            "case a bound document of {levels} levels: expected it stored, got {answered:?}"
        );
        assert_eq!(
            stored(&router, &partition).await["v"],
            nested(levels),
            "case a bound document of {levels} levels: it must read back whole"
        );

        let partition = format!("spelled-{levels}");
        let statement = format!(
            "INSERT INTO \"{TABLE}\" VALUE {{'pk': '{partition}', 'v': {}}}",
            spelled(levels)
        );
        let answered = call(&router, "ExecuteStatement", json!({"Statement": statement})).await;
        assert_eq!(
            answered.0, 200,
            "case a spelled document of {levels} levels: expected it stored, got {answered:?}"
        );
        assert_eq!(
            stored(&router, &partition).await["v"],
            nested(levels),
            "case a spelled document of {levels} levels: it must read back whole"
        );

        let partition = format!("updated-{levels}");
        ok(
            &router,
            "PutItem",
            json!({"TableName": TABLE, "Item": {"pk": {"S": partition.clone()}}}),
        )
        .await;
        let answered = call(
            &router,
            "ExecuteStatement",
            json!({
                "Statement": format!("UPDATE \"{TABLE}\" SET v = ? WHERE pk = ?"),
                "Parameters": [nested(levels), {"S": partition.clone()}],
            }),
        )
        .await;
        assert_eq!(
            answered.0, 200,
            "case an assigned document of {levels} levels: expected it stored, got {answered:?}"
        );
        assert_eq!(
            stored(&router, &partition).await["v"],
            nested(levels),
            "case an assigned document of {levels} levels: it must read back whole"
        );
    }

    // The classic write path takes the same document, so the two surfaces agree about which
    // items exist.
    let answered = call(
        &router,
        "PutItem",
        json!({"TableName": TABLE, "Item": {"pk": {"S": "put-at-the-quota"},
                                            "v": nested(MAX_NESTING_LEVELS)}}),
    )
    .await;
    assert_eq!(
        answered.0, 200,
        "case the item API at the quota: expected it stored, got {answered:?}"
    );
}

#[tokio::test]
async fn a_statement_carrying_a_document_past_the_quota_is_refused_with_the_quotas_sentence() {
    let router = seeded().await;

    let past = MAX_NESTING_LEVELS + 1;
    // The rows differ along how the statement carries the document and along the verb that
    // writes it; every one of them is one level past the quota.
    for (case, body) in [
        (
            "bound to an INSERT's marker",
            json!({
                "Statement": format!("INSERT INTO \"{TABLE}\" VALUE {{'pk': ?, 'v': ?}}"),
                "Parameters": [{"S": "past-bound"}, nested(past)],
            }),
        ),
        (
            "spelled inside an INSERT's tuple",
            json!({
                "Statement": format!(
                    "INSERT INTO \"{TABLE}\" VALUE {{'pk': 'past-spelled', 'v': {}}}",
                    spelled(past)
                ),
            }),
        ),
        (
            "bound to an UPDATE's marker",
            json!({
                "Statement": format!("UPDATE \"{TABLE}\" SET v = ? WHERE pk = ?"),
                "Parameters": [nested(past), {"S": "seed"}],
            }),
        ),
        (
            "spelled in an UPDATE's assignment",
            json!({
                "Statement": format!(
                    "UPDATE \"{TABLE}\" SET v = {} WHERE pk = 'seed'",
                    spelled(past)
                ),
            }),
        ),
        (
            "compared against in a SELECT",
            json!({
                "Statement": format!("SELECT * FROM \"{TABLE}\" WHERE v = ?"),
                "Parameters": [nested(past)],
            }),
        ),
    ] {
        let stated = refused(&router, case, body).await;
        assert_eq!(
            stated, NESTING_EXCEEDED,
            "case {case:?}: expected the quota's sentence, got {stated:?}"
        );
    }

    // Nothing of the refused writes landed, and the seeded item is untouched.
    for partition in ["past-bound", "past-spelled"] {
        assert_eq!(
            stored(&router, partition).await,
            Value::Null,
            "case {partition}: a refused statement stores nothing"
        );
    }
    assert_eq!(
        stored(&router, "seed").await["v"],
        Value::Null,
        "the refused assignments must leave the stored item as it was"
    );
}

#[tokio::test]
async fn a_two_argument_call_is_refused_by_its_arity_and_the_position_it_opens_at() {
    let router = seeded().await;

    // The rows differ along the function called, how many arguments it was given (one and
    // three, either side of the two it takes), WHERE the call stands in the statement — a
    // table name of another length moves the column, and a line break moves the line — and
    // the attribute changed.
    let rows: Vec<(&str, String, &str)> = vec![
        (
            "set_add given three arguments",
            format!(
                "UPDATE \"{TABLE}\" SET tags = set_add(tags, <<'b'>>, <<'c'>>) WHERE pk = 'seed'"
            ),
            "set_add",
        ),
        (
            "set_add given one argument",
            format!("UPDATE \"{TABLE}\" SET tags = set_add(tags) WHERE pk = 'seed'"),
            "set_add",
        ),
        (
            "set_add given no argument at all",
            format!("UPDATE \"{TABLE}\" SET tags = set_add() WHERE pk = 'seed'"),
            "set_add",
        ),
        (
            "set_delete given three arguments",
            format!(
                "UPDATE \"{TABLE}\" SET tags = set_delete(tags, <<'a'>>, <<'b'>>) WHERE pk = \
                 'seed'"
            ),
            "set_delete",
        ),
        (
            "set_delete given one argument",
            format!("UPDATE \"{TABLE}\" SET tags = set_delete(tags) WHERE pk = 'seed'"),
            "set_delete",
        ),
        (
            "list_append given three arguments",
            format!(
                "UPDATE \"{TABLE}\" SET parts = list_append(parts, ['one'], ['two']) WHERE pk = \
                 'seed'"
            ),
            "list_append",
        ),
        (
            "list_append given one argument",
            format!("UPDATE \"{TABLE}\" SET parts = list_append(parts) WHERE pk = 'seed'"),
            "list_append",
        ),
        (
            "the call on a second line",
            format!(
                "UPDATE \"{TABLE}\"\n  SET tags = set_add(tags, <<'b'>>, <<'c'>>)\n  WHERE pk = \
                 'seed'"
            ),
            "set_add",
        ),
        (
            "the call after a longer attribute name",
            format!(
                "UPDATE \"{TABLE}\" SET tags = set_add(tags, <<'b'>>, <<'c'>>, <<'d'>>) WHERE pk \
                 = 'seed'"
            ),
            "set_add",
        ),
    ];

    for (case, statement, function) in rows {
        let stated = refused(&router, case, json!({"Statement": statement.clone()})).await;
        let expected = format!(
            "{} must have exactly two arguments at {}",
            function.to_uppercase(),
            position_of(&statement, function)
        );
        assert_eq!(
            stated, expected,
            "case {case:?} ({statement}): expected {expected:?}, got {stated:?}"
        );
    }

    // A call given its two arguments is applied, so the refusals above are about the ARITY
    // and not about the functions.
    for (case, statement, attribute, expected) in [
        (
            "set_add with its two arguments",
            format!("UPDATE \"{TABLE}\" SET tags = set_add(tags, <<'b'>>) WHERE pk = 'seed'"),
            "tags",
            json!({"SS": ["a", "b"]}),
        ),
        (
            "set_delete with its two arguments",
            format!("UPDATE \"{TABLE}\" SET tags = set_delete(tags, <<'a'>>) WHERE pk = 'seed'"),
            "tags",
            json!({"SS": ["b"]}),
        ),
        (
            "list_append with its two arguments",
            format!(
                "UPDATE \"{TABLE}\" SET parts = list_append(parts, ['one']) WHERE pk = 'seed'"
            ),
            "parts",
            json!({"L": [{"S": "zero"}, {"S": "one"}]}),
        ),
    ] {
        let answered = call(
            &router,
            "ExecuteStatement",
            json!({"Statement": statement.clone()}),
        )
        .await;
        assert_eq!(
            answered.0, 200,
            "case {case:?} ({statement}): expected it served, got {answered:?}"
        );
        assert_eq!(
            stored(&router, "seed").await[attribute],
            expected,
            "case {case:?}: expected {attribute} to hold {expected}"
        );
    }
}
