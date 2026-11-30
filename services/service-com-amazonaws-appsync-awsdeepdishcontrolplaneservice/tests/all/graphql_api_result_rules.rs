// SPDX-License-Identifier: CC0-1.0

//! What the GraphQL RESULT of one executed request carries beyond the values its resolvers
//! produced, driven over the address the API publishes for its GraphQL endpoint.
//!
//! The rules these cases assert, each one level above its recorded case:
//!
//! > 1. A `null` is admitted only where the type the schema declares for the field admits one:
//! >    "if a non-nullable field produces an error, the error will be thrown upwards to the
//! >    first nullable field available" (`UpdateGraphqlApiRequest$queryDepthLimit`), so the
//! >    nearest ancestor that admits a null takes it — the request's whole `data` where no
//! >    ancestor does — while the error of the field that failed stays reported at that field's
//! >    own path.
//! > 2. A mapping template's early `#return` ends the step it belongs to with the VALUE it
//! >    named, and for the before template of a `PIPELINE` resolver that step is the resolver:
//! >    its functions and its after template do not run. A pipeline that runs through carries
//! >    its state in `$ctx.stash`, which every step of one resolution shares, and each function
//! >    is handed the previous step's result as `$ctx.prev.result`.
//! > 3. The limits the API's own configuration puts on a request are enforced where it is
//! >    executed: a selection deeper than `queryDepthLimit`, and a resolver past
//! >    `resolverCountLimit`, is not dispatched, and the request is answered `200` with ONE
//! >    typed error of that limit against the operation — no field path — beside the data it
//! >    did resolve. A limit of `0` bounds nothing.
//! > 4. Every error about a SELECTION carries the `locations` of that selection: the line and
//! >    the column, both counted from one, where it was written in the document the client
//! >    sent.
//!
//! Each case is driven as a client drives it: a `POST` to the socket `uris.GRAPHQL` names,
//! carrying the API's own key.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api_data_plane::appsync;
use crate::graphql_api_mapping_template_resolvers::{
    emulator, install_schema, post_graphql, GraphqlApi,
};

/// The name of the local data source every resolver of this suite resolves against: `NONE` is
/// "There is no data source", so the request half's own payload is the result.
const DATA_SOURCE: &str = "local";

/// The `functionVersion` a function defined in templates carries: "when using VTL and mapping
/// templates, the `functionVersion` is required" and "the only supported value is 2018-05-29"
/// (`CreateFunction$functionVersion`).
const FUNCTION_VERSION: &str = "2018-05-29";

