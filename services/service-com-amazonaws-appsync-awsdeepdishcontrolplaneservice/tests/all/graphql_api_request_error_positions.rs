// SPDX-License-Identifier: CC0-1.0

//! WHERE a GraphQL request error points back into the document a client submitted, driven over
//! the API's own published endpoint.
//!
//! The rule these cases assert, one level above the request that exposed the defect (a
//! selection of a field the schema does not declare, answered with the message alone):
//!
//! > Every error AppSync raises for a request BEFORE executing it carries, beside its message,
//! > a non-empty `locations` list naming the position in the SUBMITTED DOCUMENT the error is
//! > about: one entry whose `line` and `column` are integers counted from one, the line being
//! > the document line the offending token was written on and the column its position within
//! > that line. The position is the start of the offending node — the selection for a field
//! > the type does not declare (the alias where the selection carries one), and the variable
//! > DEFINITION for a value that does not satisfy what the operation declared — so a document
//! > carrying several such faults earns one error per fault, each at its own position.
//!
//! The rows span what the rule generalises over: which validation rule refused the document
//! (an undeclared selection, a non-null variable with no value, a value that does not coerce),
//! WHICH LINE of a multi-line document the offending token sits on, how far into that line it
//! sits, whether the selection carries an alias, and how many faults one document holds. The
//! expected `line`/`column` of each row are written out beside the document it is about, so a
//! position echoed from anything but the document text fails the row.
//!
//! The data-plane harness is the one the mapping-template suite carries (the emulator the
//! router mounts, `install_schema`, `post_graphql`), reused rather than copied.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api::LOOPBACK_HOST;
use crate::event_api_data_plane::appsync;
use crate::graphql_api_mapping_template_resolvers::{
    emulator, install_schema, post_graphql, GraphqlApi,
};

/// The schema the API of this suite serves: one root field per declared form a variable of
/// these cases carries a value for, each answering the value its own argument was given.
const SCHEMA: &str = "schema { query: Query }\n\
                      \n\
                      type Query {\n  \
                      echo(id: ID!): ID\n  \
                      titled(title: String): String\n\
                      }\n";

/// The `NONE` data source every resolver of this suite resolves against: the request half's
/// own payload is the result.
const DATA_SOURCE: &str = "local";

/// One expected error: the sentence the answer must state, and the ONE position in the
/// submitted document it must point at, the line and the column both counted from one.
struct At<'a> {
    states: &'a str,
    line: u64,
    column: u64,
}

