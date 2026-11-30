// SPDX-License-Identifier: CC0-1.0

//! The statement a resolver BUILDS with the `@aws-appsync/utils/rds` helpers, driven through
//! `EvaluateCode` — the operation that RUNS APPSYNC_JS code — so each case renders through the
//! same module a resolver over a relational database reaches.
//!
//! Two rules, each stated over the class of input rather than over the one request that
//! exposed the defect:
//!
//! 1. a WRITE states the columns it reports back out of the rows it affected (`returning`),
//!    and the statement the request carries then names them in a `RETURNING` clause — every
//!    column where it names them all, exactly the ones it names otherwise, and no clause at
//!    all where it names none. That is what lets a resolver answer the record it just wrote
//!    from the write itself, instead of nothing at all;
//! 2. a TEXT MATCH (`beginsWith`, `contains`, `notContains`) compares against text: a string
//!    operand is matched with the wildcards that comparison places around it, and an operand
//!    of any other type is REFUSED, naming the comparison that expected one — and that
//!    refusal reaches the field being resolved as an error of the resolver's own CODE, stating
//!    where in that code the helper was called. A name the statement QUALIFIES is written part
//!    by part for the DATABASE to resolve.
//!
//! The rows differ along what the rules generalise over: which write states the columns
//! (insert, update, delete), how it states them (all of them, a list, none, an empty list),
//! which dialect the request is rendered in (the two `create…Statement` helpers, which decide
//! only how an identifier is quoted), whether the columns are mixed-case, which text match the
//! condition names, and the TYPE of the operand it compares with.
//!
//! Every assertion goes through the router this service is mounted on, over HTTP, so each one
//! exercises routing, restJson1 (de)serialization, the handler and the APPSYNC_JS runtime
//! together.
//!
//! Source for the helpers and their members: the `@aws-appsync/utils/rds` module this service
//! publishes to that runtime (`src/ops/evaluate_code/appsync_js/rds_module.rs`).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The router and the request helper are the crate's shared test harness, reused rather than
// copied.
use super::error_contract::{call, router, Answer};
use crate::event_api_data_plane::appsync;
use crate::graphql_api_mapping_template_resolvers::{
    emulator, install_schema, try_post_answer, GRAPHQL_PATH,
};

/// `EvaluateCode`'s own path, and the only runtime it serves
/// (`smithy_query(query="operation", operation="EvaluateCode")`).
const PATH: &str = "/v1/dataplane-evaluatecode";
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// The module every case below runs: it builds the statement the context names, with the
/// builder the context names, and renders it in the dialect the context names — so one module
/// serves every row and nothing is generated per case.
const MODULE: &str = "import { select, insert, update, remove, createMySQLStatement, \
                      createPgStatement } from '@aws-appsync/utils/rds';\n\
                      const builders = {select: select, insert: insert, update: update, \
                      remove: remove};\n\
                      export function request(ctx) {\n\
                      const built = builders[ctx.args.kind](ctx.args.input);\n\
                      return ctx.args.dialect === 'mysql'\n\
                      ? createMySQLStatement(built)\n\
                      : createPgStatement(built);\n\
                      }\n\
                      export function response(ctx) { return ctx.result }\n";

/// Build one statement of `kind` from `input`, rendered in `dialect`, and answer what the
/// emulator answered.
async fn build(router: &MultiServiceRouter, kind: &str, dialect: &str, input: &Value) -> Answer {
    let context = json!({"args": {"kind": kind, "dialect": dialect, "input": input}});
    call(
        router,
        "POST",
        PATH,
        Some(json!({
            "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
            "code": MODULE,
            "context": context.to_string(),
            "function": "request",
        })),
    )
    .await
}

/// The request object a served evaluation produced: `evaluationResult` is the JSON of what the
/// function returned.
fn requested(case: &str, answer: &Answer) -> Value {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the call itself is served, got {answer:?}"
    );
    let rendered = answer.body["evaluationResult"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a built statement is reported, got {answer:?}"));
    serde_json::from_str(rendered)
        .unwrap_or_else(|error| panic!("case {case:?}: the result is JSON, got {error}"))
}

