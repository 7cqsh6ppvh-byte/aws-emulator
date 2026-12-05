// SPDX-License-Identifier: CC0-1.0

//! What an APPSYNC_JS resolver's `put` from the `@aws-appsync/utils/dynamodb` module does with
//! an item whose shape is DRAWN rather than written out, and what the mutation that writes it
//! answers.
//!
//! The rule these cases assert, one level above the recorded case (one mutation whose request
//! handler returns `put({key, item})` for an item carrying a nested map and a list):
//!
//! > A mutation served by an APPSYNC_JS resolver over an `AMAZON_DYNAMODB` data source is
//! > ANSWERED — a `200` GraphQL envelope carrying `data`, or one carrying a classifiable
//! > `errors` entry, never nothing — and the `PutItem` its `put` builds stores every JavaScript
//! > value of the item as the DynamoDB attribute type that holds it, each member and element
//! > marshalled the same way however deeply it nests.
//!
//! Marshalling a value is a ROUND TRIP — the value goes in as JavaScript and comes back out of
//! the table as the attribute type that holds it — so the first case is PROPERTY-BASED: each
//! drawn item spans what the rule generalises over (the TYPE of each value, the DEPTH it sits
//! at, the COUNT of members a map and elements a list carry, and the ORDER they are written in)
//! and is compared against the marshalling computed here from the drawn value itself, rather
//! than against a written-out expectation. The draw is bounded, seeded from one drawn seed that
//! every assertion message carries, and writes nothing to disk. One of the six attribute types
//! is forced at the top level of each case in turn, so the cases between them span the whole
//! catalogue whatever the seed, which the suite then asserts.
//!
//! The second case is the other half of the rule: a payload the helper cannot build a request
//! from is answered as a GraphQL error envelope — a status, a message and the path of the field
//! a client can classify the refusal by — and leaves nothing behind in the table.
//!
//! What the table holds is read back through DynamoDB's own reader, so an item that did not
//! reach that service cannot pass.

