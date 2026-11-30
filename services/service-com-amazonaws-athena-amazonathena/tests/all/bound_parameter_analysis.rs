// SPDX-License-Identifier: CC0-1.0

//! What a VALUE bound to a statement's placeholder is, and what happens to one that cannot
//! stand where its placeholder sits.
//!
//! The rule under test: `ExecutionParameters` and the `USING` arguments of an `EXECUTE` carry
//! VALUES, applied "sequentially to the parameters in the query in the order in which the
//! parameters occur", and Athena ANALYSES the statement it is going to run together with the
//! values bound into it. A value that is a value binds and the execution answers the rows that
//! value selects; a value that is a LOGICAL expression over a term of another type is
//! ill-typed wherever it is placed, so the submission is accepted and the execution it minted
//! settles FAILED carrying the analysis's own reason — the type-mismatch class, located where
//! the value was written and naming the type the offending term actually has — with no result
//! set to read, which is why `GetQueryResults` for it is refused.
//!
//! That is also what makes the value a VALUE: text that would widen the statement's predicate
//! if it were spliced into it never selects a row, because it is never statement text.
//!
//! The rows of each table below differ along what the rule generalises over: how the value
//! arrives (as `ExecutionParameters` of an `EXECUTE`, as an argument the submission wrote, as
//! a value of a parameterized statement submitted on its own), which placeholder it binds to,
//! the connective the ill-typed value is written with, the type of its offending term, and the
//! values the rule leaves to bind.
//!
//! Driven over the wire through the same router the emulator boots.

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::catalog_sql::{
    ERROR_CATEGORY_USER, ERROR_TYPE_GENERIC_USER,
};
use service_com_amazonaws_athena_amazonathena::state::{
    QUERY_STATE_FAILED, QUERY_STATE_SUCCEEDED,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, create_work_group, error_code, message, router, settled, start};

/// Where the queries in these tests write their results.
const OUTPUT_LOCATION: &str = "s3://athena-results/bound-values/";

/// The wire error code a read of an execution that did not finish successfully is refused
/// with.
const INVALID_REQUEST: &str = "InvalidRequestException";

/// The query statement the prepared statements below stand for: one placeholder, compared
/// against the stored table's whole-number column.
const ONE_PLACEHOLDER: &str = "SELECT id, item FROM stocked WHERE id = ?";