/// The statement text a request carries, and the values it bound.
fn statement(case: &str, answer: &Answer) -> (String, Value) {
    let request = requested(case, answer);
    (
        request["statements"][0]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        request["variableMap"].clone(),
    )
}

#[tokio::test]
async fn a_write_names_the_columns_it_reports_back() {
    let router = router();

    /// One row: the write a resolver builds, the dialect it is rendered in, the statement that
    /// must carry it and the values it must bind.
    struct Row {
        case: &'static str,
        kind: &'static str,
        dialect: &'static str,
        input: Value,
        expected: &'static str,
        bound: Value,
    }
    let rows: Vec<Row> = vec![
        Row {
            case: "an insert reporting every column of the row it wrote",
            kind: "insert",
            dialect: "postgres",
            input: json!({
                "table": "widgets",
                "values": {"ownerName": "ann", "rank": 7},
                "returning": "*",
            }),
            // The columns are assigned in the order the request states them, each quoted as
            // the dialect quotes an identifier — which is what a mixed-case column needs.
            expected: "INSERT INTO \"widgets\" (\"ownerName\", \"rank\") \
                       VALUES (:appsync_1, :appsync_2) RETURNING *",
            bound: json!({":appsync_1": "ann", ":appsync_2": 7}),
        },
        Row {
            case: "an insert reporting the columns it names",
            kind: "insert",
            dialect: "postgres",
            input: json!({
                "table": "widgets",
                "values": {"ownerName": "ann"},
                "returning": ["id", "ownerName"],
            }),
            expected: "INSERT INTO \"widgets\" (\"ownerName\") VALUES (:appsync_1) \
                       RETURNING \"id\", \"ownerName\"",
            bound: json!({":appsync_1": "ann"}),
        },
        Row {
            case: "an insert that names no column to report",
            kind: "insert",
            dialect: "postgres",
            input: json!({"table": "widgets", "values": {"ownerName": "ann"}}),
            expected: "INSERT INTO \"widgets\" (\"ownerName\") VALUES (:appsync_1)",
            bound: json!({":appsync_1": "ann"}),
        },
        Row {
            case: "an insert naming an empty list of columns to report",
            kind: "insert",
            dialect: "postgres",
            input: json!({
                "table": "widgets",
                "values": {"ownerName": "ann"},
                "returning": [],
            }),
            expected: "INSERT INTO \"widgets\" (\"ownerName\") VALUES (:appsync_1)",
            bound: json!({":appsync_1": "ann"}),
        },
        Row {
            case: "the same insert rendered in the other dialect",
            kind: "insert",
            dialect: "mysql",
            input: json!({
                "table": "widgets",
                "values": {"ownerName": "ann"},
            }),
            expected: "INSERT INTO `widgets` (`ownerName`) VALUES (:appsync_1)",
            bound: json!({":appsync_1": "ann"}),
        },
        Row {
            case: "an insert into a table of a schema",
            kind: "insert",
            dialect: "postgres",
            input: json!({
                "table": "vault.widgets",
                "values": {"ownerName": "ann"},
                "returning": "*",
            }),
            expected: "INSERT INTO \"vault\".\"widgets\" (\"ownerName\") VALUES (:appsync_1) \
                       RETURNING *",
            bound: json!({":appsync_1": "ann"}),
        },
        Row {
            case: "an update reporting the rows it changed",
            kind: "update",
            dialect: "postgres",
            input: json!({
                "table": "widgets",
                "values": {"ownerName": "bea"},
                "where": {"id": {"eq": 7}},
                "returning": "*",
            }),
            expected: "UPDATE \"widgets\" SET \"ownerName\" = :appsync_1 \
                       WHERE \"id\" = :appsync_2 RETURNING *",
            bound: json!({":appsync_1": "bea", ":appsync_2": 7}),
        },
        Row {
            case: "an update reporting the columns it names",
            kind: "update",
            dialect: "postgres",
            input: json!({
                "table": "widgets",
                "values": {"ownerName": "bea"},
                "where": {"id": {"eq": 7}},
                "returning": ["ownerName"],
            }),
            expected: "UPDATE \"widgets\" SET \"ownerName\" = :appsync_1 \
                       WHERE \"id\" = :appsync_2 RETURNING \"ownerName\"",
            bound: json!({":appsync_1": "bea", ":appsync_2": 7}),
        },
        Row {
            case: "an update that names no column to report",
            kind: "update",
            dialect: "postgres",
            input: json!({
                "table": "widgets",
                "values": {"ownerName": "bea"},
                "where": {"id": {"eq": 7}},
            }),
            expected: "UPDATE \"widgets\" SET \"ownerName\" = :appsync_1 WHERE \"id\" = :appsync_2",
            bound: json!({":appsync_1": "bea", ":appsync_2": 7}),
        },
        Row {
            case: "a delete reporting the rows it removed",
            kind: "remove",
            dialect: "postgres",
            input: json!({
                "table": "widgets",
                "where": {"id": {"eq": 7}},
                "returning": ["id", "ownerName"],
            }),
            expected: "DELETE FROM \"widgets\" WHERE \"id\" = :appsync_1 \
                       RETURNING \"id\", \"ownerName\"",
            bound: json!({":appsync_1": 7}),
        },
        Row {
            case: "a delete that names no column to report",
            kind: "remove",
            dialect: "postgres",
            input: json!({"table": "widgets", "where": {"id": {"eq": 7}}}),
            expected: "DELETE FROM \"widgets\" WHERE \"id\" = :appsync_1",
            bound: json!({":appsync_1": 7}),
        },
    ];

    for row in &rows {
        let answer = build(&router, row.kind, row.dialect, &row.input).await;
        let (rendered, bound) = statement(row.case, &answer);
        let expected = row.expected.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(
            rendered, expected,
            "case {:?}: expected {expected:?}, got {rendered:?}",
            row.case
        );
        assert_eq!(
            bound, row.bound,
            "case {:?}: expected the values {}, got {bound}",
            row.case, row.bound
        );
    }
}

