// SPDX-License-Identifier: CC0-1.0

//! Two things a `util` helper's ANSWER is held to on a GraphQL API's data plane, driven over
//! the address the API publishes.
//!
//! The rules these rows assert, each one level above the recorded case it came from (one
//! APPSYNC_JS resolver stating a response field under the reserved prefix, and one answering
//! the filter expression a three-clause filter comes to):
//!
//! > A field a resolver may not state on the HTTP response is WITHHELD and reported inside the
//! > `200` answer as one error of the resolving field's own path, classed `ResponseHeaderError`
//! > and worded "The header name <name> is restricted and cannot be included as a custom
//! > header.", where `<name>` is the name the call stated and nothing else of the sentence
//! > varies; the field being resolved still resolves, and a name that is merely a NEIGHBOUR of
//! > a reserved prefix is carried.
//!
//! > The `expressionValues` of a RANGE the transformation helpers build name the two ends of
//! > that range, not their order: the clause reads `(#<attribute> BETWEEN :<attribute>_between_start
//! > AND :<attribute>_between_end)` and the two bound values are keyed by those same two
//! > placeholders, so code merging or rewriting the helper's answer addresses each bound by
//! > name.
//!
//! The rows span what each rule generalises over: for the response fields, the KIND of
//! restricted name (a field the HTTP layer itself owns and a name under the reserved prefix),
//! the CASE it is written in, the neighbours of that prefix that are carried, which HELPER
//! stated it (the single field and the map) and the LANGUAGE the resolver is written in
//! (APPSYNC_JS and mapping templates); for the ranges, the TYPE of the bounds (numbers and
//! text), the number of clauses beside the range, whether the same attribute carries another
//! comparison, whether the attribute is a nested path whose name a placeholder cannot carry
//! verbatim, how many ranges one filter states, and which helper of the family built it (the
//! filter and the condition).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api_data_plane::appsync;
use crate::graphql_api_mapping_template_resolvers::{
    emulator, install_schema, try_post_answer, GRAPHQL_PATH,
};

/// The `runtime` a resolver defined by `code` names. Source: `AppSyncRuntime`'s own members
/// (`smithy_query(query="shape",shape="AppSyncRuntime,RuntimeName")`).
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// The data source every resolver of this suite resolves against: `NONE` is "There is no data
/// source", so nothing but the definition itself decides the field.
const DATA_SOURCE: &str = "local";

/// The class AppSync reports a response field a resolver may not state under, and the two
/// halves of the sentence it states — the fixed text either side of the name the call stated.
/// The service's own copies live beside the helper
/// (`src/service/graphql_api/response_headers.rs`).
const RESTRICTED_HEADER_ERROR_TYPE: &str = "ResponseHeaderError";
const RESTRICTED_HEADER_OPENING: &str = "The header name ";
const RESTRICTED_HEADER_CLOSING: &str = " is restricted and cannot be included as a custom header.";

/// The sentence a stated name earns, as the plane words it.
fn restricted_header_message(name: &str) -> String {
    format!("{RESTRICTED_HEADER_OPENING}{name}{RESTRICTED_HEADER_CLOSING}")
}

/// One created GraphQL API: the address its GraphQL endpoint is served on, and a live API key.
struct ProbedApi {
    graphql: String,
    api_key: String,
}

