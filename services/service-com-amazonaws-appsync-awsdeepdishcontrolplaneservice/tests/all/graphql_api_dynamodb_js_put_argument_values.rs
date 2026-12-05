// SPDX-License-Identifier: CC0-1.0

//! What an APPSYNC_JS resolver's `ddb.put` writes when the item's values come from the
//! MUTATION'S OWN ARGUMENTS rather than from literals in the code, and what the mutation
//! answers while it writes them.
//!
//! The rule these cases assert, one level above the recorded case (one mutation whose request
//! handler returns `put({key, item})` over an item built from `ctx.args` and whose response
//! handler returns `ctx.result`):
//!
//! > A mutation served by an APPSYNC_JS resolver over an `AMAZON_DYNAMODB` data source is
//! > answered `200` with no `errors` and with the response handler's value projected onto the
//! > field's selection, and the `PutItem` it issues stores every JavaScript value of the item
//! > as the DynamoDB type that holds it — a string as `S`, a number as `N` carrying its decimal
//! > text, a boolean as `BOOL`, a null as `NULL`, an object as `M` and an array as `L`, each
//! > member and element marshalled the same way however deeply it nests — whatever the values
//! > the request supplied are, and however often the same mutation is repeated.
//!
//! The rows span what the rule generalises over: the VALUE each argument carries (a positive,
//! a zero, a negative and a large integer; fractional numbers; both booleans; titles of plain,
//! spaced and non-ASCII text), the TYPE of the GraphQL argument it arrives as (`String`, `Int`,
//! `Float`, `Boolean`, `ID`), the DEPTH the value is written at (an attribute, a map member, a
//! member of a map inside a map, an element of a list and of a list inside a list), the COUNT
//! of members an object and a list carry (a case writing an empty one of each), and the number
//! of TIMES the mutation is posted (the recorded client posts it repeatedly before reading).
//!
//! What the table holds is read back through DynamoDB's own reader, so an item that did not
//! reach that service cannot pass, and every expected attribute is computed from the arguments
//! the case sent rather than written out.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api::LOOPBACK_HOST;
use crate::event_api_data_plane::appsync;
use crate::graphql_api_iam_realtime_dynamodb_flow::{
    create_role, create_table, dynamodb, emulator, KEY_ATTRIBUTE, REGION, TABLE,
};
use crate::graphql_api_mapping_template_resolvers::{install_schema, post_graphql, GraphqlApi};

/// The name of the `AMAZON_DYNAMODB` data source the resolvers of this suite are bound to.
const DATA_SOURCE: &str = "Records";

/// The `runtime` the resolvers of this suite are defined under. Source: `AppSyncRuntime`'s own
/// values (`smithy_query(query="shape",shape="AppSyncRuntime,RuntimeName")`).
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// The schema the API is created with: the mutation carries one argument per GraphQL scalar the
/// item's values arrive as, and the type it answers declares the ONE member the recorded client
/// selects, so what the field answers is projected onto that member alone.
const SCHEMA: &str = "schema { query: Query mutation: Mutation }\n\
                      \n\
                      type Saved {\n  id: ID!\n}\n\
                      \n\
                      type Query {\n  ping: String\n}\n\
                      \n\
                      type Mutation {\n  \
                      saveRecord(id: ID!, title: String!, count: Int!, \
                      ratio: Float!, active: Boolean!): Saved\n  \
                      saveEmpties(id: ID!): Saved\n}\n";

/// How many times the mutation of one case is posted: the recorded client waits for SEVERAL
/// consecutive clean answers before reading the table, so one answered call is not enough to
/// hold the rule — a put of the same item has to be answered alike every time.
const REPEATS: usize = 3;