use std::collections::BTreeSet;

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde_json::{json, Map as JsonMap, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api::LOOPBACK_HOST;
use crate::event_api_data_plane::appsync;
use crate::graphql_api_iam_realtime_dynamodb_flow::{
    create_role, create_table, dynamodb, emulator, KEY_ATTRIBUTE, REGION, TABLE,
};
use crate::graphql_api_mapping_template_resolvers::{install_schema, post_graphql, GraphqlApi};

/// The name of the `AMAZON_DYNAMODB` data source the resolvers of this suite are bound to.
const DATA_SOURCE: &str = "Drawn";

/// The `runtime` the resolvers of this suite are defined under. Source: `AppSyncRuntime`'s own
/// values (`smithy_query(query="shape",shape="AppSyncRuntime,RuntimeName")`).
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// How many items the property-based case draws. Bounded, and a multiple of the catalogue
/// below, so each attribute type is forced at the top level of the same number of cases.
const CASES: usize = 12;

/// The attribute types a plain JavaScript value is held as, each the member of DynamoDB's own
/// attribute value that carries it. Source: that union's members
/// (`smithy_query(query="shape",shape="AttributeValue")` on the DynamoDB model) — `S` a string,
/// `N` a number, `BOOL` a boolean, `NULL` a null ("`\"NULL\": true`"), `M` a map and `L` a list.
/// The three SET members and the binary one are not among them: a JavaScript value has no type
/// of its own that asks for a set, which a resolver states by calling the helper for it.
const ATTRIBUTE_TYPES: [&str; 6] = ["S", "N", "BOOL", "NULL", "M", "L"];

/// The names a drawn attribute, map member or nested member is written under. None of them is
/// the table's own key attribute, so a drawn item never restates the key the `put` addresses.
const NAMES: [&str; 8] = [
    "alpha", "beta", "gamma", "delta", "meta", "steps", "note", "deep",
];

/// The texts a drawn string carries: plain, spaced, non-ASCII and single-character.
const WORDS: [&str; 5] = ["first", "two words", "tâche deux — ✓", "x", "the last one"];

/// The fractional values a drawn number may carry. Each is a value one decimal text states
/// exactly, because the TEXT a number is held as is what a case compares.
const FRACTIONS: [f64; 4] = [0.5, -0.25, 1.5, 0.125];

/// How many levels below an attribute of the item a drawn value may still nest.
const DEPTH: u32 = 3;

/// The schema the API is created with: the item travels in as the JSON text of a `String`
/// argument, which the request handler parses, and the type the mutation answers declares the
/// one member the cases select.
const SCHEMA: &str = "schema { query: Query mutation: Mutation }\n\
                      \n\
                      type Saved {\n  id: ID!\n}\n\
                      \n\
                      type Query {\n  ping: String\n}\n\
                      \n\
                      type Mutation {\n  \
                      saveDrawn(id: ID!, item: String!): Saved\n  \
                      saveUnaddressed(id: ID!): Saved\n}\n";

/// RULE: a `ddb.put` of a drawn item is answered, and stores every value of that item under the
/// DynamoDB attribute type that holds it, however deeply it nests.
#[tokio::test]
async fn a_js_put_of_a_drawn_item_is_answered_and_marshalled_by_type() {
    let seed: u64 = rand::random();
    let mut rng = StdRng::seed_from_u64(seed);
    let router = emulator();
    let table_arn = create_table(&router).await;
    let role = create_role(&router, "appsync-js-drawn-role", &table_arn).await;
    let api = create_api(&router, &role).await;

    let document = "mutation S($id: ID!, $item: String!) \
                    { saveDrawn(id: $id, item: $item) { id } }";
    let mut spanned: BTreeSet<String> = BTreeSet::new();
    for drawn in 0..CASES {
        // The type forced at the top level of this case, so the cases between them span the
        // whole catalogue whatever the seed; everything below it is drawn freely.
        let forced = ATTRIBUTE_TYPES[drawn % ATTRIBUTE_TYPES.len()];
        let item = drawn_item(&mut rng, forced);
        let id = format!("D-{drawn}");
        let case = format!(
            "seed {seed}: case {drawn} forcing {forced} over {}",
            Value::Object(item.clone())
        );
        let held = expected_item(&id, &item);
        for value in held.as_object().into_iter().flatten().map(|(_, value)| value) {
            tags_of(value, &mut spanned);
        }
        let (status, body) = post_graphql(
            &case,
            &api,
            &json!({
                "query": document,
                "variables": {"id": &id, "item": Value::Object(item.clone()).to_string()},
            }),
            &[("x-api-key", api.api_key.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the mutation to be answered 200, got {status} and {body}"
        );
        assert_eq!(
            body.get("errors"),
            None,
            "case {case:?}: expected no errors member, got {body}"
        );
        assert_eq!(
            body.get("data").and_then(|data| data.get("saveDrawn")),
            Some(&json!({"id": &id})),
            "case {case:?}: expected the field to answer the item it wrote, got {body}"
        );
        let read = read_item(&router, &id).await;
        assert_eq!(
            read.get("Item"),
            Some(&held),
            "case {case:?}: expected the table to hold {held}, got {read}"
        );
    }

    // The cases between them really did exercise every attribute type the rule spans, so a
    // passing run is a run that marshalled each of them.
    for attribute_type in ATTRIBUTE_TYPES {
        assert!(
            spanned.contains(attribute_type),
            "seed {seed}: expected the drawn items to span the {attribute_type} attribute type, \
             got {spanned:?}"
        );
    }
}

/// RULE: the invocation ALWAYS answers — a payload no request can be built from comes back as a
/// classifiable GraphQL error rather than as nothing, and writes nothing.
#[tokio::test]
async fn a_js_put_the_helper_cannot_build_is_answered_as_an_error_envelope() {
    let router = emulator();
    let table_arn = create_table(&router).await;
    let role = create_role(&router, "appsync-js-unaddressed-role", &table_arn).await;
    let api = create_api(&router, &role).await;

    let case = "a put whose payload addresses no key";
    let id = "D-unaddressed";
    let (status, body) = post_graphql(
        case,
        &api,
        &json!({
            "query": "mutation S($id: ID!) { saveUnaddressed(id: $id) { id } }",
            "variables": {"id": id},
        }),
        &[("x-api-key", api.api_key.as_str())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected a GraphQL envelope, got {status} and {body}"
    );
    assert_eq!(
        body.pointer("/data/saveUnaddressed"),
        Some(&Value::Null),
        "case {case:?}: expected the refused field to resolve to null, got {body}"
    );
    let errors = body["errors"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        errors.len(),
        1,
        "case {case:?}: expected the refused field's own error, got {body}"
    );
    let entry = errors.first().cloned().unwrap_or(Value::Null);
    assert!(
        entry["message"]
            .as_str()
            .is_some_and(|message| !message.is_empty())
            && entry["path"].as_array().is_some_and(|path| !path.is_empty()),
        "case {case:?}: expected a message and the path a client can classify the refusal by, \
         got {entry}"
    );
    let read = read_item(&router, id).await;
    assert_eq!(
        read.get("Item"),
        None,
        "case {case:?}: expected the refused put to write nothing, got {read}"
    );
}

/// One drawn item: the attribute `forced` is of, and up to three more drawn attributes beside
/// it, each written under a name no other attribute of the item carries.
fn drawn_item(rng: &mut StdRng, forced: &str) -> JsonMap<String, Value> {
    let mut names = NAMES.to_vec();
    let mut item = JsonMap::new();
    item.insert(drawn_name(rng, &mut names), of_type(rng, forced, DEPTH));
    let beside = rng.random_range(0..=3);
    for _ in 0..beside {
        if names.is_empty() {
            break;
        }
        let name = drawn_name(rng, &mut names);
        item.insert(name, drawn_value(rng, DEPTH));
    }
    item
}

/// One name out of the ones still unused, which it then is.
fn drawn_name(rng: &mut StdRng, names: &mut Vec<&'static str>) -> String {
    let at = rng.random_range(0..names.len());
    names.remove(at).to_string()
}

/// One drawn value, of a type drawn from the catalogue: at the bottom of the nesting budget
/// only a SCALAR is drawn, which is what makes the draw finite.
fn drawn_value(rng: &mut StdRng, depth: u32) -> Value {
    let catalogue = if depth == 0 {
        &ATTRIBUTE_TYPES[..4]
    } else {
        &ATTRIBUTE_TYPES[..]
    };
    let drawn = catalogue[rng.random_range(0..catalogue.len())];
    of_type(rng, drawn, depth)
}

/// One drawn value of the type named, with `depth` levels still left to nest in.
fn of_type(rng: &mut StdRng, attribute_type: &str, depth: u32) -> Value {
    match attribute_type {
        "S" => Value::String(WORDS[rng.random_range(0..WORDS.len())].to_string()),
        "N" => drawn_number(rng),
        "BOOL" => Value::Bool(rng.random_bool(0.5)),
        "NULL" => Value::Null,
        "M" => {
            let mut names = NAMES.to_vec();
            let count = rng.random_range(0..=3);
            let mut members = JsonMap::new();
            for _ in 0..count {
                let name = drawn_name(rng, &mut names);
                members.insert(name, drawn_value(rng, depth.saturating_sub(1)));
            }
            Value::Object(members)
        }
        _ => {
            let count = rng.random_range(0..=3);
            Value::Array(
                (0..count)
                    .map(|_| drawn_value(rng, depth.saturating_sub(1)))
                    .collect(),
            )
        }
    }
}

/// One drawn number: an integer, or one of the fractional values above.
fn drawn_number(rng: &mut StdRng) -> Value {
    if rng.random_bool(0.5) {
        json!(rng.random_range(-10_000_i64..=10_000))
    } else {
        json!(FRACTIONS[rng.random_range(0..FRACTIONS.len())])
    }
}

/// What the table must hold for `id` once `item` has been put: the key the `put` addressed, and
/// every value of the item under the attribute type that holds it.
fn expected_item(id: &str, item: &JsonMap<String, Value>) -> Value {
    let mut expected = JsonMap::new();
    expected.insert(KEY_ATTRIBUTE.to_string(), json!({"S": id}));
    for (name, value) in item {
        expected.insert(name.clone(), held_as(value));
    }
    Value::Object(expected)
}

/// One plain JavaScript value as the attribute value DynamoDB holds it as, by the value's own
/// type — the marshalling the rule states, computed here from the drawn value rather than taken
/// from the service under test.
fn held_as(value: &Value) -> Value {
    match value {
        // `NULL` is a BOOLEAN member whose value is `true`, which is how DynamoDB's own reader
        // reports a null attribute.
        Value::Null => json!({"NULL": true}),
        Value::Bool(flag) => json!({"BOOL": flag}),
        // A number travels as its decimal TEXT ("Numbers are sent across the network to
        // DynamoDB as strings").
        Value::Number(count) => json!({"N": count.to_string()}),
        Value::String(text) => json!({"S": text}),
        Value::Array(elements) => {
            json!({"L": elements.iter().map(held_as).collect::<Vec<Value>>()})
        }
        Value::Object(members) => {
            let marshalled: JsonMap<String, Value> = members
                .iter()
                .map(|(name, member)| (name.clone(), held_as(member)))
                .collect();
            json!({"M": marshalled})
        }
    }
}

/// Every attribute type the expected attribute value `held` carries, itself and below it.
fn tags_of(held: &Value, found: &mut BTreeSet<String>) {
    let Some(members) = held.as_object() else {
        return;
    };
    for (attribute_type, content) in members {
        found.insert(attribute_type.clone());
        match content {
            Value::Array(elements) => {
                for element in elements {
                    tags_of(element, found);
                }
            }
            Value::Object(nested) => {
                for member in nested.values() {
                    tags_of(member, found);
                }
            }
            _ => {}
        }
    }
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
        Some(json!({"name": "js-drawn-records", "authenticationType": "API_KEY"})),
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
/// that builds the `put` — one over the item the argument carries, and one whose payload
/// addresses no key at all.
const RESOLVERS: &[(&str, &str)] = &[
    (
        "saveDrawn",
        "import { put } from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return put({ key: { id: ctx.args.id }, item: JSON.parse(ctx.args.item) });\n}\n",
    ),
    (
        "saveUnaddressed",
        "import { put } from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return put({ item: { note: ctx.args.id } });\n}\n",
    ),
];
