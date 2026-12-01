// SPDX-License-Identifier: CC0-1.0

//! WHICH parse defect a statement that stops after an INFIX OPERATOR is refused for.
//!
//! RULE under test: a PartiQL statement this surface cannot parse is refused with HTTP 400
//! `ValidationException` carrying the fixed text "Statement wasn't well formed, can't be
//! processed: " followed by the parser's phrase for what was wrong — so the phrase is part
//! of the message and has to be the phrase for THAT defect. An infix operator whose
//! right-hand side the statement does not spell at all states no expression for the
//! operator to relate its left side to, and that is the defect reported: "Missing
//! right-hand side expression of infix operator". A token that IS there and the grammar
//! cannot admit remains what that token IS: one of the dialect's operators, one of its
//! other keywords, or a term.
//!
//! The rows differ along what the rule generalises over: the infix OPERATOR left dangling
//! (the two boolean connectives, every comparison operator, and the two arithmetic
//! operators a `SET` clause joins its operands with), the STATEMENT KIND carrying it
//! (`SELECT`, `UPDATE`, `DELETE`), and the surface the statement arrived on
//! (`ExecuteStatement`, `BatchExecuteStatement`, `ExecuteTransaction`). The controls at the
//! end are the positions whose defect is NOT this one — a clause keyword with nothing after
//! it, an operator word standing where an operand belongs, and a clause keyword standing
//! there — plus the same statements completed, which are served.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, describe_when_active, emulator, error_code, message, ok};

/// The table every statement addresses: one string partition key, one seeded item.
const TABLE: &str = "StatementInfixOperands";

/// The emulator with the table and one item in place, so no row is refused for its table
/// or its key instead of for the rule under test.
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
        json!({"TableName": TABLE,
               "Item": {"pk": {"S": "seed"}, "flag": {"N": "1"}, "note": {"S": "text"}}}),
    )
    .await;
    router
}

/// The whole message a statement earns for the parse defect `reason`.
fn parse_failure(reason: &str) -> String {
    format!("Statement wasn't well formed, can't be processed: {reason}")
}

/// The phrase for an infix operator the statement states no right-hand side for.
fn missing_right_hand_side() -> String {
    parse_failure("Missing right-hand side expression of infix operator")
}

/// Drive one statement through `ExecuteStatement` and answer what it was refused with.
async fn refused(router: &MultiServiceRouter, case: &str, statement: &str) -> String {
    let (status, answered) = call(
        router,
        "ExecuteStatement",
        json!({"Statement": statement}),
    )
    .await;
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected 400 ValidationException, got {status} with {answered}"
    );
    message(&answered)
}

/// Every statement that stops after an infix operator: the operator left dangling, and the
/// statement that leaves it so.
fn statements_stopping_after_an_infix_operator() -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = Vec::new();
    // The boolean connectives, over each statement kind that reads a predicate.
    for connective in ["AND", "OR"] {
        rows.push((
            format!("a select whose predicate ends with {connective}"),
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'seed' {connective}"),
        ));
        rows.push((
            format!("an update whose predicate ends with {connective}"),
            format!(
                "UPDATE \"{TABLE}\" SET flag = 2 WHERE pk = 'seed' {connective}"
            ),
        ));
        rows.push((
            format!("a delete whose predicate ends with {connective}"),
            format!("DELETE FROM \"{TABLE}\" WHERE pk = 'seed' {connective}"),
        ));
    }
    // Every comparison operator the predicate grammar reads, left without its right
    // operand.
    for operator in ["=", "<>", "<", "<=", ">", ">="] {
        rows.push((
            format!("a select whose comparison ends with {operator}"),
            format!("SELECT * FROM \"{TABLE}\" WHERE pk {operator}"),
        ));
    }
    // The two arithmetic operators a `SET` clause joins its operands with.
    for operator in ["+", "-"] {
        rows.push((
            format!("an update whose assignment ends with {operator}"),
            format!("UPDATE \"{TABLE}\" SET flag = flag {operator}"),
        ));
    }
    // And one deeper in a predicate, so the rule is not about the last clause only.
    rows.push((
        "a select whose grouped predicate ends with AND".to_string(),
        format!("SELECT * FROM \"{TABLE}\" WHERE (pk = 'seed' AND"),
    ));
    rows
}

