// SPDX-License-Identifier: CC0-1.0

//! What an APPSYNC_JS resolver's `ddb.put` does with an item whose values are NOT all scalars:
//! a map, a list, a null and a number beside the strings.
//!
//! The rule these cases assert, one level above the recorded case (one mutation whose request
//! handler returns `ddb.put({key, item})` for an item carrying a nested map and a list):
//!
//! > The DynamoDB helper module's `put` issues a `PutItem` whose item carries EACH JavaScript
//! > value as the DynamoDB type that holds it — a string as `S`, a number as `N`, a boolean as
//! > `BOOL`, a null as `NULL`, an object as `M` and an array as `L`, each member and element
//! > marshalled the same way however deeply it nests — and the mutation is ANSWERED, whatever
//! > shapes the item carries.
//!
//! The rows span what the rule generalises over: the TYPE of the value (every one of the six),
//! the DEPTH it sits at (an attribute of the item, a member of a map, an element of a list, and
//! a map inside a list), and the number of them. What the table holds is read back through
//! DynamoDB's own reader, so an item that did not reach it cannot pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api::LOOPBACK_HOST;
use crate::event_api_data_plane::appsync;
use crate::graphql_api_iam_realtime_dynamodb_flow::{
    create_role, create_table, dynamodb, emulator, KEY_ATTRIBUTE, REGION, TABLE,
};
use crate::graphql_api_mapping_template_resolvers::{install_schema, post_graphql, GraphqlApi};

/// The name of the `AMAZON_DYNAMODB` data source the resolvers of this suite are bound to.
const DATA_SOURCE: &str = "Notes";

/// The `runtime` the resolvers of this suite are defined under. Source: `AppSyncRuntime`'s own
/// values (`smithy_query(query="shape",shape="AppSyncRuntime,RuntimeName")`).
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// The schema the API is created with: the nested values travel to the client under `AWSJSON`,
/// "a JSON string. Any valid JSON construct".
const SCHEMA: &str = "type Note {\n  \
                      id: ID!\n  title: String\n  count: Int\n  active: Boolean\n  \
                      note: String\n  meta: AWSJSON\n  steps: AWSJSON\n}\n\
                      \n\
                      type Query {\n  getNote(id: ID!): Note\n}\n\
                      \n\
                      type Mutation {\n  \
                      writeNested(id: ID!): Note\n  writeScalarsOnly(id: ID!): Note\n  \
                      writeDeeplyNested(id: ID!): Note\n}\n";

