// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for MANAGING a prepared statement from SQL: `StartQueryExecution`
//! submitted as `PREPARE <statement_name> FROM <statement>` registers that statement in the
//! submitting workgroup, and `DEALLOCATE PREPARE <statement_name>` removes it — the same
//! registry `CreatePreparedStatement`, `GetPreparedStatement` and an `EXECUTE` submission
//! reach, so a statement one path wrote is the statement every other path sees.
//!
//! Driven over the wire (awsJson1_1, `x-amz-target: AmazonAthena.<Operation>`) through the
//! same router the emulator boots, so every assertion is about what an SDK client observes.
//!
//! Each test states a rule and asserts it over a TABLE of inputs rather than one request:
//! the rows differ along what the rule generalises over — the form of the statement being
//! prepared (a projection, a qualified relation, placeholders, a statement that writes
//! rows), how it is written (keyword case, several lines, a closing separator), which
//! workgroup the submission names, and which path registered the statement being removed.

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    PREPARED_STATEMENT_NOT_FOUND_IN_WORK_GROUP, QUERY_STATE_SUCCEEDED,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_work_group, error_code, history, message, router, settled, start,
};

/// Where the queries in these tests write their results: any location satisfies the
/// documented rule that one must be given.
const OUTPUT_LOCATION: &str = "s3://athena-results/prepared-sql/";

/// The wire error code this service refuses a bad request with.
const INVALID_REQUEST: &str = "InvalidRequestException";

/// The wire error code a read of a resource this account does not hold is refused with.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The `StatementType` Athena reports for a statement that neither defines a catalog object
/// nor queries or changes data, which is the class both of these forms belong to.
const UTILITY: &str = "UTILITY";

/// A `StartQueryExecution` body submitting `sql` in `work_group`, in the engine database
/// `database` so the statements of one test see each other's writes and another test's do
/// not.
fn submission(sql: &str, work_group: &str, database: &str) -> Value {
    json!({
        "QueryString": sql,
        "WorkGroup": work_group,
        "QueryExecutionContext": { "Database": database },
        "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
    })
}

/// The `PreparedStatement` `name` names in `work_group`, as the read of it answers —
/// `(status, body)` so a miss can be asserted as well as a hit.
async fn read_statement(
    router: &MultiServiceRouter,
    work_group: &str,
    name: &str,
) -> (u16, Value) {
    call(
        router,
        "GetPreparedStatement",
        &json!({ "WorkGroup": work_group, "StatementName": name }),
    )
    .await
}

/// The wording Athena refuses a read of a statement the named workgroup does not hold with.
fn no_such_statement(name: &str, work_group: &str) -> String {
    format!("No Prepared Statement with statement name {name} exists in WorkGroup {work_group}")
}

/// One row of the PREPARE table.
struct PrepareCase {
    /// What this row is about.
    case: &'static str,
    /// The submitted text, with `{name}` standing for the statement's own name.
    submitted: &'static str,
    /// The `QueryStatement` the registered statement must hold afterwards, with `{name}`
    /// expanded the same way.
    stored: &'static str,
}

