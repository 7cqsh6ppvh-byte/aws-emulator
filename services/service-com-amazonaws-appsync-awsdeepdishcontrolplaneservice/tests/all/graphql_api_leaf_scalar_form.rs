// SPDX-License-Identifier: CC0-1.0

//! What FORM the value of a leaf field is written in, driven over the address the API
//! publishes for its GraphQL endpoint.
//!
//! The rule this suite asserts, one level above the recorded case (a field declared `String`
//! whose response mapping template rendered the number `2` and that AWS answers with `"2"`):
//!
//! > A resolver's definition produces JSON and the SCHEMA says which form the field is written
//! > in: the value of a leaf field is carried in the form the scalar its declared type names
//! > is written in. A value already of that form stands, and a value of another JSON form that
//! > the scalar represents exactly is converted to it — a number or a boolean under a string
//! > scalar is its own text, a string of digits or a whole number under an integer scalar is
//! > that integer, a numeric string under `Float` is that number, the words `true`/`false`
//! > under `Boolean` are that boolean, and any construct under `AWSJSON` is the JSON text of
//! > it. A value no conversion represents without loss is left as the definition produced it.
//!
//! The rows span what the rule generalises over: WHICH scalar the field declares (`String`,
//! `ID`, `Int`, `Float`, `Boolean`, `AWSTimestamp`, `AWSJSON`), the JSON form the definition
//! produced the value in (a string, an integer, a fraction, a boolean, a structure, a list),
//! how the declaration is wrapped (a name, a list of them) and WHERE in the result the field
//! sits (a root field and a member of an object one level down, which carries no resolver of
//! its own). The catalog of scalars every schema holds without defining them is the service's
//! own (`crate::state::BUILT_IN_SCALARS`), and the forms each is written in are covered over
//! all fourteen of them by the coercion's own cases.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api_data_plane::appsync;
use crate::graphql_api_mapping_template_resolvers::{
    emulator, install_schema, post_graphql, GraphqlApi, DATA_SOURCE,
};

/// The schema this suite installs: one leaf field per scalar form a row exercises, plus an
/// object whose own member is a leaf one level down.
const SCHEMA: &str = "schema { query: Query }\n\
                      \n\
                      type Query {\n  \
                        text: String\n  \
                        word: String\n  \
                        plain: String\n  \
                        identifier: ID\n  \
                        count: Int\n  \
                        whole: Int\n  \
                        ratio: Float\n  \
                        flag: Boolean\n  \
                        at: AWSTimestamp\n  \
                        document: AWSJSON\n  \
                        texts: [String]\n  \
                        holder: Holder\n\
                      }\n\
                      \n\
                      type Holder {\n  label: String\n}\n";

#[tokio::test]
async fn a_leaf_fields_value_is_written_in_the_form_its_declared_scalar_names() {
    let router = emulator();
    let api = create_api(&router, "scalar-form", SCHEMA).await;
    // Each resolver renders ONE value through the `NONE` data source, which passes the request
    // half's own payload through: the form the row's value arrives in is the form the response
    // template rendered, so what the result carries is the schema's doing alone.
    for (field, rendered) in [
        ("text", "2"),
        ("word", "true"),
        ("plain", "\"plain-value\""),
        ("identifier", "42"),
        ("count", "\"7\""),
        ("whole", "3.0"),
        ("ratio", "\"1.25\""),
        ("flag", "\"true\""),
        ("at", "\"1700000000\""),
        ("document", "{\"a\": [1, true]}"),
        ("texts", "[1, \"two\", true]"),
        ("holder", "{\"label\": 5}"),
    ] {
        create_resolver(&router, &api.api_id, "Query", field, rendered).await;
    }

    /// One row: the document a client POSTs and what the result must carry under `data`.
    struct Row<'a> {
        case: &'a str,
        query: &'a str,
        data: Value,
    }
    let rows: &[Row] = &[
        Row {
            case: "a number under String is its own text",
            query: "query { text }",
            data: json!({"text": "2"}),
        },
        Row {
            case: "a boolean under String is its own text",
            query: "query { word }",
            data: json!({"word": "true"}),
        },
        Row {
            case: "a string under String stands",
            query: "query { plain }",
            data: json!({"plain": "plain-value"}),
        },
        Row {
            case: "a number under ID is its own text",
            query: "query { identifier }",
            data: json!({"identifier": "42"}),
        },
        Row {
            case: "a string of digits under Int is that integer",
            query: "query { count }",
            data: json!({"count": 7}),
        },
        Row {
            case: "a whole number under Int is that integer",
            query: "query { whole }",
            data: json!({"whole": 3}),
        },
        Row {
            case: "a numeric string under Float is that number",
            query: "query { ratio }",
            data: json!({"ratio": 1.25}),
        },
        Row {
            case: "the word true under Boolean is that boolean",
            query: "query { flag }",
            data: json!({"flag": true}),
        },
        Row {
            case: "a string of digits under AWSTimestamp is that integer",
            query: "query { at }",
            data: json!({"at": 1_700_000_000_i64}),
        },
        Row {
            case: "a structure under AWSJSON is the JSON text of it",
            query: "query { document }",
            data: json!({"document": "{\"a\":[1,true]}"}),
        },
        Row {
            case: "each element of a list of String is written as that scalar",
            query: "query { texts }",
            data: json!({"texts": ["1", "two", "true"]}),
        },
        Row {
            case: "a member of an object is written as the scalar IT declares",
            query: "query { holder { label } }",
            data: json!({"holder": {"label": "5"}}),
        },
        Row {
            case: "every form at once, in one selection",
            query: "query { text count flag texts holder { label } }",
            data: json!({
                "text": "2",
                "count": 7,
                "flag": true,
                "texts": ["1", "two", "true"],
                "holder": {"label": "5"},
            }),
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
            (status, &answered["data"], answered["errors"].as_array()),
            (200, &row.data, None),
            "case {case:?}: expected {} under data and no error, got {status} and {answered}",
            row.data
        );
    }
}

/// Create one GraphQL API with an API key, `schema` installed and a `NONE` data source, and
/// read the address its GraphQL endpoint is served on.
async fn create_api(router: &MultiServiceRouter, name: &str, schema: &str) -> GraphqlApi {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({
            "name": format!("leaf-form-{name}"),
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

/// Attach one UNIT resolver to `field` of `type_name` whose response template renders
/// `rendered` — the value the field resolves to, written in the form the row chose.
async fn create_resolver(
    router: &MultiServiceRouter,
    api_id: &str,
    type_name: &str,
    field: &str,
    rendered: &str,
) {
    let (status, created) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/types/{type_name}/resolvers"),
        Some(json!({
            "fieldName": field,
            "kind": "UNIT",
            "dataSourceName": DATA_SOURCE,
            "requestMappingTemplate":
                format!("{{\"version\": \"2017-02-28\", \"payload\": {{\"v\": {rendered}}}}}"),
            "responseMappingTemplate": "$util.toJson($ctx.result.v)",
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateResolver for {type_name}.{field} must answer 200, got {created}"
    );
}