#[tokio::test]
async fn a_qualified_column_is_written_part_by_part_for_the_database_to_resolve() {
    let router = router();

    /// One row: how the statement names the column, and the statement that carries it. A
    /// qualified name is written part by part, each part quoted as the dialect quotes an
    /// identifier, so the statement carries the reference the resolver wrote and the DATABASE
    /// resolves it against the relations that statement makes visible — which
    /// `core/router/tests/all/rds_data_api_named_schemas.rs` holds the Data API to.
    struct Row {
        case: &'static str,
        input: Value,
        rendered: &'static str,
    }
    let rows: Vec<Row> = vec![
        Row {
            case: "a bare column of the table",
            input: json!({"table": "gadgets", "columns": ["label"]}),
            rendered: "SELECT \"label\" FROM \"gadgets\"",
        },
        Row {
            case: "a column qualified by the table itself",
            input: json!({"table": "gadgets", "columns": ["gadgets.label"]}),
            rendered: "SELECT \"gadgets\".\"label\" FROM \"gadgets\"",
        },
        Row {
            case: "a column qualified by the table a schema holds",
            input: json!({"table": "vault.gadgets", "columns": ["gadgets.label"]}),
            rendered: "SELECT \"gadgets\".\"label\" FROM \"vault\".\"gadgets\"",
        },
        Row {
            case: "the same, qualified by the schema as well",
            input: json!({"table": "vault.gadgets", "columns": ["vault.gadgets.label"]}),
            rendered: "SELECT \"vault\".\"gadgets\".\"label\" FROM \"vault\".\"gadgets\"",
        },
        Row {
            case: "a column qualified by another table, which the database resolves",
            input: json!({"table": "gadgets", "columns": ["widgets.label"]}),
            rendered: "SELECT \"widgets\".\"label\" FROM \"gadgets\"",
        },
        Row {
            case: "a condition over a column qualified by another table",
            input: json!({"table": "gadgets", "where": {"widgets.label": {"eq": "x"}}}),
            rendered: "SELECT * FROM \"gadgets\" WHERE \"widgets\".\"label\" = :appsync_1",
        },
        Row {
            case: "an ordering by a column qualified by another table",
            input: json!({"table": "gadgets", "orderBy": [{"column": "widgets.label"}]}),
            rendered: "SELECT * FROM \"gadgets\" ORDER BY \"widgets\".\"label\" ASC",
        },
        Row {
            case: "a name written as the PARTS of a list",
            input: json!({"table": "gadgets", "columns": [["gadgets", "label"]]}),
            rendered: "SELECT \"gadgets\".\"label\" FROM \"gadgets\"",
        },
    ];
    for row in &rows {
        let answer = build(&router, "select", "postgres", &row.input).await;
        let (rendered, _) = statement(row.case, &answer);
        assert_eq!(
            rendered, row.rendered,
            "case {:?}: expected {:?}, got {rendered:?}",
            row.case, row.rendered
        );
    }
}