/// Register the prepared statement `name` in `work_group`, standing for `query_statement`.
async fn create_statement(
    router: &MultiServiceRouter,
    work_group: &str,
    name: &str,
    query_statement: &str,
) {
    let (status, created) = call(
        router,
        "CreatePreparedStatement",
        &json!({
            "WorkGroup": work_group,
            "StatementName": name,
            "QueryStatement": query_statement,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the prepared statement {name} must be created, got {status} with {created:?}"
    );
}

/// A `StartQueryExecution` body submitting `sql` in `work_group` and `database`, carrying
/// `parameters` as its `ExecutionParameters` when it carries any at all.
fn submission(sql: &str, work_group: &str, database: &str, parameters: &[&str]) -> Value {
    let mut body = json!({
        "QueryString": sql,
        "WorkGroup": work_group,
        "QueryExecutionContext": { "Database": database },
        "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
    });
    if !parameters.is_empty() {
        body["ExecutionParameters"] = json!(parameters);
    }
    body
}

/// The rows of `id`'s result set, each as the values its `Datum`s carry, with the label row
/// a DML result set opens with dropped.
async fn rows_of(router: &MultiServiceRouter, case: &str, id: &str) -> Vec<Vec<String>> {
    let (status, body) = call(router, "GetQueryResults", &json!({ "QueryExecutionId": id })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetQueryResults must answer 200, got {status} with {body:?}"
    );
    body["ResultSet"]["Rows"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .skip(1)
        .map(|row| {
            row["Data"]
                .as_array()
                .unwrap_or(&Vec::new())
                .iter()
                .map(|datum| {
                    datum["VarCharValue"]
                        .as_str()
                        .unwrap_or("<no value>")
                        .to_string()
                })
                .collect()
        })
        .collect()
}

/// Write the table every statement here reads into the engine database `database`.
async fn seed(router: &MultiServiceRouter, work_group: &str, database: &str) {
    for sql in [
        "CREATE TABLE stocked (id integer, item varchar)",
        "INSERT INTO stocked VALUES (1, 'desk'), (2, 'lamp'), (3, 'chair')",
    ] {
        start(router, &submission(sql, work_group, database, &[])).await;
    }
}

/// One row of the binding table: what the case is about, the text the submission carried, the
/// values bound to its placeholders, and the rows the execution must answer.
type BindingCase<'c> = (&'c str, &'c str, Vec<&'c str>, Vec<Vec<&'c str>>);

/// A value that IS a value binds to the placeholder it is applied to, so the execution
/// SUCCEEDS and answers exactly the rows that value selects.
#[tokio::test]
async fn a_bound_value_selects_the_rows_it_matches() {
    let router = router();
    let work_group = "bound-values-bind";
    create_work_group(&router, work_group).await;
    let database = "bound_values_bind";
    seed(&router, work_group, database).await;
    create_statement(&router, work_group, "one_item", ONE_PLACEHOLDER).await;

    // (case, the submitted text, the values bound, the rows it must answer). The rows differ
    // along how the value arrives, which stored row it matches, and a value no row carries.
    let cases: Vec<BindingCase<'_>> = vec![
        (
            "a whole number as an execution parameter",
            "EXECUTE one_item",
            vec!["2"],
            vec![vec!["2", "lamp"]],
        ),
        (
            "another whole number, selecting another row",
            "EXECUTE one_item",
            vec!["3"],
            vec![vec!["3", "chair"]],
        ),
        (
            "a value no row carries",
            "EXECUTE one_item",
            vec!["9"],
            Vec::new(),
        ),
        (
            "the same value written as an argument of the submission",
            "EXECUTE one_item USING 2",
            Vec::new(),
            vec![vec!["2", "lamp"]],
        ),
        (
            "a value of a parameterized statement submitted on its own",
            "SELECT id, item FROM stocked WHERE id = ?",
            vec!["1"],
            vec![vec!["1", "desk"]],
        ),
        (
            // Text that READS as a predicate if it were spliced into the statement: bound as
            // the value it is, it matches no row rather than widening the predicate.
            "character data shaped like a predicate, bound to a character comparison",
            "SELECT id, item FROM stocked WHERE item = ?",
            vec!["desk' OR '1'='1"],
            Vec::new(),
        ),
    ];

    let mut started: Vec<(usize, String)> = Vec::new();
    for (index, (_, sql, parameters, _)) in cases.iter().enumerate() {
        started.push((
            index,
            start(
                &router,
                &submission(sql, work_group, database, parameters),
            )
            .await,
        ));
    }
    for (index, id) in &started {
        let (case, sql, parameters, expected) = &cases[*index];
        let found = settled(&router, id).await;
        assert_eq!(
            found["Status"]["State"].as_str(),
            Some(QUERY_STATE_SUCCEEDED),
            "case {case:?}: {sql} with {parameters:?} must succeed, got {found:?}"
        );
        let rows = rows_of(&router, case, id).await;
        let expected: Vec<Vec<String>> = expected
            .iter()
            .map(|row| row.iter().map(|cell| (*cell).to_string()).collect())
            .collect();
        assert_eq!(
            rows, expected,
            "case {case:?}: {sql} with {parameters:?} must answer {expected:?}, got {rows:?}"
        );
    }
}

/// A value that is a LOGICAL expression over a term of another type cannot stand where its
/// placeholder sits: the submission is ACCEPTED and the execution settles FAILED with the
/// analysis's own reason, carrying the class of a failure the caller's own input caused — and
/// `GetQueryResults` for that execution is refused, because there is no result to read.
#[tokio::test]
async fn a_value_that_cannot_stand_at_its_placeholder_fails_the_execution() {
    let router = router();
    let work_group = "bound-values-analysis";
    create_work_group(&router, work_group).await;
    let database = "bound_values_analysis";
    seed(&router, work_group, database).await;
    create_statement(&router, work_group, "one_item", ONE_PLACEHOLDER).await;

    // (case, the submitted text, the values bound, the type the offending term has). The rows
    // differ along the connective the value is written with, the type of its offending term,
    // which placeholder it binds to, and how the value arrives.
    let cases: Vec<(&str, &str, Vec<&str>, &str)> = vec![
        (
            "a disjunction over a whole number",
            "EXECUTE one_item",
            vec!["2 OR 1=1"],
            "integer",
        ),
        (
            "a conjunction over a whole number",
            "EXECUTE one_item",
            vec!["2 AND 1=1"],
            "integer",
        ),
        (
            "a disjunction over character data",
            "EXECUTE one_item",
            vec!["'lamp' OR 1=1"],
            "varchar(4)",
        ),
        (
            "a negation of a whole number",
            "EXECUTE one_item",
            vec!["NOT 2"],
            "integer",
        ),
        (
            "a value of a parameterized statement submitted on its own",
            "SELECT id, item FROM stocked WHERE id = ?",
            vec!["2 OR 1=1"],
            "integer",
        ),
    ];

    let mut started: Vec<(usize, String)> = Vec::new();
    for (index, (case, sql, parameters, _)) in cases.iter().enumerate() {
        let (status, body) = call(
            &router,
            "StartQueryExecution",
            &submission(sql, work_group, database, parameters),
        )
        .await;
        // The SUBMISSION is accepted: `ExecutionParameters` carries values, and a value the
        // analysis refuses is a failure of the execution and not of the request.
        assert_eq!(
            status, 200,
            "case {case:?}: the submission must be accepted, got {status} with {body:?}"
        );
        started.push((
            index,
            body["QueryExecutionId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected an id, got {body:?}"))
                .to_string(),
        ));
    }

    for (index, id) in &started {
        let (case, sql, parameters, actual_type) = &cases[*index];
        let found = settled(&router, id).await;
        let status = found["Status"].clone();
        assert_eq!(
            status["State"].as_str(),
            Some(QUERY_STATE_FAILED),
            "case {case:?}: {sql} with {parameters:?} must fail the analysis, got {found:?}"
        );
        // The reason is the analysis's own: the type-mismatch class, the locator of the term
        // in the text the values were analysed as, the sentence about a logical term, and the
        // type that term actually has.
        let reported = status["StateChangeReason"].as_str().unwrap_or_default();
        let expected_tail = format!(
            "Logical expression term must evaluate to a boolean (actual: {actual_type})"
        );
        assert!(
            reported.starts_with("TYPE_MISMATCH: line 1:") && reported.ends_with(&expected_tail),
            "case {case:?}: expected a type-mismatch reason ending {expected_tail:?}, got \
             {reported:?}"
        );
        // The failure carries the class it belongs to: the caller's own input is the cause.
        assert_eq!(
            (
                status["AthenaError"]["ErrorCategory"].as_i64(),
                status["AthenaError"]["ErrorType"].as_i64(),
            ),
            (
                Some(i64::from(ERROR_CATEGORY_USER)),
                Some(i64::from(ERROR_TYPE_GENERIC_USER)),
            ),
            "case {case:?}: expected the user category and the generic user type, got {found:?}"
        );
        // Nothing of the statement ran, so there is no result set to read.
        let (status, body) = call(
            &router,
            "GetQueryResults",
            &json!({ "QueryExecutionId": id }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a read of a failed execution must be refused, got {status} with \
             {body:?}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_REQUEST,
            "case {case:?}: expected {INVALID_REQUEST}, got {body:?}"
        );
        assert_eq!(
            message(&body),
            format!("Query did not finish successfully. Final query state: {QUERY_STATE_FAILED}"),
            "case {case:?}: unexpected wording in {body:?}"
        );
    }
}

/// The locator the analysis reports is the place the value was WRITTEN in the text Athena
/// analyses a submission's bound values as: the statement that was submitted, then the values
/// written out after it as the execution's arguments.
#[tokio::test]
async fn the_reported_locator_is_where_the_value_was_written() {
    let router = router();
    let work_group = "bound-values-locator";
    create_work_group(&router, work_group).await;
    let database = "bound_values_locator";
    seed(&router, work_group, database).await;
    let statement_name = "two_items";
    create_statement(
        &router,
        work_group,
        statement_name,
        "SELECT id, item FROM stocked WHERE id = ? OR id = ?",
    )
    .await;

    let submitted = format!("EXECUTE {statement_name}");
    // (case, the values bound, how far into its own value the offending term sits). The rows
    // differ along which placeholder carries the ill-typed value and where in that value the
    // term is written.
    let cases: Vec<(&str, Vec<&str>, usize)> = vec![
        ("the value at the first placeholder", vec!["2 OR 1=1", "3"], 0),
        ("the value at the second placeholder", vec!["3", "2 OR 1=1"], 0),
        ("a term written further into its value", vec!["NOT 2", "3"], 4),
    ];

    let mut started: Vec<(usize, String)> = Vec::new();
    for (index, (_, parameters, _)) in cases.iter().enumerate() {
        started.push((
            index,
            start(
                &router,
                &submission(&submitted, work_group, database, parameters),
            )
            .await,
        ));
    }
    for (index, id) in &started {
        let (case, parameters, inside) = &cases[*index];
        // What Athena analyses is `<the submitted text> USING <value>, <value>`, so the
        // column is where that text carries the offending term: the submitted text, the
        // clause, the values written before this one, and the term's own place inside it.
        let ill_typed = parameters
            .iter()
            .position(|parameter| parameter.contains("OR") || parameter.contains("NOT"))
            .unwrap_or_default();
        let before: usize = parameters
            .iter()
            .take(ill_typed)
            .map(|parameter| parameter.chars().count() + ", ".len())
            .sum();
        let column = submitted.chars().count() + " USING ".len() + before + inside + 1;
        let found = settled(&router, id).await;
        let reported = found["Status"]["StateChangeReason"]
            .as_str()
            .unwrap_or_default();
        let expected = format!(
            "TYPE_MISMATCH: line 1:{column}: Logical expression term must evaluate to a \
             boolean (actual: integer)"
        );
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the reason {expected:?}, got {reported:?}"
        );
    }
}