/// RULE: a `ddb.put` of an item built from the mutation's arguments is answered, repeatedly, and
/// stores each value under the DynamoDB type that holds it.
#[tokio::test]
async fn a_js_put_of_argument_values_is_answered_and_marshalled_by_type() {
    let router = emulator();
    let table_arn = create_table(&router).await;
    let role = create_role(&router, "appsync-js-arguments-role", &table_arn).await;
    let api = create_api(&router, &role).await;

    /// One case: the arguments the mutation is posted with, and the decimal text each number
    /// among them is held as.
    struct Case<'a> {
        case: &'a str,
        id: &'a str,
        title: &'a str,
        count: i64,
        ratio: f64,
        /// The decimal text `ratio` is held as — written out because a number's TEXT is what
        /// DynamoDB carries, and every row's ratio is a value a decimal text states exactly.
        ratio_text: &'a str,
        active: bool,
    }
    let cases = [
        Case {
            case: "a positive count, a true flag and a plain title",
            id: "R-plain",
            title: "first record",
            count: 7,
            ratio: 0.5,
            ratio_text: "0.5",
            active: true,
        },
        Case {
            case: "a zero count, a false flag and a negative ratio",
            id: "R-zero",
            title: "zeroed",
            count: 0,
            ratio: -0.25,
            ratio_text: "-0.25",
            active: false,
        },
        Case {
            case: "a negative count and a title carrying spaces and non-ASCII text",
            id: "R-negative",
            title: "tâche deux — ✓",
            count: -12,
            ratio: 1.5,
            ratio_text: "1.5",
            active: true,
        },
        Case {
            case: "a large count and a small fractional ratio",
            id: "R-large",
            title: "many",
            count: 2_147_483_647,
            ratio: 0.125,
            ratio_text: "0.125",
            active: false,
        },
    ];
    let document = "mutation S($id: ID!, $title: String!, $count: Int!, \
                    $ratio: Float!, $active: Boolean!) \
                    { saveRecord(id: $id, title: $title, count: $count, \
                    ratio: $ratio, active: $active) { id } }";
    for case in &cases {
        let what = case.case;
        let variables = json!({
            "id": case.id,
            "title": case.title,
            "count": case.count,
            "ratio": case.ratio,
            "active": case.active,
        });
        // The attributes the table must hold for that key: every value of the item the request
        // handler builds, under the type that holds it, computed from what this case SENT.
        let count = case.count.to_string();
        let held = json!({
            KEY_ATTRIBUTE: {"S": case.id},
            "title": {"S": case.title},
            "count": {"N": count},
            "ratio": {"N": case.ratio_text},
            "active": {"BOOL": case.active},
            "note": {"NULL": true},
            "meta": {"M": {
                "color": {"S": case.title},
                "size": {"N": count},
                "deep": {"M": {"flag": {"BOOL": case.active}}},
            }},
            "steps": {"L": [
                {"N": count},
                {"S": case.title},
                {"L": [{"BOOL": case.active}, {"NULL": true}]},
            ]},
        });
        for attempt in 1..=REPEATS {
            let (status, body) = post_graphql(
                what,
                &api,
                &json!({"query": document, "variables": variables}),
                &[("x-api-key", api.api_key.as_str())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {what:?} on attempt {attempt}: expected the mutation to be answered 200, \
                 got {status} and {body}"
            );
            assert_eq!(
                body.get("errors"),
                None,
                "case {what:?} on attempt {attempt}: expected no errors member, got {body}"
            );
            assert_eq!(
                body.get("data").and_then(|data| data.get("saveRecord")),
                Some(&json!({"id": case.id})),
                "case {what:?} on attempt {attempt}: expected the field to answer the one member \
                 selected, got {body}"
            );
            // The write is observable after EVERY answered call, and a put of the same item
            // leaves the same attributes behind.
            let read = read_item(&router, case.id).await;
            assert_eq!(
                read.get("Item"),
                Some(&held),
                "case {what:?} on attempt {attempt}: expected the table to hold {held}, got {read}"
            );
        }
    }

    // The COUNT a map and a list carry is one of the things the marshalling spans: an empty
    // object is still an `M` and an empty array still an `L`, each holding nothing.
    let (status, body) = post_graphql(
        "an item whose map and list are empty",
        &api,
        &json!({
            "query": "mutation S($id: ID!) { saveEmpties(id: $id) { id } }",
            "variables": {"id": "R-empty"},
        }),
        &[("x-api-key", api.api_key.as_str())],
    )
    .await;
    assert_eq!(
        (status, body.get("errors")),
        (200, None),
        "case an item whose map and list are empty: expected it to be answered, \
         got {status} and {body}"
    );
    let read = read_item(&router, "R-empty").await;
    assert_eq!(
        read.get("Item"),
        Some(&json!({
            KEY_ATTRIBUTE: {"S": "R-empty"},
            "meta": {"M": {}},
            "steps": {"L": []},
            "note": {"NULL": true},
        })),
        "case an item whose map and list are empty: expected an empty map and list to be held \
         as such, got {read}"
    );
}

/// What the table holds for `id`, read through DynamoDB's own reader with a consistent read.
async fn read_item(router: &MultiServiceRouter, id: &str) -> Value {
    dynamodb(
        router,
        "GetItem",
        json!({
            "TableName": TABLE,
            "Key": {KEY_ATTRIBUTE: {"S": id}},
            "ConsistentRead": true,
        }),
    )
    .await
}

/// Create the `API_KEY` API with [`SCHEMA`], the `AMAZON_DYNAMODB` data source reached under
/// `role_arn`, and one APPSYNC_JS resolver per mutation field.
async fn create_api(router: &MultiServiceRouter, role_arn: &str) -> GraphqlApi {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({"name": "js-argument-records", "authenticationType": "API_KEY"})),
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
        Some(json!({
            "name": DATA_SOURCE,
            "type": "AMAZON_DYNAMODB",
            "serviceRoleArn": role_arn,
            "dynamodbConfig": {"tableName": TABLE, "awsRegion": REGION},
        })),
    )
    .await;
    assert_eq!(status, 200, "CreateDataSource must answer 200, got {source}");
    for (field, request_handler) in RESOLVERS {
        let (status, resolver) = appsync(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/Mutation/resolvers"),
            Some(json!({
                "fieldName": field,
                "kind": "UNIT",
                "dataSourceName": DATA_SOURCE,
                "code": format!("{request_handler}\n{RESPONSE_HANDLER}"),
                "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "CreateResolver for Mutation.{field} must answer 200, got {resolver}"
        );
    }
    GraphqlApi {
        api_id,
        graphql,
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}

/// The response handler every resolver of this suite shares: the recorded one, which answers
/// what the call resolved with and nothing else.
const RESPONSE_HANDLER: &str = "export function response(ctx) {\n  return ctx.result;\n}\n";

/// Every resolver of this suite: the mutation field it is defined on, and the request handler
/// that builds the item — from the field's own arguments, at the depths the rows span.
const RESOLVERS: &[(&str, &str)] = &[
    (
        "saveRecord",
        "import * as ddb from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         const { id, title, count, ratio, active } = ctx.args;\n  \
         return ddb.put({\n    \
         key: { id },\n    \
         item: {\n      \
         title,\n      \
         count,\n      \
         ratio,\n      \
         active,\n      \
         note: null,\n      \
         meta: { color: title, size: count, deep: { flag: active } },\n      \
         steps: [count, title, [active, null]],\n    \
         },\n  \
         });\n}\n",
    ),
    (
        "saveEmpties",
        "import { put } from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return put({ key: { id: ctx.args.id }, \
         item: { meta: {}, steps: [], note: null } });\n}\n",
    ),
];