#[tokio::test]
async fn a_text_match_compares_against_text_and_refuses_every_other_operand() {
    let router = router();

    // The three text matches, with what each compares the column against: the two substring
    // searches wrap the text in the wildcards that make it one, and the negated pattern match
    // compares the text as the condition states it.
    let matches: &[(&str, &str, &str)] = &[
        ("beginsWith", "LIKE", "wid%"),
        ("contains", "LIKE", "%wid%"),
        ("notContains", "NOT LIKE", "wid"),
    ];
    for (operator, comparison, matched) in matches {
        let case = format!("{operator} against text");
        let answer = build(
            &router,
            "select",
            "postgres",
            &json!({"table": "widgets", "where": {"label": {(*operator): "wid"}}}),
        )
        .await;
        let (rendered, bound) = statement(&case, &answer);
        let expected = format!("SELECT * FROM \"widgets\" WHERE \"label\" {comparison} :appsync_1");
        assert_eq!(
            rendered, expected,
            "case {case:?}: expected {expected:?}, got {rendered:?}"
        );
        assert_eq!(
            bound,
            json!({":appsync_1": matched}),
            "case {case:?}: expected the text {matched:?} bound, got {bound}"
        );
    }

    // An operand of every other type the condition could carry: each is refused, so the field
    // raises and nothing is rendered at all.
    let operands: &[(&str, Value)] = &[
        ("a number", json!(5)),
        ("a number written as a decimal", json!(1.5)),
        ("a boolean", json!(true)),
        ("a list of text", json!(["wid"])),
        ("an object", json!({"value": "wid"})),
        ("nothing at all", Value::Null),
    ];
    for (operator, _, _) in matches {
        for (described, operand) in operands {
            let case = format!("{operator} against {described}");
            let answer = build(
                &router,
                "select",
                "postgres",
                &json!({
                    "table": "widgets",
                    "where": {"label": {(*operator): operand}},
                }),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: the call itself is served, got {answer:?}"
            );
            let message = answer.body["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            // The refusal names the comparison that expected text, as AppSync words it; this
            // operation renders the diagnostic around it, which the field path below asserts
            // whole.
            let expected = format!("label.{operator} {EXPECTS_A_STRING}");
            assert!(
                message.contains(&expected),
                "case {case:?}: expected a refusal carrying {expected:?}, got {message:?}"
            );
            assert!(
                answer.body.get("evaluationResult").is_none(),
                "case {case:?}: expected no statement to be rendered, got {answer:?}"
            );
        }
    }
}

/// What a text match states about an operand that is not text, after the comparison it is
/// about (`<column>.<operator>`) — the service's own copy is
/// `service::graphql_api::relational_database::utilities`'s `A_MATCH_IS_TEXT`.
const EXPECTS_A_STRING: &str = "expects a string value to be passed.";

/// The class a field reports for an error its resolver's own CODE raised, and the unit that
/// code is named by where the error states its position.
const CODE_ERROR_TYPE: &str = "Code";
const CODE_UNIT: &str = "code.js";

/// The data source the resolver below resolves against: `NONE` is "There is no data source",
/// so the refusal comes from the definition alone and no database is addressed.
const NO_DATA_SOURCE: &str = "local";

/// The schema the API below serves.
const SCHEMA: &str = "schema { query: Query }\n\
                      \n\
                      type Query {\n  labelsContainingNumber: [String]\n}\n";

/// The resolver whose request half builds a `contains` comparison against a NUMBER: the
/// builder describes the statement, and rendering it is what refuses the comparison — so the
/// raise happens at the `createPgStatement` call, which is the position the error reports.
const REFUSING_CODE: &str = "import { select, createPgStatement } from '@aws-appsync/utils/rds';\n\
                             export function request(ctx) {\n\
                             \u{20}\u{20}return createPgStatement(select({\n\
                             \u{20}\u{20}\u{20}\u{20}table: 'labels',\n\
                             \u{20}\u{20}\u{20}\u{20}where: {label: {contains: 5}},\n\
                             \u{20}\u{20}}));\n\
                             }\n\
                             export function response(ctx) { return ctx.result; }\n";

#[tokio::test]
async fn a_refused_comparison_reaches_the_field_as_an_error_of_its_code() {
    let router = emulator();
    let (graphql, api_key) = create_api(&router).await;

    let case = "a contains comparison against a number";
    let (status, _, answered) = try_post_answer(
        case,
        &graphql,
        GRAPHQL_PATH,
        "POST",
        &json!({"query": "query { labelsContainingNumber }"}),
        &[("x-api-key", api_key.as_str())],
    )
    .await
    .unwrap_or_else(|| panic!("case {case:?}: the published endpoint {graphql:?} must answer"));
    assert_eq!(
        status, 200,
        "case {case:?}: a field that did not resolve is a GraphQL error, got {status} and \
         {answered}"
    );
    assert_eq!(
        answered["data"],
        json!({"labelsContainingNumber": Value::Null}),
        "case {case:?}: expected the field to resolve to nothing, got {answered}"
    );
    let errors = answered["errors"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        errors.len(),
        1,
        "case {case:?}: expected exactly the field's own error, got {answered}"
    );
    let entry = errors.first().cloned().unwrap_or(Value::Null);
    // The position is the call that raised, in the code as it was submitted: the error states
    // where in that code the fault is, so the position is read out of the code itself rather
    // than written down twice.
    let (line, column) = position_of(REFUSING_CODE, "createPgStatement(");
    let expected = format!("{CODE_UNIT}:{line}:{column}: label.contains {EXPECTS_A_STRING}");
    assert_eq!(
        (entry["errorType"].as_str(), entry["message"].as_str()),
        (Some(CODE_ERROR_TYPE), Some(expected.as_str())),
        "case {case:?}: expected the {CODE_ERROR_TYPE:?} error worded {expected:?}, got {entry}"
    );
}

/// Where `needle` sits in `code`, as a line and a column counted from one.
fn position_of(code: &str, needle: &str) -> (usize, usize) {
    let at = code
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} is in the code under test"));
    let line = code[..at].matches('\n').count() + 1;
    let column = at - code[..at].rfind('\n').map_or(0, |start| start + 1) + 1;
    (line, column)
}