#[tokio::test]
async fn a_null_a_non_null_field_is_left_holding_is_thrown_up_to_the_nearest_nullable_parent() {
    let router = emulator();
    let api = create_api(
        &router,
        "coercion",
        "schema { query: Query }\n\
         \n\
         type Query {\n  \
           widget: Widget\n  \
           deep: Deep\n  \
           required: Widget!\n  \
           widgets: [Widget!]\n  \
           plain: String\n\
         }\n\
         \n\
         type Widget {\n  id: ID!\n  mandatory: String!\n  optional: String\n}\n\
         \n\
         type Deep {\n  inner: Widget!\n}\n",
    )
    .await;
    for (type_name, field, request, response) in [
        (
            "Query",
            "widget",
            payload("\"id\": \"w-1\""),
            "$util.toJson($ctx.result)",
        ),
        ("Query", "deep", payload("\"kept\": true"), "$util.toJson($ctx.result)"),
        (
            "Query",
            "required",
            payload("\"id\": \"w-3\""),
            "$util.toJson($ctx.result)",
        ),
        (
            "Query",
            "widgets",
            payload("\"items\": [{\"id\": \"w-4\"}]"),
            "$util.toJson($ctx.result.items)",
        ),
        (
            "Query",
            "plain",
            payload("\"msg\": \"plain-value\""),
            "$util.toJson($ctx.result.msg)",
        ),
        (
            "Deep",
            "inner",
            payload("\"id\": \"w-9\""),
            "$util.toJson($ctx.result)",
        ),
        (
            "Widget",
            "mandatory",
            payload("\"msg\": \"unused\""),
            "$util.error(\"mandatory-boom\", \"MandatoryBoomType\")",
        ),
        (
            "Widget",
            "optional",
            payload("\"msg\": \"unused\""),
            "$util.error(\"optional-boom\", \"OptionalBoomType\")",
        ),
    ] {
        create_resolver(&router, &api.api_id, type_name, field, &request, response).await;
    }

    /// One row: the document a client POSTs, what the result must carry under `data`, and the
    /// path and class of the one error it must report.
    struct Row<'a> {
        case: &'a str,
        query: &'a str,
        data: Value,
        error_path: Value,
        error_type: &'a str,
    }
    // The rows differ along what the rule generalises over: whether the failing field's own
    // type admits a null, how far up the first ancestor that admits one sits (the parent
    // object, a grandparent, the request's whole data), the FORM the failing position takes
    // (a member of an object, an element of a list of non-null elements), and — as controls —
    // a selection nothing fails in and a non-null field that resolves.
    let rows: &[Row] = &[
        Row {
            case: "a failed non-null member nulls its nullable parent",
            query: "query { widget { id mandatory } }",
            data: json!({"widget": Value::Null}),
            error_path: json!(["widget", "mandatory"]),
            error_type: "MandatoryBoomType",
        },
        Row {
            case: "a failed NULLABLE member keeps its parent",
            query: "query { widget { id optional } }",
            data: json!({"widget": {"id": "w-1", "optional": Value::Null}}),
            error_path: json!(["widget", "optional"]),
            error_type: "OptionalBoomType",
        },
        Row {
            case: "the null travels past a non-null ancestor to the first nullable one",
            query: "query { deep { inner { id mandatory } } }",
            data: json!({"deep": Value::Null}),
            error_path: json!(["deep", "inner", "mandatory"]),
            error_type: "MandatoryBoomType",
        },
        Row {
            case: "a request no position of which admits the null is answered data null",
            query: "query { required { id mandatory } }",
            data: Value::Null,
            error_path: json!(["required", "mandatory"]),
            error_type: "MandatoryBoomType",
        },
        Row {
            case: "a null element of a list of non-null elements nulls the list",
            query: "query { widgets { id mandatory } }",
            data: json!({"widgets": Value::Null}),
            error_path: json!(["widgets", 0, "mandatory"]),
            error_type: "MandatoryBoomType",
        },
    ];
    for row in rows {
        let case = row.case;
        let (status, answered) = post_graphql(
            case,
            &api,
            &json!({"query": row.query}),
            &[("x-api-key", api.api_key.as_str())],
        )
        .await;
        assert_eq!(
            (status, &answered["data"]),
            (200, &row.data),
            "case {case:?}: expected {} under data, got {status} and {answered}",
            row.data
        );
        let errors = answered["errors"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            errors.len(),
            1,
            "case {case:?}: expected the one error of the field that failed, got {answered}"
        );
        let reported = (
            errors[0]["path"].clone(),
            errors[0]["errorType"].as_str().unwrap_or_default().to_string(),
        );
        assert_eq!(
            reported,
            (row.error_path.clone(), row.error_type.to_string()),
            "case {case:?}: expected the error of {} typed {}, got {answered}",
            row.error_path,
            row.error_type
        );
    }

    // And the controls: a selection nothing failed in resolves whole, with no error at all.
    for (case, query, data) in [
        (
            "a selection nothing failed in",
            "query { widget { id } plain }",
            json!({"widget": {"id": "w-1"}, "plain": "plain-value"}),
        ),
        (
            "a non-null field that resolves",
            "query { required { id } }",
            json!({"required": {"id": "w-3"}}),
        ),
        (
            "a list of non-null elements none of which failed",
            "query { widgets { id } }",
            json!({"widgets": [{"id": "w-4"}]}),
        ),
    ] {
        let (status, answered) = post_graphql(
            case,
            &api,
            &json!({"query": query}),
            &[("x-api-key", api.api_key.as_str())],
        )
        .await;
        assert_eq!(
            (status, &answered["data"], answered["errors"].as_array()),
            (200, &data, None),
            "case {case:?}: expected {data} under data and no error, got {status} and {answered}"
        );
    }
}