/// RULE: every infix operator the statement states no right-hand side for earns the
/// phrase for that defect.
#[tokio::test]
async fn a_statement_stopping_after_an_infix_operator_reports_the_missing_right_hand_side() {
    let router = seeded().await;
    let expected = missing_right_hand_side();

    for (case, statement) in statements_stopping_after_an_infix_operator() {
        let stated = refused(&router, &case, &statement).await;
        assert_eq!(
            stated, expected,
            "case {case:?} ({statement:?}): expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE: the same phrase on the other two surfaces that run a statement, which read it
/// through the same parser.
#[tokio::test]
async fn the_batch_and_transaction_surfaces_report_the_same_missing_right_hand_side() {
    let router = seeded().await;
    let statement = format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'seed' AND");
    let expected = missing_right_hand_side();

    // A BATCH answers per slot: the statement's own refusal is reported in the response
    // it earned rather than as the request's refusal, carrying the same message.
    let batched = ok(
        &router,
        "BatchExecuteStatement",
        json!({"Statements": [{"Statement": statement}]}),
    )
    .await;
    assert_eq!(
        batched["Responses"][0]["Error"]["Message"],
        json!(expected),
        "case a batched statement ending with AND: expected {expected:?}, got {batched}"
    );

    // A TRANSACTION names the slot the statement was sent in and then states the same
    // defect.
    let (status, answered) = call(
        &router,
        "ExecuteTransaction",
        json!({"TransactStatements": [{"Statement": statement}]}),
    )
    .await;
    let transacted = format!("Validation failed in TransactStatements[0]: {expected}");
    assert_eq!(
        (status, error_code(&answered).as_str(), message(&answered)),
        (400, "ValidationException", transacted.clone()),
        "case a transacted statement ending with AND: expected {transacted:?}, got {status} \
         with {answered}"
    );
}

/// The CONTROLS: the positions whose defect is a different one keep their own phrase, so
/// the rows above are this defect rather than one phrase for every parse failure.
#[tokio::test]
async fn the_positions_that_are_not_a_dangling_infix_operator_keep_their_own_phrase() {
    let router = seeded().await;

    // (case, the statement, the phrase it must earn)
    let rows: Vec<(&str, String, String)> = vec![
        (
            "a clause keyword with nothing after it",
            format!("SELECT * FROM \"{TABLE}\" WHERE"),
            parse_failure("Unexpected term"),
        ),
        (
            "an update whose clause keyword has nothing after it",
            format!("UPDATE \"{TABLE}\" SET flag = 2 WHERE"),
            parse_failure("Unexpected term"),
        ),
        (
            "a negation with nothing after it",
            format!("SELECT * FROM \"{TABLE}\" WHERE NOT"),
            parse_failure("Unexpected term"),
        ),
        (
            "a group opened and never closed",
            format!("SELECT * FROM \"{TABLE}\" WHERE ("),
            parse_failure("Unexpected term"),
        ),
        (
            "a comparison whose right-hand side is an operator word",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = LIKE"),
            parse_failure("Unexpected operator"),
        ),
        (
            "a predicate that opens with an operator word",
            format!("SELECT * FROM \"{TABLE}\" WHERE IS NULL"),
            parse_failure("Unexpected operator"),
        ),
        (
            "a predicate that opens with a clause keyword",
            format!("SELECT * FROM \"{TABLE}\" WHERE ORDER BY pk"),
            parse_failure("Unexpected keyword"),
        ),
        (
            "a comparison whose right-hand side is a clause keyword",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = GROUP"),
            parse_failure("Unexpected keyword"),
        ),
    ];

    for (case, statement, expected) in rows {
        let stated = refused(&router, case, &statement).await;
        assert_eq!(
            stated, expected,
            "case {case:?} ({statement:?}): expected {expected:?}, got {stated:?}"
        );
    }
}

/// The other CONTROL: each dangling form COMPLETED is served, so the rows above are the
/// missing right-hand side and not a blanket refusal of the operators themselves.
#[tokio::test]
async fn the_same_statements_with_a_right_hand_side_are_served() {
    let router = seeded().await;

    // (case, the statement, how many items it answers)
    let rows: Vec<(&str, String, usize)> = vec![
        (
            "a conjunction with both sides",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'seed' AND flag = 1"),
            1,
        ),
        (
            "a disjunction with both sides",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'seed' OR flag = 9"),
            1,
        ),
        (
            "a comparison with its right operand",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'seed'"),
            1,
        ),
        (
            "an ordering with its right operand",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'seed' AND flag >= 1"),
            1,
        ),
        (
            "a grouped conjunction with both sides",
            format!("SELECT * FROM \"{TABLE}\" WHERE (pk = 'seed' AND flag = 1)"),
            1,
        ),
    ];

    for (case, statement, answered_items) in rows {
        let served = ok(
            &router,
            "ExecuteStatement",
            json!({"Statement": statement}),
        )
        .await;
        assert_eq!(
            served["Items"].as_array().map(Vec::len),
            Some(answered_items),
            "case {case:?} ({statement:?}): expected {answered_items} item(s), got {served}"
        );
    }

    // And the arithmetic a `SET` clause joins with, completed: the write lands.
    ok(
        &router,
        "ExecuteStatement",
        json!({"Statement":
               format!("UPDATE \"{TABLE}\" SET flag = flag + 1 WHERE pk = 'seed'")}),
    )
    .await;
    let read = ok(
        &router,
        "ExecuteStatement",
        json!({"Statement": format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'seed'")}),
    )
    .await;
    assert_eq!(
        read["Items"][0]["flag"],
        json!({"N": "2"}),
        "case an assignment with its right operand: the sum was stored, got {read}"
    );
}