/// Create one `API_KEY` GraphQL API serving [`SCHEMA`], with the `NONE` data source and the
/// one resolver the case above drives; answers the authority its GraphQL endpoint is
/// published on and a live API key.
async fn create_api(router: &MultiServiceRouter) -> (String, String) {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({
            "name": "rds-builder-refusal",
            "authenticationType": "API_KEY",
        })),
    )
    .await;
    assert_eq!(status, 200, "CreateGraphqlApi must answer 200, got {created}");
    let api = &created["graphqlApi"];
    let api_id = api["apiId"].as_str().unwrap_or_default().to_string();
    let graphql = crate::graphql_api_endpoint_dns_records::published_authority(api, "GRAPHQL");
    let (status, key) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/apikeys"),
        Some(json!({"description": "the suite's key"})),
    )
    .await;
    assert_eq!(status, 200, "CreateApiKey must answer 200, got {key}");
    install_schema(router, &api_id, SCHEMA).await;
    let (status, source) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({"name": NO_DATA_SOURCE, "type": "NONE"})),
    )
    .await;
    assert_eq!(status, 200, "CreateDataSource must answer 200, got {source}");
    let (status, resolver) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/types/Query/resolvers"),
        Some(json!({
            "fieldName": "labelsContainingNumber",
            "kind": "UNIT",
            "dataSourceName": NO_DATA_SOURCE,
            "code": REFUSING_CODE,
            "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
        })),
    )
    .await;
    assert_eq!(status, 200, "CreateResolver must answer 200, got {resolver}");
    (
        graphql,
        key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    )
}