#[tokio::test]
async fn a_response_field_a_resolver_may_not_state_is_withheld_and_classified() {
    let router = emulator();
    // One field per way of stating a response field: the single-field helper, the map helper
    // and the same single-field helper written in a mapping template. Each takes the NAME and
    // the VALUE from the request, so what a row drives is the request rather than the
    // resolver's text.
    let schema = "schema { query: Query }\n\
                  \n\
                  type Query {\n  \
                  stamp(name: String!, note: String!): String\n  \
                  stampMap(name: String!, note: String!): String\n  \
                  stampTemplate(name: String!, note: String!): String\n}\n";
    let stating = "export function request(ctx) { return {payload: null}; }\n\
                   export function response(ctx) {\n  \
                     util.http.addResponseHeader(ctx.args.name, ctx.args.note);\n  \
                     return 'stamped:' + ctx.args.note;\n\
                   }\n";
    let stating_map = "export function request(ctx) { return {payload: null}; }\n\
                       export function response(ctx) {\n  \
                         const fields = {};\n  \
                         fields[ctx.args.name] = ctx.args.note;\n  \
                         util.http.addResponseHeaders(fields);\n  \
                         return 'stamped:' + ctx.args.note;\n\
                       }\n";
    let api = create_api(
        &router,
        "response-fields",
        schema,
        &[
            ("stamp", json!({"code": stating, "runtime": runtime()})),
            ("stampMap", json!({"code": stating_map, "runtime": runtime()})),
            (
                "stampTemplate",
                json!({
                    "requestMappingTemplate":
                        "{\"version\": \"2017-02-28\", \"payload\": {}}",
                    "responseMappingTemplate":
                        "$util.http.addResponseHeader($ctx.args.name, $ctx.args.note)\n\
                         $util.toJson(\"stamped:${ctx.args.note}\")",
                }),
            ),
        ],
    )
    .await;

    /// One row: the name the request asks the resolver to state, and whether the response may
    /// carry it.
    struct Row {
        case: &'static str,
        name: &'static str,
        /// `true` where the plane withholds the field and reports the denial.
        restricted: bool,
    }
    // Source of the restricted names: the restricted response headers the `util.http`
    // reference publishes (the fields the HTTP layer and AppSync's own front door own, and the
    // names under the prefix AWS reserves). The rows name entries the recorded case did not
    // cite, the recorded one, a name differing only in case, and the neighbours of the prefix
    // that are NOT reserved.
    let rows: &[Row] = &[
        Row {
            case: "a field the entity itself owns",
            name: "content-type",
            restricted: true,
        },
        Row {
            case: "another field the HTTP layer owns",
            name: "etag",
            restricted: true,
        },
        Row {
            case: "a name under the reserved prefix",
            name: "x-amz-sim-note",
            restricted: true,
        },
        Row {
            case: "another name under the same prefix",
            name: "x-amz-meta-trace",
            restricted: true,
        },
        Row {
            case: "the same reserved name written in another case",
            name: "X-Amz-Sim-Note",
            restricted: true,
        },
        Row {
            case: "a neighbour of the reserved prefix, which is not reserved",
            name: "x-amzsim-note",
            restricted: false,
        },
        Row {
            case: "a shorter neighbour of it",
            name: "x-am-note",
            restricted: false,
        },
        Row {
            case: "a name of the resolver's own",
            name: "x-sim-note",
            restricted: false,
        },
    ];

    // The two notes drive the VALUE from the request as well, so nothing of an answer is the
    // resolver's text.
    for note in ["first", "second-note"] {
        for field in ["stamp", "stampMap", "stampTemplate"] {
            for row in rows {
                let case = row.case;
                let query = format!(
                    "query {{ {field}(name: \"{}\", note: \"{note}\") }}",
                    row.name
                );
                let (status, fields, answered) =
                    post(case, &api, &json!({"query": query})).await;
                assert_eq!(
                    status, 200,
                    "case {case:?} for {field}/{note:?}: an executed document is answered \
                     200, got {status} and {answered}"
                );
                assert_eq!(
                    answered["data"],
                    json!({field: format!("stamped:{note}")}),
                    "case {case:?} for {field}/{note:?}: the field still resolves, got \
                     {answered}"
                );
                let carried: Vec<&String> = fields
                    .iter()
                    .filter(|(name, _)| name.eq_ignore_ascii_case(row.name))
                    .map(|(_, value)| value)
                    .collect();
                let reported = answered["errors"].as_array().cloned().unwrap_or_default();
                if row.restricted {
                    assert!(
                        !carried.iter().any(|value| *value == note),
                        "case {case:?} for {field}/{note:?}: a restricted field is not \
                         carried, got {carried:?} among {fields:?}"
                    );
                    let expected = restricted_header_message(row.name);
                    assert_eq!(
                        reported.len(),
                        1,
                        "case {case:?} for {field}/{note:?}: exactly the denial is reported, \
                         got {answered}"
                    );
                    let entry = reported.first().cloned().unwrap_or(Value::Null);
                    assert_eq!(
                        (
                            entry["errorType"].as_str(),
                            entry["message"].as_str(),
                            entry["path"].as_array().cloned().unwrap_or_default(),
                        ),
                        (
                            Some(RESTRICTED_HEADER_ERROR_TYPE),
                            Some(expected.as_str()),
                            vec![json!(field)],
                        ),
                        "case {case:?} for {field}/{note:?}: expected the \
                         {RESTRICTED_HEADER_ERROR_TYPE:?} denial worded {expected:?} at the \
                         field's own path, got {entry}"
                    );
                } else {
                    assert!(
                        reported.is_empty(),
                        "case {case:?} for {field}/{note:?}: a name a resolver may state is \
                         reported as nothing, got {answered}"
                    );
                    assert_eq!(
                        carried,
                        vec![note],
                        "case {case:?} for {field}/{note:?}: the response carries the field \
                         the resolver stated, got {fields:?}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn a_range_the_transformation_helpers_build_names_the_two_ends_of_it() {
    let router = emulator();

    /// One row: the field it is driven through, the filter the resolver's own code hands the
    /// helper, and the document that helper must answer for the arguments the request carries.
    struct Row {
        case: &'static str,
        field: &'static str,
        /// The expression the response handler answers, which calls one helper of the family.
        built: String,
        expected: Value,
    }
    /// The bounds and the text every row is driven with, carried as the request's own
    /// arguments so the values in an answer come from the request.
    const LOW: i64 = 2;
    const HIGH: i64 = 9;
    const TOKEN: &str = "draft-";
    let filter = |stated: &str| {
        format!("util.transform.toDynamoDBFilterExpression({stated})")
    };
    // Source of the placeholder grammar: the AppSync transformation-helpers reference, which
    // names an operand after the attribute and the operator (`:title_contains`) and the two
    // ends of a range after the range's own ends (`:<attribute>_between_start` /
    // `:<attribute>_between_end`).
    let rows: Vec<Row> = vec![
        Row {
            case: "a range over one numeric attribute",
            field: "ranged",
            built: filter("{size: {between: [ctx.args.low, ctx.args.high]}}"),
            expected: json!({
                "expression": "(#size BETWEEN :size_between_start AND :size_between_end)",
                "expressionNames": {"#size": "size"},
                "expressionValues": {
                    ":size_between_start": {"N": LOW},
                    ":size_between_end": {"N": HIGH},
                },
            }),
        },
        Row {
            case: "a range between two clauses of other operators",
            field: "mixed",
            built: filter(
                "{status: {eq: ctx.args.token}, \
                 size: {between: [ctx.args.low, ctx.args.high]}, \
                 title: {beginsWith: ctx.args.token}}",
            ),
            expected: json!({
                "expression": "(#status = :status_eq) AND \
                               (#size BETWEEN :size_between_start AND :size_between_end) AND \
                               (begins_with(#title,:title_beginsWith))",
                "expressionNames": {"#status": "status", "#size": "size", "#title": "title"},
                "expressionValues": {
                    ":status_eq": {"S": TOKEN},
                    ":size_between_start": {"N": LOW},
                    ":size_between_end": {"N": HIGH},
                    ":title_beginsWith": {"S": TOKEN},
                },
            }),
        },
        Row {
            case: "a range over TEXT bounds",
            field: "lettered",
            built: filter("{title: {between: [ctx.args.token, ctx.args.token + 'z']}}"),
            expected: json!({
                "expression": "(#title BETWEEN :title_between_start AND :title_between_end)",
                "expressionNames": {"#title": "title"},
                "expressionValues": {
                    ":title_between_start": {"S": TOKEN},
                    ":title_between_end": {"S": format!("{TOKEN}z")},
                },
            }),
        },
        Row {
            case: "two ranges over two attributes",
            field: "twinned",
            built: filter(
                "{size: {between: [ctx.args.low, ctx.args.high]}, \
                 score: {between: [ctx.args.low, ctx.args.high]}}",
            ),
            expected: json!({
                "expression": "(#size BETWEEN :size_between_start AND :size_between_end) AND \
                               (#score BETWEEN :score_between_start AND :score_between_end)",
                "expressionNames": {"#size": "size", "#score": "score"},
                "expressionValues": {
                    ":size_between_start": {"N": LOW},
                    ":size_between_end": {"N": HIGH},
                    ":score_between_start": {"N": LOW},
                    ":score_between_end": {"N": HIGH},
                },
            }),
        },
        Row {
            case: "a range beside another comparison of the SAME attribute",
            field: "doubled",
            built: filter(
                "{size: {between: [ctx.args.low, ctx.args.high], ne: ctx.args.high}}",
            ),
            expected: json!({
                "expression": "(#size BETWEEN :size_between_start AND :size_between_end) AND \
                               (#size <> :size_ne)",
                "expressionNames": {"#size": "size"},
                "expressionValues": {
                    ":size_between_start": {"N": LOW},
                    ":size_between_end": {"N": HIGH},
                    ":size_ne": {"N": HIGH},
                },
            }),
        },
        Row {
            case: "a range over a nested attribute, whose dot no placeholder carries",
            field: "nested",
            built: filter("{'item.size': {between: [ctx.args.low, ctx.args.high]}}"),
            expected: json!({
                "expression": "(#item.#size BETWEEN :item_size_between_start AND \
                               :item_size_between_end)",
                "expressionNames": {"#item": "item", "#size": "size"},
                "expressionValues": {
                    ":item_size_between_start": {"N": LOW},
                    ":item_size_between_end": {"N": HIGH},
                },
            }),
        },
        Row {
            case: "the same range built by the CONDITION helper of the family",
            field: "conditioned",
            built: "util.transform.toDynamoDBConditionExpression(\
                    {version: {between: [ctx.args.low, ctx.args.high]}})"
                .to_string(),
            expected: json!({
                "expression": "(#version BETWEEN :version_between_start AND \
                               :version_between_end)",
                "expressionNames": {"#version": "version"},
                "expressionValues": {
                    ":version_between_start": {"N": LOW},
                    ":version_between_end": {"N": HIGH},
                },
            }),
        },
    ];

    let mut schema = String::from("schema { query: Query }\n\ntype Query {\n");
    for row in &rows {
        schema.push_str(&format!(
            "  {}(low: Int!, high: Int!, token: String!): String\n",
            row.field
        ));
    }
    schema.push_str("}\n");
    let definitions: Vec<(&str, Value)> = rows
        .iter()
        .map(|row| {
            (
                row.field,
                json!({
                    "code": format!(
                        "export function request(ctx) {{ return {{payload: null}}; }}\n\
                         export function response(ctx) {{ return {}; }}\n",
                        row.built
                    ),
                    "runtime": runtime(),
                }),
            )
        })
        .collect();
    let api = create_api(&router, "ranges", &schema, &definitions).await;

    for row in &rows {
        let case = row.case;
        let query = format!(
            "query {{ {}(low: {LOW}, high: {HIGH}, token: \"{TOKEN}\") }}",
            row.field
        );
        let (status, _fields, answered) = post(case, &api, &json!({"query": query})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: an executed document is answered 200, got {status} and {answered}"
        );
        assert!(
            answered.get("errors").is_none(),
            "case {case:?}: a filter the helper builds reports no error, got {answered}"
        );
        let text = answered["data"][row.field].as_str().unwrap_or_default();
        let built: Value = serde_json::from_str(text).unwrap_or_else(|_| {
            panic!("case {case:?}: the helper answers the document as JSON text, got {text:?}")
        });
        assert_eq!(
            built, row.expected,
            "case {case:?}: expected {}, got {built}",
            row.expected
        );
    }
}

/// The `runtime` member a definition written in `code` carries.
fn runtime() -> Value {
    json!({"name": RUNTIME.0, "runtimeVersion": RUNTIME.1})
}

/// POST one GraphQL document to the address the API published, carrying the API's own key, and
/// answer the status, the response's own fields and the document.
async fn post(
    case: &str,
    api: &ProbedApi,
    body: &Value,
) -> (u16, Vec<(String, String)>, Value) {
    try_post_answer(
        case,
        &api.graphql,
        GRAPHQL_PATH,
        "POST",
        body,
        &[("x-api-key", api.api_key.as_str())],
    )
    .await
    .unwrap_or_else(|| {
        panic!(
            "case {case:?}: the published GraphQL endpoint {:?} must answer this request",
            api.graphql
        )
    })
}

/// Create one `API_KEY` GraphQL API serving `schema`, with the `NONE` data source and one unit
/// resolver per `(field, definition)` on the query root.
async fn create_api(
    router: &MultiServiceRouter,
    name: &str,
    schema: &str,
    definitions: &[(&str, Value)],
) -> ProbedApi {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({
            "name": format!("util-fidelity-{name}"),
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
    install_schema(router, &api_id, schema).await;
    let (status, source) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({"name": DATA_SOURCE, "type": "NONE"})),
    )
    .await;
    assert_eq!(status, 200, "CreateDataSource must answer 200, got {source}");
    for (field, definition) in definitions {
        let mut request = json!({
            "fieldName": field,
            "kind": "UNIT",
            "dataSourceName": DATA_SOURCE,
        });
        if let Some(members) = definition.as_object() {
            for (member, value) in members {
                request[member] = value.clone();
            }
        }
        let (status, resolver) = appsync(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/Query/resolvers"),
            Some(request),
        )
        .await;
        assert_eq!(
            status, 200,
            "CreateResolver for Query.{field} must answer 200, got {resolver}"
        );
    }
    ProbedApi {
        graphql,
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}