/// `PREPARE <statement_name> FROM <statement>` is a statement of Athena's grammar: the
/// submission is accepted, the execution it minted settles SUCCEEDED as a UTILITY statement,
/// and the submitting workgroup holds a prepared statement of that name standing for the
/// statement text exactly as the submission wrote it — placeholders and relation names
/// included.
#[tokio::test]
async fn a_prepare_registers_the_statement_it_carries_in_its_workgroup() {
    let router = router();
    let work_group = "prepare-sql";
    create_work_group(&router, work_group).await;
    let database = "prepare_sql";

    // The rows differ along the form of the statement prepared (a constant projection, a
    // qualified relation under a placeholder predicate, several placeholders, a statement
    // that writes rows), the case the keywords are written in, whether a separator closes
    // the submission, and whether the text runs over several lines.
    let cases: Vec<PrepareCase> = vec![
        PrepareCase {
            case: "a constant projection",
            submitted: "PREPARE {name} FROM SELECT 1 AS one",
            stored: "SELECT 1 AS one",
        },
        PrepareCase {
            case: "a qualified relation under a placeholder predicate",
            submitted: "PREPARE {name} FROM SELECT name FROM prepare_shop.orders WHERE id = ?",
            stored: "SELECT name FROM prepare_shop.orders WHERE id = ?",
        },
        PrepareCase {
            case: "two placeholders",
            submitted: "PREPARE {name} FROM SELECT ? AS a, ? AS b",
            stored: "SELECT ? AS a, ? AS b",
        },
        PrepareCase {
            case: "the keywords written in lower case",
            submitted: "prepare {name} from select ? as val",
            stored: "select ? as val",
        },
        PrepareCase {
            case: "a submission closed with the statement separator",
            submitted: "PREPARE {name} FROM SELECT 2 AS two;",
            stored: "SELECT 2 AS two",
        },
        PrepareCase {
            case: "a submission written over several lines",
            submitted: "PREPARE {name} FROM\n  SELECT 3 AS three\n",
            stored: "SELECT 3 AS three",
        },
        PrepareCase {
            case: "a statement that writes rows",
            submitted: "PREPARE {name} FROM INSERT INTO prepare_shop.orders VALUES (9, 'x')",
            stored: "INSERT INTO prepare_shop.orders VALUES (9, 'x')",
        },
    ];

    // Every submission is made first and only then read back: the completion is owed a span
    // after the submit, so the submissions wait that span once between them.
    let mut started: Vec<(usize, String, String, String)> = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        let name = format!("prepared_{index}");
        let submitted = case.submitted.replace("{name}", &name);
        let id = start(&router, &submission(&submitted, work_group, database)).await;
        started.push((index, name, id, submitted));
    }

    for (index, name, id, submitted) in &started {
        let PrepareCase { case, stored, .. } = &cases[*index];
        let found = settled(&router, id).await;
        assert_eq!(
            found["Status"]["State"].as_str(),
            Some(QUERY_STATE_SUCCEEDED),
            "case {case:?}: expected {QUERY_STATE_SUCCEEDED}, got {found:?}"
        );
        assert_eq!(
            (
                found["StatementType"].as_str(),
                found["SubstatementType"].as_str()
            ),
            (Some(UTILITY), Some("PREPARE")),
            "case {case:?}: a PREPARE is reported as one, got {found:?}"
        );
        assert_eq!(
            found["Query"].as_str(),
            Some(submitted.as_str()),
            "case {case:?}: the execution reports the text the client submitted, \
             {submitted:?}, got {found:?}"
        );
        let (status, body) = read_statement(&router, work_group, name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the prepared statement {name} must be readable, got {status} \
             with {body:?}"
        );
        let statement = &body["PreparedStatement"];
        let expected = stored.replace("{name}", name);
        assert_eq!(
            statement["QueryStatement"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: expected the statement {expected:?}, got {body:?}"
        );
        assert_eq!(
            (
                statement["StatementName"].as_str(),
                statement["WorkGroupName"].as_str()
            ),
            (Some(name.as_str()), Some(work_group)),
            "case {case:?}: the statement is held under its own name and workgroup, got \
             {body:?}"
        );
        assert!(
            statement["LastModifiedTime"].is_number(),
            "case {case:?}: the statement reports when it was written, got {body:?}"
        );
    }
}