/// Create one GraphQL API serving [`SCHEMA`], with a live API key and a resolver on each root
/// field, and read the address its GraphQL endpoint is served on.
async fn create_api(router: &MultiServiceRouter, name: &str) -> GraphqlApi {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({
            "name": format!("positions-{name}"),
            "authenticationType": "API_KEY",
        })),
    )
    .await;
    assert_eq!(status, 200, "CreateGraphqlApi must answer 200, got {created}");
    let api = &created["graphqlApi"];
    let api_id = api["apiId"].as_str().unwrap_or_default().to_string();
    let graphql = crate::graphql_api_endpoint_dns_records::published_authority(api, "GRAPHQL");
    assert!(
        graphql.starts_with(&format!("{LOOPBACK_HOST}:")),
        "uris.GRAPHQL must be published on an address this emulator serves, got {graphql:?}"
    );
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
        Some(json!({"name": DATA_SOURCE, "type": "NONE"})),
    )
    .await;
    assert_eq!(status, 200, "CreateDataSource must answer 200, got {source}");
    for (field, argument) in [("echo", "id"), ("titled", "title")] {
        let (status, attached) = appsync(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/Query/resolvers"),
            Some(json!({
                "fieldName": field,
                "kind": "UNIT",
                "dataSourceName": DATA_SOURCE,
                "requestMappingTemplate": format!(
                    "{{\"version\": \"2017-02-28\", \"payload\": \
                     {{\"value\": $util.toJson($ctx.args.{argument})}}}}"
                ),
                "responseMappingTemplate": "$util.toJson($ctx.result.value)".to_string(),
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "CreateResolver for Query.{field} must answer 200, got {attached}"
        );
    }
    GraphqlApi {
        api_id,
        graphql,
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}

/// The errors one answer reports, in the order it reports them.
fn errors(answered: &Value) -> Vec<Value> {
    answered["errors"].as_array().cloned().unwrap_or_default()
}

/// Judge one answer against the errors and positions a row expects.
fn assert_positions(case: &str, answered: &Value, expected: &[At<'_>]) {
    // A document that became an operation is answered as a GraphQL result, whatever refused
    // it, with `data` present and null because validation runs before anything is executed.
    assert!(
        answered.get("data").is_some_and(Value::is_null),
        "case {case:?}: expected the data member present and null, got {answered}"
    );
    let reported = errors(answered);
    assert_eq!(
        reported.len(),
        expected.len(),
        "case {case:?}: expected {} error(s), got {answered}",
        expected.len()
    );
    for (error, at) in reported.iter().zip(expected) {
        let message = error["message"].as_str().unwrap_or_default();
        assert!(
            message.contains(at.states),
            "case {case:?}: expected a message stating {:?}, got {error}",
            at.states
        );
        // The whole of the position: one entry, naming the line and the column the offending
        // token was written at — and the SOURCE that position is counted in, which for a
        // request's own document is nothing — not merely some position in the document.
        let locations = error["locations"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            locations,
            vec![json!({
                "line": at.line,
                "column": at.column,
                "sourceName": Value::Null,
            })],
            "case {case:?}: expected the single position line {} column {}, got {error}",
            at.line,
            at.column
        );
        // Being a REQUEST error, it is about no path in a result and under no typed class.
        assert!(
            error.get("path").is_none() && error.get("errorType").is_none(),
            "case {case:?}: a request error carries no path and no errorType, got {error}"
        );
    }
}

#[tokio::test]
async fn an_undeclared_selection_is_reported_at_the_position_it_was_written_at() {
    let router = emulator();
    let api = create_api(&router, "selections").await;

    /// One row: the document a client POSTs, and the errors with the positions it earns.
    struct Row<'a> {
        case: &'a str,
        query: &'a str,
        expected: Vec<At<'a>>,
    }
    // The rows differ along which line the offending selection sits on, how far into that
    // line it sits, whether it carries an alias, and how many faults the document holds.
    let rows: Vec<Row> = vec![
        Row {
            case: "an undeclared selection on a one-line document",
            query: "query { nope }",
            expected: vec![At {
                states: "Field 'nope' in type 'Query' is undefined @ 'nope'",
                line: 1,
                column: 9,
            }],
        },
        Row {
            case: "the same selection written on the document's second line",
            query: "query {\n  nope\n}",
            expected: vec![At {
                states: "Field 'nope' in type 'Query' is undefined @ 'nope'",
                line: 2,
                column: 3,
            }],
        },
        Row {
            case: "an undeclared selection indented further on a later line",
            query: "query Q {\n  echo(id: \"a\")\n      nope\n}",
            expected: vec![At {
                states: "Field 'nope' in type 'Query' is undefined @ 'nope'",
                line: 3,
                column: 7,
            }],
        },
        Row {
            case: "an aliased selection, whose position is where the selection begins",
            query: "query {\n  aliased: nope\n}",
            expected: vec![At {
                states: "Field 'nope' in type 'Query' is undefined @ 'nope'",
                line: 2,
                column: 3,
            }],
        },
        Row {
            case: "two undeclared selections on two lines, each at its own position",
            query: "query {\n  nope\n  gone\n}",
            expected: vec![
                At {
                    states: "Field 'nope' in type 'Query' is undefined @ 'nope'",
                    line: 2,
                    column: 3,
                },
                At {
                    states: "Field 'gone' in type 'Query' is undefined @ 'gone'",
                    line: 3,
                    column: 3,
                },
            ],
        },
        Row {
            case: "two undeclared selections sharing one line",
            query: "query { nope gone }",
            expected: vec![
                At {
                    states: "Field 'nope' in type 'Query' is undefined @ 'nope'",
                    line: 1,
                    column: 9,
                },
                At {
                    states: "Field 'gone' in type 'Query' is undefined @ 'gone'",
                    line: 1,
                    column: 14,
                },
            ],
        },
    ];

    for row in &rows {
        let case = row.case;
        let (status, answered) = post_graphql(
            case,
            &api,
            &json!({"query": row.query}),
            &[("x-api-key", api.api_key.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a refusal before execution is still answered 200, got {status} and \
             {answered}"
        );
        assert_positions(case, &answered, &row.expected);
    }
}

#[tokio::test]
async fn a_variable_that_fails_coercion_is_reported_at_its_own_definition() {
    let router = emulator();
    let api = create_api(&router, "variables").await;

    /// One row: the document and the values a client POSTs, and the errors with the positions
    /// it earns.
    struct Row<'a> {
        case: &'a str,
        query: &'a str,
        variables: Value,
        expected: Vec<At<'a>>,
    }
    // The rows differ along which coercion rule refused the value (no value for a non-null
    // type, an explicit null, a value of a form the declared scalar does not take), which
    // line the definition sits on, how far into that line, and how many definitions one
    // document leaves unsatisfied.
    let rows: Vec<Row> = vec![
        Row {
            case: "a non-null variable with no value, declared on the one line",
            query: "query Q($id: ID!) { echo(id: $id) }",
            variables: json!({}),
            expected: vec![At {
                states: "Variable 'id' has coerced Null value for NonNull type 'ID!'",
                line: 1,
                column: 9,
            }],
        },
        Row {
            case: "the same declaration written on the document's second line",
            query: "query Q(\n  $id: ID!\n) { echo(id: $id) }",
            variables: json!({}),
            expected: vec![At {
                states: "Variable 'id' has coerced Null value for NonNull type 'ID!'",
                line: 2,
                column: 3,
            }],
        },
        Row {
            case: "an explicit null for a non-null variable declared on a later line",
            query: "query Q(\n\n    $id: ID!\n) { echo(id: $id) }",
            variables: json!({"id": Value::Null}),
            expected: vec![At {
                states: "Variable 'id' has coerced Null value for NonNull type 'ID!'",
                line: 3,
                column: 5,
            }],
        },
        Row {
            case: "a value of a form the declared scalar does not take",
            query: "query Q($title: String) {\n  titled(title: $title)\n}",
            variables: json!({"title": true}),
            expected: vec![At {
                states: "Variable 'title' has an invalid value",
                line: 1,
                column: 9,
            }],
        },
        Row {
            case: "an object where an ID was declared, on a definition of its own line",
            query: "query Q(\n  $id: ID!\n) { echo(id: $id) }",
            variables: json!({"id": {"not": "an ID"}}),
            expected: vec![At {
                states: "Variable 'id' has an invalid value",
                line: 2,
                column: 3,
            }],
        },
        Row {
            case: "two unsatisfied definitions on two lines, each at its own position",
            query: "query Q(\n  $id: ID!,\n  $title: String\n) \
                    { echo(id: $id) titled(title: $title) }",
            variables: json!({"title": true}),
            expected: vec![
                At {
                    states: "Variable 'id' has coerced Null value for NonNull type 'ID!'",
                    line: 2,
                    column: 3,
                },
                At {
                    states: "Variable 'title' has an invalid value",
                    line: 3,
                    column: 3,
                },
            ],
        },
        Row {
            case: "two unsatisfied definitions sharing one line",
            query: "query Q($id: ID!, $title: String) { echo(id: $id) titled(title: $title) }",
            variables: json!({"title": true}),
            expected: vec![
                At {
                    states: "Variable 'id' has coerced Null value for NonNull type 'ID!'",
                    line: 1,
                    column: 9,
                },
                At {
                    states: "Variable 'title' has an invalid value",
                    line: 1,
                    column: 19,
                },
            ],
        },
    ];

    for row in &rows {
        let case = row.case;
        let (status, answered) = post_graphql(
            case,
            &api,
            &json!({"query": row.query, "variables": row.variables.clone()}),
            &[("x-api-key", api.api_key.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a refusal before execution is still answered 200, got {status} and \
             {answered}"
        );
        assert_positions(case, &answered, &row.expected);
    }
}

#[tokio::test]
async fn a_document_the_schema_admits_is_executed_and_reports_no_position() {
    let router = emulator();
    let api = create_api(&router, "executed").await;

    // The control for every row above, written over the same multi-line documents: a document
    // whose selections the schema declares and whose variables satisfy their definitions is
    // executed, so there is no request error and no position to report.
    for (case, body, data) in [
        (
            "a one-line document with a value for its non-null variable",
            json!({
                "query": "query Q($id: ID!) { echo(id: $id) }",
                "variables": {"id": "abc"},
            }),
            json!({"echo": "abc"}),
        ),
        (
            "the same document written over three lines",
            json!({
                "query": "query Q(\n  $id: ID!\n) { echo(id: $id) }",
                "variables": {"id": "abc"},
            }),
            json!({"echo": "abc"}),
        ),
        (
            "two declared selections, one per line",
            json!({
                "query": "query Q($id: ID!, $title: String) {\n  echo(id: $id)\n  \
                          titled(title: $title)\n}",
                "variables": {"id": "abc", "title": "a title"},
            }),
            json!({"echo": "abc", "titled": "a title"}),
        ),
    ] {
        let (status, answered) =
            post_graphql(case, &api, &body, &[("x-api-key", api.api_key.as_str())]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} and {answered}"
        );
        assert_eq!(
            errors(&answered),
            Vec::<Value>::new(),
            "case {case:?}: expected no error at all, got {answered}"
        );
        assert_eq!(
            answered["data"], data,
            "case {case:?}: expected {data} under data, got {answered}"
        );
    }
}