#[tokio::test]
async fn a_pipeline_resolver_composes_its_functions_through_the_stash_and_the_previous_result() {
    let router = emulator();
    let api = create_api(
        &router,
        "pipeline",
        "schema { query: Query mutation: Mutation }\n\
         \n\
         type Query {\n  ping: String\n}\n\
         \n\
         type Mutation {\n  compose(tenant: String!): String\n}\n",
    )
    .await;
    // The first function STASHES what the field was called with and the second reads the
    // previous step's result, so what the resolver answers proves both seams ran.
    let first = create_function(
        &router,
        &api.api_id,
        "stashTenant",
        "#set($ctx.stash.tenant = $ctx.args.tenant)\n\
         {\"version\": \"2018-05-29\", \"payload\": {}}",
        "$util.toJson(\"one\")",
    )
    .await;
    let second = create_function(
        &router,
        &api.api_id,
        "readPrevious",
        "{\"version\": \"2018-05-29\", \"payload\": {}}",
        "$util.toJson(\"fn2-saw-${ctx.prev.result}\")",
    )
    .await;
    let (status, created) = appsync(
        &router,
        "POST",
        &format!("/v1/apis/{}/types/Mutation/resolvers", api.api_id),
        Some(json!({
            "fieldName": "compose",
            "kind": "PIPELINE",
            "pipelineConfig": {"functions": [first, second]},
            "requestMappingTemplate": "{}",
            "responseMappingTemplate":
                "$util.toJson(\"${ctx.prev.result}|${ctx.stash.tenant}\")",
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateResolver for the pipeline must answer 200, got {created}"
    );

    // The rows differ along the value the document carries the argument as: the pipeline
    // composes whatever the field was called with.
    for (case, tenant) in [
        ("the recorded tenant", "acme"),
        ("another tenant", "other-tenant"),
        ("a tenant with a separator of its own", "a|b"),
    ] {
        let (status, answered) = post_graphql(
            case,
            &api,
            &json!({
                "query": "mutation M($t: String!) { compose(tenant: $t) }",
                "variables": {"t": tenant},
            }),
            &[("x-api-key", api.api_key.as_str())],
        )
        .await;
        let expected = format!("fn2-saw-one|{tenant}");
        assert_eq!(
            (
                status,
                answered["data"]["compose"].as_str(),
                answered["errors"].as_array()
            ),
            (200, Some(expected.as_str()), None),
            "case {case:?}: expected {expected:?} under data.compose and no error, got {status} \
             and {answered}"
        );
    }

    // And a before template that RETURNS EARLY ends the resolver with the value it named: no
    // function of the pipeline and no after template runs, so neither the stash nor the
    // previous result is in the answer.
    for (case, returned, expected) in [
        (
            "an early return naming a string",
            "#return(\"short-circuited\")".to_string(),
            json!("short-circuited"),
        ),
        (
            "an early return naming a value of the arguments",
            "#return($ctx.args.tenant)".to_string(),
            json!("acme"),
        ),
        (
            "an early return naming a value the template built",
            "#set($out = \"built-${ctx.args.tenant}\")#return($out)".to_string(),
            json!("built-acme"),
        ),
    ] {
        let (status, updated) = appsync(
            &router,
            "POST",
            &format!("/v1/apis/{}/types/Mutation/resolvers/compose", api.api_id),
            Some(json!({
                "kind": "PIPELINE",
                "pipelineConfig": {"functions": [first, second]},
                "requestMappingTemplate": returned,
                "responseMappingTemplate":
                    "$util.toJson(\"${ctx.prev.result}|${ctx.stash.tenant}\")",
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateResolver must answer 200, got {updated}"
        );
        let (status, answered) = post_graphql(
            case,
            &api,
            &json!({
                "query": "mutation M($t: String!) { compose(tenant: $t) }",
                "variables": {"t": "acme"},
            }),
            &[("x-api-key", api.api_key.as_str())],
        )
        .await;
        assert_eq!(
            (status, &answered["data"]["compose"], answered["errors"].as_array()),
            (200, &expected, None),
            "case {case:?}: expected {expected} under data.compose and no error, got {status} \
             and {answered}"
        );
    }
}

#[tokio::test]
async fn the_apis_own_depth_and_resolver_count_limits_are_enforced_where_it_is_executed() {
    let router = emulator();
    let api = create_api(
        &router,
        "limits",
        "schema { query: Query }\n\
         \n\
         type Query {\n  top: Top\n  sibling: String\n}\n\
         \n\
         type Top {\n  name: String\n  nested: Nested\n}\n\
         \n\
         type Nested {\n  leaf: String\n}\n",
    )
    .await;
    for (field, request, response) in [
        (
            "top",
            payload("\"name\": \"top-name\", \"nested\": {\"leaf\": \"leaf-value\"}"),
            "$util.toJson($ctx.result)",
        ),
        (
            "sibling",
            payload("\"msg\": \"sibling-value\""),
            "$util.toJson($ctx.result.msg)",
        ),
    ] {
        create_resolver(&router, &api.api_id, "Query", field, &request, response).await;
    }

    /// One row: the limits the API is configured with, the document, the data the request
    /// still resolves and the class of the one limit error it reports — `None` for a request
    /// no limit bounds.
    struct Row<'a> {
        case: &'a str,
        depth_limit: i64,
        resolver_limit: i64,
        query: &'a str,
        data: Value,
        error: Option<(&'a str, &'a str)>,
    }
    // The rows differ along what the rule generalises over: which limit is configured, the
    // value it is configured to (none, one, the depth the document reaches, one below it, a
    // published maximum), and how deep or how resolver-hungry the document is.
    let rows: &[Row] = &[
        Row {
            case: "a selection one level past the depth limit",
            depth_limit: 2,
            resolver_limit: 0,
            query: "query { top { nested { leaf } } }",
            data: json!({"top": {"nested": {"leaf": Value::Null}}}),
            error: Some(("QueryDepthLimitReached", "Query depth limit reached.")),
        },
        Row {
            case: "a selection AT the depth limit",
            depth_limit: 2,
            resolver_limit: 0,
            query: "query { top { name } }",
            data: json!({"top": {"name": "top-name"}}),
            error: None,
        },
        Row {
            case: "a one-level limit, which the second level falls out of",
            depth_limit: 1,
            resolver_limit: 0,
            query: "query { top { name } }",
            data: json!({"top": {"name": Value::Null}}),
            error: Some(("QueryDepthLimitReached", "Query depth limit reached.")),
        },
        Row {
            case: "no depth limit at all",
            depth_limit: 0,
            resolver_limit: 0,
            query: "query { top { nested { leaf } } }",
            data: json!({"top": {"nested": {"leaf": "leaf-value"}}}),
            error: None,
        },
        Row {
            case: "the published maximum depth, which nothing reaches",
            depth_limit: 75,
            resolver_limit: 0,
            query: "query { top { nested { leaf } } }",
            data: json!({"top": {"nested": {"leaf": "leaf-value"}}}),
            error: None,
        },
        Row {
            case: "a second resolver past the resolver-count limit",
            depth_limit: 0,
            resolver_limit: 1,
            query: "query { top { name } sibling }",
            data: json!({"top": {"name": "top-name"}, "sibling": Value::Null}),
            error: Some((
                "ResolverExecutionLimitReached",
                "Resolver invocation limit reached.",
            )),
        },
        Row {
            case: "both resolvers within the resolver-count limit",
            depth_limit: 0,
            resolver_limit: 2,
            query: "query { top { name } sibling }",
            data: json!({"top": {"name": "top-name"}, "sibling": "sibling-value"}),
            error: None,
        },
        Row {
            case: "no resolver-count limit at all",
            depth_limit: 0,
            resolver_limit: 0,
            query: "query { top { name } sibling }",
            data: json!({"top": {"name": "top-name"}, "sibling": "sibling-value"}),
            error: None,
        },
        Row {
            case: "the published maximum resolver count, which nothing reaches",
            depth_limit: 0,
            resolver_limit: 10_000,
            query: "query { top { name } sibling }",
            data: json!({"top": {"name": "top-name"}, "sibling": "sibling-value"}),
            error: None,
        },
    ];
    for row in rows {
        let case = row.case;
        let (status, updated) = appsync(
            &router,
            "POST",
            &format!("/v1/apis/{}", api.api_id),
            Some(json!({
                "name": "result-rules-limits",
                "authenticationType": "API_KEY",
                "queryDepthLimit": row.depth_limit,
                "resolverCountLimit": row.resolver_limit,
            })),
        )
        .await;
        assert_eq!(
            (status, updated["graphqlApi"]["queryDepthLimit"].as_i64()),
            (200, Some(row.depth_limit)),
            "case {case:?}: UpdateGraphqlApi must persist the limits, got {status} and {updated}"
        );
        let (status, answered) = post_graphql(
            case,
            &api,
            &json!({"query": row.query}),
            &[("x-api-key", api.api_key.as_str())],
        )
        .await;
        assert_eq!(
            (status, &answered["data"]),
            (200, &row.data),
            "case {case:?}: expected {} under data, got {status} and {answered}",
            row.data
        );
        let errors = answered["errors"].as_array().cloned().unwrap_or_default();
        match row.error {
            None => assert!(
                errors.is_empty(),
                "case {case:?}: expected no limit error, got {answered}"
            ),
            Some((error_type, message)) => {
                assert_eq!(
                    errors.len(),
                    1,
                    "case {case:?}: expected the ONE error of the limit, got {answered}"
                );
                let reported = (
                    errors[0]["errorType"].as_str().unwrap_or_default(),
                    errors[0]["message"].as_str().unwrap_or_default(),
                    errors[0]["path"].clone(),
                );
                assert_eq!(
                    reported,
                    (error_type, message, json!([])),
                    "case {case:?}: expected the limit error against the operation, got \
                     {answered}"
                );
            }
        }
    }
}

#[tokio::test]
async fn every_error_about_a_selection_states_where_in_the_document_it_was_written() {
    let router = emulator();
    let api = create_api(
        &router,
        "locations",
        "schema { query: Query }\n\
         \n\
         type Query {\n  ok: String\n  failing: String\n  guarded: String\n}\n",
    )
    .await;
    for (field, request, response) in [
        (
            "ok",
            payload("\"msg\": \"ok-value\""),
            "$util.toJson($ctx.result.msg)".to_string(),
        ),
        (
            "failing",
            payload("\"msg\": \"unused\""),
            "$util.error(\"resolver-boom\", \"ResolverBoomType\")".to_string(),
        ),
        (
            "guarded",
            payload("\"msg\": \"unused\""),
            "$util.unauthorized()".to_string(),
        ),
    ] {
        create_resolver(&router, &api.api_id, "Query", field, &request, &response).await;
    }

    /// One row: the document, the response key the error is about, and the position in that
    /// document where its selection was written — line and column, both counted from one.
    struct Row<'a> {
        case: &'a str,
        query: &'a str,
        key: &'a str,
        line: u64,
        column: u64,
    }
    // The rows differ along what the rule generalises over: where the failing selection sits
    // in the document (first on its line, after a sibling, on a later line), whether it is
    // written under an alias, which refusal the field reports (a raise of the resolver's own
    // and the refusal of the caller), and the indentation in front of it.
    let rows: &[Row] = &[
        Row {
            case: "a failing field after a sibling on one line",
            query: "query { ok failing }",
            key: "failing",
            line: 1,
            column: 12,
        },
        Row {
            case: "the same selection written on its own line",
            query: "query {\n  ok\n  failing\n}",
            key: "failing",
            line: 3,
            column: 3,
        },
        Row {
            case: "a selection written under an alias",
            query: "query { aliased: failing }",
            key: "aliased",
            line: 1,
            column: 9,
        },
        Row {
            case: "a field the resolver refuses the caller",
            query: "query {\n    guarded\n}",
            key: "guarded",
            line: 2,
            column: 5,
        },
    ];
    for row in rows {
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
            "case {case:?}: a resolver that refused the field is still a 200 result, got \
             {status} and {answered}"
        );
        let errors = answered["errors"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            errors.len(),
            1,
            "case {case:?}: expected the one error of the field that failed, got {answered}"
        );
        let reported = (
            errors[0]["path"].clone(),
            errors[0]["locations"][0]["line"].as_u64(),
            errors[0]["locations"][0]["column"].as_u64(),
        );
        assert_eq!(
            reported,
            (json!([row.key]), Some(row.line), Some(row.column)),
            "case {case:?}: expected the error of {:?} at line {} column {}, got {answered}",
            row.key,
            row.line,
            row.column
        );
        assert_eq!(
            errors[0]["locations"].as_array().map(Vec::len),
            Some(1),
            "case {case:?}: expected the one position the selection was written at, got \
             {answered}"
        );
    }

    // And the sibling of a failing field still resolves, so the errors a result carries are
    // about the selections they name and nothing else.
    let case = "a failing field beside one that resolves";
    let (_, answered) = post_graphql(
        case,
        &api,
        &json!({"query": "query { ok failing }"}),
        &[("x-api-key", api.api_key.as_str())],
    )
    .await;
    assert_eq!(
        answered["data"],
        json!({"ok": "ok-value", "failing": Value::Null}),
        "case {case:?}: expected the sibling resolved beside the null, got {answered}"
    );
}

/// The request template of a local resolver: the `payload` the `NONE` data source passes
/// through, built from `members` — the form AppSync documents for a local resolver.
fn payload(members: &str) -> String {
    format!("{{\"version\": \"2017-02-28\", \"payload\": {{{members}}}}}")
}

/// Create one GraphQL API with an API key, `schema` installed and a `NONE` data source, and
/// read the address its GraphQL endpoint is served on.
async fn create_api(router: &MultiServiceRouter, name: &str, schema: &str) -> GraphqlApi {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({
            "name": format!("result-rules-{name}"),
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
    GraphqlApi {
        api_id,
        graphql,
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}

/// Attach one UNIT resolver written in mapping templates to `field` of `type_name`.
async fn create_resolver(
    router: &MultiServiceRouter,
    api_id: &str,
    type_name: &str,
    field: &str,
    request: &str,
    response: &str,
) {
    let (status, created) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/types/{type_name}/resolvers"),
        Some(json!({
            "fieldName": field,
            "kind": "UNIT",
            "dataSourceName": DATA_SOURCE,
            "requestMappingTemplate": request,
            "responseMappingTemplate": response,
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateResolver for {type_name}.{field} must answer 200, got {created}"
    );
}

/// Create one function written in mapping templates and answer its `functionId`.
async fn create_function(
    router: &MultiServiceRouter,
    api_id: &str,
    name: &str,
    request: &str,
    response: &str,
) -> String {
    let (status, created) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/functions"),
        Some(json!({
            "name": name,
            "dataSourceName": DATA_SOURCE,
            "functionVersion": FUNCTION_VERSION,
            "requestMappingTemplate": request,
            "responseMappingTemplate": response,
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateFunction {name} must answer 200, got {created}"
    );
    created["functionConfiguration"]["functionId"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}