/// RULE: `put` marshals every JavaScript value of the item as the DynamoDB type that holds it,
/// however deeply it nests, and the mutation that writes it is answered.
#[tokio::test]
async fn a_js_put_of_a_nested_item_is_answered_and_marshalled_by_type() {
    let router = emulator();
    let table_arn = create_table(&router).await;
    let role = create_role(&router, "appsync-js-nested-role", &table_arn).await;
    let api = create_api(&router, &role).await;

    /// One case: the mutation it drives, the item key it writes, and the attribute values the
    /// table must hold for that key afterwards.
    struct Case<'a> {
        case: &'a str,
        field: &'a str,
        id: &'a str,
        held: Value,
    }
    let cases = [
        Case {
            case: "an item of scalars only",
            field: "writeScalarsOnly",
            id: "N-scalars",
            held: json!({
                "id": {"S": "N-scalars"},
                "title": {"S": "first"},
            }),
        },
        Case {
            case: "an item carrying every type at the depth of one attribute",
            field: "writeNested",
            id: "N-nested",
            held: json!({
                "id": {"S": "N-nested"},
                "title": {"S": "first"},
                "count": {"N": "3"},
                "active": {"BOOL": true},
                "note": {"NULL": true},
                "meta": {"M": {
                    "owner": {"S": "ann"},
                    "votes": {"N": "2"},
                    "pinned": {"BOOL": false},
                }},
                "steps": {"L": [
                    {"S": "draft"},
                    {"N": "1"},
                    {"NULL": true},
                ]},
            }),
        },
        Case {
            case: "an item whose map and list nest inside each other",
            field: "writeDeeplyNested",
            id: "N-deep",
            held: json!({
                "id": {"S": "N-deep"},
                "meta": {"M": {
                    "tags": {"L": [{"S": "red"}, {"S": "blue"}]},
                    "owner": {"M": {
                        "name": {"S": "ann"},
                        "teams": {"L": [{"M": {"id": {"N": "7"}}}]},
                    }},
                }},
                "steps": {"L": [
                    {"M": {"done": {"BOOL": true}, "at": {"NULL": true}}},
                    {"L": [{"N": "1"}, {"N": "2"}]},
                ]},
            }),
        },
    ];
    for case in &cases {
        let what = case.case;
        let document = format!(
            "mutation M($id: ID!) {{ {}(id: $id) \
             {{ id title count active note meta steps }} }}",
            case.field
        );
        let (status, body) = post_graphql(
            what,
            &api,
            &json!({"query": document, "variables": {"id": case.id}}),
            &[("x-api-key", api.api_key.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {what:?}: a GraphQL request is answered 200, got {status} and {body}"
        );
        assert_eq!(
            body.get("errors"),
            None,
            "case {what:?}: expected the mutation to be answered without errors, got {body}"
        );
        assert_eq!(
            body["data"][case.field]["id"].as_str(),
            Some(case.id),
            "case {what:?}: expected the field to answer the item it wrote, got {body}"
        );
        // What the TABLE holds for that key, through DynamoDB's own reader: each value under
        // the attribute type that holds it.
        let held = dynamodb(
            &router,
            "GetItem",
            json!({
                "TableName": TABLE,
                "Key": {KEY_ATTRIBUTE: {"S": case.id}},
                "ConsistentRead": true,
            }),
        )
        .await;
        assert_eq!(
            held.get("Item"),
            Some(&case.held),
            "case {what:?}: expected the table to hold {}, got {held}",
            case.held
        );
    }

    // And a read back through the API answers the nested values as the JSON their `AWSJSON`
    // fields carry, which is what a client of the mutation above reads.
    let (status, read) = post_graphql(
        "a read of the nested item",
        &api,
        &json!({
            "query": "query Q($id: ID!) { getNote(id: $id) \
                      { id count active meta steps } }",
            "variables": {"id": "N-nested"},
        }),
        &[("x-api-key", api.api_key.as_str())],
    )
    .await;
    assert_eq!(
        (status, read.get("errors")),
        (200, None),
        "case a read of the nested item: expected it to be answered, got {status} and {read}"
    );
    let note = &read["data"]["getNote"];
    assert_eq!(
        (note["count"].as_i64(), note["active"].as_bool()),
        (Some(3), Some(true)),
        "case a read of the nested item: expected the scalars the put wrote, got {read}"
    );
    let meta: Value = serde_json::from_str(note["meta"].as_str().unwrap_or_default())
        .unwrap_or(Value::Null);
    assert_eq!(
        meta,
        json!({"owner": "ann", "votes": 2, "pinned": false}),
        "case a read of the nested item: expected the map the put wrote, got {read}"
    );
    let steps: Value = serde_json::from_str(note["steps"].as_str().unwrap_or_default())
        .unwrap_or(Value::Null);
    assert_eq!(
        steps,
        json!(["draft", 1, null]),
        "case a read of the nested item: expected the list the put wrote, got {read}"
    );
}

/// Create the `API_KEY` API with [`SCHEMA`], the `AMAZON_DYNAMODB` data source reached under
/// `role_arn`, and one APPSYNC_JS resolver per field.
async fn create_api(router: &MultiServiceRouter, role_arn: &str) -> GraphqlApi {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({"name": "js-nested-notes", "authenticationType": "API_KEY"})),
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
    for (type_name, field, request_handler) in RESOLVERS {
        let (status, resolver) = appsync(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/{type_name}/resolvers"),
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
            "CreateResolver for {type_name}.{field} must answer 200, got {resolver}"
        );
    }
    GraphqlApi {
        api_id,
        graphql,
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}

/// The response handler every resolver of this suite shares.
const RESPONSE_HANDLER: &str = "export function response(ctx) {\n  \
                                if (ctx.error) {\n    \
                                util.error(ctx.error.message, ctx.error.type);\n  }\n  \
                                return ctx.result;\n}\n";

/// Every resolver of this suite: the type and the field it is defined on, and the request
/// handler it is defined by — which is where the item each case writes is written.
const RESOLVERS: &[(&str, &str, &str)] = &[
    (
        "Mutation",
        "writeScalarsOnly",
        "import * as ddb from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return ddb.put({key: {id: ctx.args.id}, item: {title: 'first'}});\n}\n",
    ),
    (
        "Mutation",
        "writeNested",
        "import * as ddb from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return ddb.put({\n    \
         key: {id: ctx.args.id},\n    \
         item: {\n      \
         title: 'first',\n      \
         count: 3,\n      \
         active: true,\n      \
         note: null,\n      \
         meta: {owner: 'ann', votes: 2, pinned: false},\n      \
         steps: ['draft', 1, null],\n    \
         },\n  \
         });\n}\n",
    ),
    (
        "Mutation",
        "writeDeeplyNested",
        "import * as ddb from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return ddb.put({\n    \
         key: {id: ctx.args.id},\n    \
         item: {\n      \
         meta: {\n        \
         tags: ['red', 'blue'],\n        \
         owner: {name: 'ann', teams: [{id: 7}]},\n      \
         },\n      \
         steps: [{done: true, at: null}, [1, 2]],\n    \
         },\n  \
         });\n}\n",
    ),
    (
        "Query",
        "getNote",
        "import { get } from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return get({key: {id: ctx.args.id}, consistentRead: true});\n}\n",
    ),
];