/// A statement prepared in SQL is one the workgroup HOLDS, so `EXECUTE <statement_name>
/// USING <argument>` runs it with that argument bound to its placeholder — the SQL path and
/// the control-plane calls write one registry.
#[tokio::test]
async fn a_statement_prepared_in_sql_is_one_an_execute_runs() {
    let router = router();
    let work_group = "prepare-sql-execute";
    create_work_group(&router, work_group).await;
    let database = "prepare_sql_execute";

    // The table the prepared statement reads, written first so there is stored data for it.
    for sql in [
        "CREATE TABLE stocked (id integer, item varchar)",
        "INSERT INTO stocked VALUES (1, 'desk'), (2, 'lamp'), (3, 'chair')",
    ] {
        start(&router, &submission(sql, work_group, database)).await;
    }
    let prepared = start(
        &router,
        &submission(
            "PREPARE one_item FROM SELECT item FROM stocked WHERE id = ?",
            work_group,
            database,
        ),
    )
    .await;
    let found = settled(&router, &prepared).await;
    assert_eq!(
        found["Status"]["State"].as_str(),
        Some(QUERY_STATE_SUCCEEDED),
        "the preparation must succeed, got {found:?}"
    );

    // (case, the argument bound, the items it must select). The rows differ along which
    // stored row the argument matches, and one matches none.
    let cases: Vec<(&str, &str, Vec<&str>)> = vec![
        ("the first row", "1", vec!["desk"]),
        ("a row in the middle", "2", vec!["lamp"]),
        ("a value no row carries", "4", Vec::new()),
    ];

    let mut started: Vec<(usize, String)> = Vec::new();
    for (index, (_, argument, _)) in cases.iter().enumerate() {
        let submitted = format!("EXECUTE one_item USING {argument}");
        started.push((
            index,
            start(&router, &submission(&submitted, work_group, database)).await,
        ));
    }

    for (index, id) in &started {
        let (case, argument, items) = &cases[*index];
        let found = settled(&router, id).await;
        assert_eq!(
            found["Status"]["State"].as_str(),
            Some(QUERY_STATE_SUCCEEDED),
            "case {case:?}: expected {QUERY_STATE_SUCCEEDED}, got {found:?}"
        );
        let (status, body) = call(
            &router,
            "GetQueryResults",
            &json!({ "QueryExecutionId": id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the results must be readable, got {status} with {body:?}"
        );
        let rows: Vec<Vec<String>> = body["ResultSet"]["Rows"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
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
            .collect();
        let expected: Vec<Vec<String>> = std::iter::once(vec!["item".to_string()])
            .chain(items.iter().map(|item| vec![(*item).to_string()]))
            .collect();
        assert_eq!(
            rows, expected,
            "case {case:?}: binding {argument} must select {expected:?}, got {rows:?}"
        );
    }
}

/// `DEALLOCATE PREPARE <statement_name>` removes the statement its workgroup holds under
/// that name, whichever path registered it: the execution settles SUCCEEDED, the read of the
/// statement afterwards is refused as a resource that was not found, and a further
/// submission naming it is refused by the submission itself and mints no execution.
#[tokio::test]
async fn a_deallocate_removes_the_statement_its_workgroup_holds() {
    let router = router();
    let work_group = "deallocate-sql";
    create_work_group(&router, work_group).await;
    let database = "deallocate_sql";

    // (case, the name, whether the statement was registered in SQL rather than by the
    // control-plane create). The rows differ along which path wrote the statement being
    // removed, and along the case the removing statement's keywords are written in.
    let cases: Vec<(&str, &str, bool, &str)> = vec![
        (
            "a statement prepared in SQL",
            "removed_in_sql",
            true,
            "DEALLOCATE PREPARE {name}",
        ),
        (
            "a statement the control-plane create registered",
            "removed_from_api",
            false,
            "DEALLOCATE PREPARE {name}",
        ),
        (
            "the removing statement written in lower case",
            "removed_lower",
            true,
            "deallocate prepare {name}",
        ),
        (
            "the removing statement closed with the separator",
            "removed_separated",
            true,
            "DEALLOCATE PREPARE {name};",
        ),
    ];

    for (case, name, in_sql, _) in &cases {
        if *in_sql {
            let submitted = format!("PREPARE {name} FROM SELECT ? AS val");
            let id = start(&router, &submission(&submitted, work_group, database)).await;
            let found = settled(&router, &id).await;
            assert_eq!(
                found["Status"]["State"].as_str(),
                Some(QUERY_STATE_SUCCEEDED),
                "case {case:?}: the preparation must succeed, got {found:?}"
            );
        } else {
            let (status, created) = call(
                &router,
                "CreatePreparedStatement",
                &json!({
                    "WorkGroup": work_group,
                    "StatementName": name,
                    "QueryStatement": "SELECT ? AS val",
                }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the statement must be created, got {status} with {created:?}"
            );
        }
        let (status, body) = read_statement(&router, work_group, name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the statement must be held before it is removed, got {status} \
             with {body:?}"
        );
    }

    for (case, name, _, removing) in &cases {
        let submitted = removing.replace("{name}", name);
        let id = start(&router, &submission(&submitted, work_group, database)).await;
        let found = settled(&router, &id).await;
        assert_eq!(
            found["Status"]["State"].as_str(),
            Some(QUERY_STATE_SUCCEEDED),
            "case {case:?}: expected {QUERY_STATE_SUCCEEDED}, got {found:?}"
        );
        assert_eq!(
            (
                found["StatementType"].as_str(),
                found["SubstatementType"].as_str()
            ),
            (Some(UTILITY), Some("DEALLOCATE_PREPARE")),
            "case {case:?}: a DEALLOCATE PREPARE is reported as one, got {found:?}"
        );
        // The statement is gone, so the read of it is the miss this operation reports.
        let (status, body) = read_statement(&router, work_group, name).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            NOT_FOUND,
            "case {case:?}: expected {NOT_FOUND}, got {body:?}"
        );
        assert_eq!(
            message(&body),
            no_such_statement(name, work_group),
            "case {case:?}: unexpected wording in {body:?}"
        );
        // And a further submission naming it is refused by the submission itself.
        let before = history(&router, work_group).await;
        let (status, body) = call(
            &router,
            "StartQueryExecution",
            &submission(&submitted, work_group, database),
        )
        .await;
        let after = history(&router, work_group).await;
        assert_eq!(
            status, 400,
            "case {case:?}: removing it twice is refused, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_REQUEST,
            "case {case:?}: expected {INVALID_REQUEST}, got {body:?}"
        );
        assert_eq!(
            message(&body),
            PREPARED_STATEMENT_NOT_FOUND_IN_WORK_GROUP,
            "case {case:?}: unexpected wording in {body:?}"
        );
        assert_eq!(
            after, before,
            "case {case:?}: a refused submission must mint no execution, got {after:?}"
        );
    }
}

/// A prepared statement is addressed by its name TOGETHER WITH a workgroup, so a `PREPARE`
/// registers it in the workgroup the submission names and nowhere else: another workgroup
/// holds nothing under that name and cannot remove it, and preparing the name again in the
/// owning workgroup REWRITES what it stands for.
#[tokio::test]
async fn a_prepared_statement_belongs_to_the_workgroup_that_prepared_it() {
    let router = router();
    let owner = "prepare-sql-owner";
    let other = "prepare-sql-other";
    for work_group in [owner, other] {
        create_work_group(&router, work_group).await;
    }
    let database = "prepare_sql_scope";

    let id = start(
        &router,
        &submission(
            "PREPARE scoped FROM SELECT 'first' AS label",
            owner,
            database,
        ),
    )
    .await;
    let found = settled(&router, &id).await;
    assert_eq!(
        found["Status"]["State"].as_str(),
        Some(QUERY_STATE_SUCCEEDED),
        "the preparation must succeed, got {found:?}"
    );

    // (case, the workgroup read, whether it holds the statement)
    let reads: Vec<(&str, &str, bool)> = vec![
        ("the workgroup that prepared it", owner, true),
        ("a workgroup that did not", other, false),
    ];
    for (case, work_group, holds) in &reads {
        let (status, body) = read_statement(&router, work_group, "scoped").await;
        if *holds {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the statement, got {status} with {body:?}"
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body:?}"
        );
        assert_eq!(
            message(&body),
            no_such_statement("scoped", work_group),
            "case {case:?}: unexpected wording in {body:?}"
        );
    }

    // The other workgroup holds no statement of that name, so removing it there is refused
    // and the owning workgroup's statement is untouched.
    let (status, body) = call(
        &router,
        "StartQueryExecution",
        &submission("DEALLOCATE PREPARE scoped", other, database),
    )
    .await;
    assert_eq!(
        status, 400,
        "a workgroup that holds it not cannot remove it, got {status} with {body:?}"
    );
    assert_eq!(
        message(&body),
        PREPARED_STATEMENT_NOT_FOUND_IN_WORK_GROUP,
        "unexpected wording in {body:?}"
    );
    let (status, body) = read_statement(&router, owner, "scoped").await;
    assert_eq!(
        (status, body["PreparedStatement"]["QueryStatement"].as_str()),
        (200, Some("SELECT 'first' AS label")),
        "the owning workgroup's statement must stand, got {status} with {body:?}"
    );

    // Preparing the same name again in the owning workgroup says what it now stands for.
    let id = start(
        &router,
        &submission(
            "PREPARE scoped FROM SELECT 'second' AS label",
            owner,
            database,
        ),
    )
    .await;
    let found = settled(&router, &id).await;
    assert_eq!(
        found["Status"]["State"].as_str(),
        Some(QUERY_STATE_SUCCEEDED),
        "preparing the name again must succeed, got {found:?}"
    );
    let (status, body) = read_statement(&router, owner, "scoped").await;
    assert_eq!(
        (status, body["PreparedStatement"]["QueryStatement"].as_str()),
        (200, Some("SELECT 'second' AS label")),
        "the statement must stand for what the second preparation said, got {status} with \
         {body:?}"
    );
}

/// The forms that manage a prepared statement are statements of this grammar and nothing
/// wider: a submission whose prepared statement is no statement at all is still refused at
/// submission, naming the word that statement begins with, and the plain query beside it is
/// still accepted.
#[tokio::test]
async fn text_that_is_no_statement_of_this_grammar_is_still_refused() {
    let router = router();
    let work_group = "prepare-sql-grammar";
    create_work_group(&router, work_group).await;
    let database = "prepare_sql_grammar";

    // (case, the submitted text, the diagnostic it is refused with). The rows differ along
    // where in the prepared statement the grammar stops and the case the text is written in.
    let cases: Vec<(&str, &str, &str)> = vec![
        (
            "a misspelled query word in the prepared statement",
            "PREPARE pstmt FROM SELEKT 1",
            "line 1:20: mismatched input 'SELEKT'",
        ),
        (
            "a word of another engine's dialect in the prepared statement",
            "PREPARE pstmt FROM VACUUM INTO 'copy.db'",
            "line 1:20: mismatched input 'VACUUM'",
        ),
        (
            "the same text written in lower case",
            "prepare pstmt from selekt 1",
            "line 1:20: mismatched input 'selekt'",
        ),
    ];

    for (case, submitted, diagnostic) in &cases {
        let before = history(&router, work_group).await;
        let (status, body) = call(
            &router,
            "StartQueryExecution",
            &submission(submitted, work_group, database),
        )
        .await;
        let after = history(&router, work_group).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_REQUEST,
            "case {case:?}: expected {INVALID_REQUEST}, got {body:?}"
        );
        assert!(
            message(&body).starts_with(diagnostic),
            "case {case:?}: expected a diagnostic opening {diagnostic:?}, got {:?}",
            message(&body)
        );
        assert_eq!(
            after, before,
            "case {case:?}: a refused submission must mint no execution, got {after:?}"
        );
        let (status, body) = read_statement(&router, work_group, "pstmt").await;
        assert_eq!(
            (status, error_code(&body).as_str(), message(&body).as_str()),
            (
                400,
                NOT_FOUND,
                no_such_statement("pstmt", work_group).as_str()
            ),
            "case {case:?}: a refused submission registers nothing, got {status} with \
             {body:?}"
        );
    }

    // The positive control: a plain query in the same workgroup still runs, so what the
    // rows above isolate is the grammar and not the workgroup.
    let id = start(
        &router,
        &submission("SELECT 1 AS one", work_group, database),
    )
    .await;
    let found = settled(&router, &id).await;
    assert_eq!(
        found["Status"]["State"].as_str(),
        Some(QUERY_STATE_SUCCEEDED),
        "a plain query must still run, got {found:?}"
    );
}
