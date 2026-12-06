// SPDX-License-Identifier: CC0-1.0

//! What the `operations` an APPSYNC_JS update states DO to the stored item, driven end to end
//! over the socket an `AWS_IAM` GraphQL API publishes and read back through DynamoDB's own API.
//!
//! The rule these cases assert, one level above any single recorded resolver:
//!
//! > Each value `operations.*` builds is a CHANGE stated over what the table already holds, and
//! > the update clause it becomes performs that change on the stored attribute: an increment and
//! > a decrement are arithmetic on the attribute itself, so an item carrying no such attribute
//! > has nothing for them to count from and the call is refused with the table's own error,
//! > leaving the item untouched; the `updateListItem` elements of the list assigned to an
//! > attribute each write ONE position of the stored list, replacing the element standing there
//! > and appending past its end, and are refused where the attribute holds no list; and `add`
//! > ASSIGNS its operand to the attribute, so the stored value is replaced whole rather than
//! > summed into. A refusal the table answered is reported with that service's own sentence
//! > inside the envelope naming the relayed call — the service, the status and that answer's own
//! > request id.
//!
//! The rows span what the rule generalises over: the OPERATION (increment, decrement,
//! updateListItem, add), whether the stored item carries the attribute at all, the TYPE standing
//! there (a number, a string, a list, a map), the POSITION a list change writes (inside the list
//! and past its end), and the TYPE of the operand (a number, text, a map). Every item is seeded
//! and read back through Amazon DynamoDB's own API, so a change that did not reach the table
//! cannot pass.
//!
//! Beside them, the two refusals the REQUEST OBJECT of such a call is held to: an expression
//! block stated without the expression it holds over, and a batch naming no table.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api::LOOPBACK_HOST;
use crate::event_api_data_plane::appsync;
use crate::graphql_api_iam_realtime_dynamodb_flow::{
    create_role, create_table, dynamodb, emulator, signed_graphql, sigv4_material, GRAPHQL_PATH,
    KEY_ATTRIBUTE, REGION, TABLE,
};
use crate::graphql_api_mapping_template_resolvers::{install_schema, try_post_answer};

/// The name of the `AMAZON_DYNAMODB` data source every resolver of this suite is bound to.
const DATA_SOURCE: &str = "Stock";

/// The `runtime` the resolvers of this suite are defined under. Source: `AppSyncRuntime`'s own
/// values (`smithy_query(query="shape",shape="AppSyncRuntime,RuntimeName")`).
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// The schema the API is created with: one type carrying an attribute per kind an update changes,
/// and one mutation per operation the rows drive.
const SCHEMA: &str = "type Badge {\n  tier: String\n}\n\
                      \n\
                      type Crate {\n  \
                      id: ID!\n  hits: Int\n  stock: Int\n  label: String\n  \
                      stops: [String]\n  carrier: String\n  score: Int\n  badge: Badge\n}\n\
                      \n\
                      type Query {\n  \
                      probe(operation: String!, block: String, names: Boolean, \n  \
                      tables: Boolean): String\n}\n\
                      \n\
                      type Mutation {\n  \
                      bump(id: ID!, by: Int!): Crate\n  \
                      lower(id: ID!, by: Int!): Crate\n  \
                      setStop(id: ID!, stop: String!, at: Int!): Crate\n  \
                      award(id: ID!, score: Int!, tier: String!): Crate\n}\n";

/// The response handler every resolver of this suite shares: a step whose call the data source
/// refused reports that refusal as the field's error, and every other step resolves to what the
/// call answered.
const RESPONSE_HANDLER: &str = "export function response(ctx) {\n  \
                                if (ctx.error) {\n    \
                                util.error(ctx.error.message, ctx.error.type);\n  }\n  \
                                return ctx.result;\n}\n";

/// The trailer a message relayed from the called service ends in, up to the id itself: the
/// service that answered and the status it answered with ([`::service_common::relayed_refusal`]).
const RELAYED_TRAILER: &str = " (Service: DynamoDb, Status Code: 400, Request ID: ";

/// The clause that trailer is followed by, which counts the attempts the relayed call took.
const RELAYED_ATTEMPTS: &str = " (SDK Attempt Count: 1)";

/// RULE: every `operations` value an update states performs its change on what the table holds —
/// counted up or down from the stored number, written at the position of the stored list it
/// names, or assigned whole.
#[tokio::test]
async fn each_update_operation_changes_the_stored_item_as_it_states() {
    let router = emulator();
    let table_arn = create_table(&router).await;
    let role = create_role(&router, "appsync-update-operations-role", &table_arn).await;
    let graphql = create_api(&router, &role).await;
    // Every item the rows change, as the table holds it before any of them runs.
    seed(
        &router,
        "counted",
        json!({"hits": {"N": "5"}, "stock": {"N": "38"}, "label": {"S": "pallet"}}),
    )
    .await;
    seed(
        &router,
        "routed",
        json!({
            "stops": {"L": [{"S": "depot"}, {"S": "quarry"}, {"S": "end"}]},
            "carrier": {"S": "northline"},
        }),
    )
    .await;
    seed(
        &router,
        "awarded",
        json!({"score": {"N": "5"}, "badge": {"M": {"tier": {"S": "bronze"}}}}),
    )
    .await;
    seed(&router, "bare", json!({"label": {"S": "empty"}})).await;

    /// One row: the document a client POSTs and the `data` the endpoint must answer it with.
    struct Row {
        case: &'static str,
        document: &'static str,
        variables: Value,
        data: Value,
    }
    // The rows run in order, each changing what the ones before it left: that is what makes a
    // later answer the earlier change's own rather than a value the endpoint invented.
    let rows = vec![
        Row {
            case: "an increment of a stored number counts up from it",
            document: "mutation Bump($id: ID!, $by: Int!) { bump(id: $id, by: $by) \
                       { id hits label } }",
            variables: json!({"id": "counted", "by": 4}),
            data: json!({"bump": {"id": "counted", "hits": 9, "label": "pallet"}}),
        },
        Row {
            case: "an increment again counts up from the value the item now holds",
            document: "mutation Bump($id: ID!, $by: Int!) { bump(id: $id, by: $by) { id hits } }",
            variables: json!({"id": "counted", "by": 1}),
            data: json!({"bump": {"id": "counted", "hits": 10}}),
        },
        Row {
            case: "a decrement of a stored number counts down from it",
            document: "mutation Lower($id: ID!, $by: Int!) { lower(id: $id, by: $by) \
                       { id stock } }",
            variables: json!({"id": "counted", "by": 4}),
            data: json!({"lower": {"id": "counted", "stock": 34}}),
        },
        Row {
            case: "a list change inside the stored list replaces the element standing there",
            document: "mutation Stop($id: ID!, $stop: String!, $at: Int!) \
                       { setStop(id: $id, stop: $stop, at: $at) { id stops carrier } }",
            variables: json!({"id": "routed", "stop": "yard", "at": 1}),
            data: json!({"setStop": {
                "id": "routed",
                "stops": ["depot", "yard", "end"],
                "carrier": "northline",
            }}),
        },
        Row {
            case: "a list change past the end of the stored list appends",
            document: "mutation Stop($id: ID!, $stop: String!, $at: Int!) \
                       { setStop(id: $id, stop: $stop, at: $at) { id stops } }",
            variables: json!({"id": "routed", "stop": "ridge", "at": 9}),
            data: json!({"setStop": {"id": "routed", "stops": ["depot", "yard", "end", "ridge"]}}),
        },
        Row {
            case: "an add assigns its operand, so the stored number is replaced rather than \
                   summed and the stored map swapped whole",
            document: "mutation Award($id: ID!, $score: Int!, $tier: String!) \
                       { award(id: $id, score: $score, tier: $tier) { id score badge { tier } } }",
            variables: json!({"id": "awarded", "score": 2, "tier": "silver"}),
            data: json!({"award": {"id": "awarded", "score": 2, "badge": {"tier": "silver"}}}),
        },
        Row {
            case: "the same add again leaves the same value, because it assigns rather than \
                   accumulates",
            document: "mutation Award($id: ID!, $score: Int!, $tier: String!) \
                       { award(id: $id, score: $score, tier: $tier) { id score badge { tier } } }",
            variables: json!({"id": "awarded", "score": 2, "tier": "silver"}),
            data: json!({"award": {"id": "awarded", "score": 2, "badge": {"tier": "silver"}}}),
        },
        Row {
            case: "an add onto an item carrying neither attribute creates both",
            document: "mutation Award($id: ID!, $score: Int!, $tier: String!) \
                       { award(id: $id, score: $score, tier: $tier) { id score badge { tier } \
                       label } }",
            variables: json!({"id": "bare", "score": 7, "tier": "gold"}),
            data: json!({"award": {
                "id": "bare",
                "score": 7,
                "badge": {"tier": "gold"},
                "label": "empty",
            }}),
        },
    ];
    for row in &rows {
        let case = row.case;
        let answered = signed_graphql(
            case,
            &graphql,
            &json!({"query": row.document, "variables": row.variables}),
        )
        .await;
        assert_eq!(
            answered.get("data"),
            Some(&row.data),
            "case {case:?}: expected the endpoint to answer {}, got {answered}",
            row.data
        );
    }

    // What the TABLE holds after the rows, through DynamoDB's own reader: every change the
    // fields reported is one that reached the item.
    for (case, id, expected) in [
        (
            "the counted item",
            "counted",
            json!({
                "id": {"S": "counted"},
                "hits": {"N": "10"},
                "stock": {"N": "34"},
                "label": {"S": "pallet"},
            }),
        ),
        (
            "the routed item",
            "routed",
            json!({
                "id": {"S": "routed"},
                "stops": {"L": [{"S": "depot"}, {"S": "yard"}, {"S": "end"}, {"S": "ridge"}]},
                "carrier": {"S": "northline"},
            }),
        ),
        (
            "the awarded item",
            "awarded",
            json!({
                "id": {"S": "awarded"},
                "score": {"N": "2"},
                "badge": {"M": {"tier": {"S": "silver"}}},
            }),
        ),
        (
            "the item neither attribute stood on",
            "bare",
            json!({
                "id": {"S": "bare"},
                "label": {"S": "empty"},
                "score": {"N": "7"},
                "badge": {"M": {"tier": {"S": "gold"}}},
            }),
        ),
    ] {
        let held = held(&router, id).await;
        assert_eq!(
            held.pointer("/Item"),
            Some(&expected),
            "case {case:?}: expected the table to hold {expected}, got {held}"
        );
    }
}

/// RULE: an operation stated over an attribute the stored item cannot carry it on — arithmetic on
/// an attribute that is not there, a position of a list where the attribute holds text — is
/// refused by the TABLE, so the field carries one error of that service's class and the item is
/// left exactly as it stood.
#[tokio::test]
async fn an_operation_the_stored_item_cannot_carry_is_refused_and_changes_nothing() {
    let router = emulator();
    let table_arn = create_table(&router).await;
    let role = create_role(&router, "appsync-update-refusals-role", &table_arn).await;
    let graphql = create_api(&router, &role).await;
    // An item carrying NONE of the attributes the rows count, and one whose `stops` holds text
    // rather than a list.
    let blank = json!({"id": {"S": "blank"}, "label": {"S": "kept"}});
    let texted = json!({"id": {"S": "texted"}, "stops": {"S": "depot"}});
    seed(&router, "blank", json!({"label": {"S": "kept"}})).await;
    seed(&router, "texted", json!({"stops": {"S": "depot"}})).await;

    // (case, the document, its variables, the field it resolves, the item as it must stand after)
    let rows: &[(&str, &str, Value, &str, &Value)] = &[
        (
            "an increment of an attribute the item does not carry",
            "mutation Bump($id: ID!, $by: Int!) { bump(id: $id, by: $by) { id hits label } }",
            json!({"id": "blank", "by": 4}),
            "bump",
            &blank,
        ),
        (
            "an increment of one, which is no smaller a change",
            "mutation Bump($id: ID!, $by: Int!) { bump(id: $id, by: $by) { id hits } }",
            json!({"id": "blank", "by": 1}),
            "bump",
            &blank,
        ),
        (
            "a decrement of an attribute the item does not carry",
            "mutation Lower($id: ID!, $by: Int!) { lower(id: $id, by: $by) { id stock } }",
            json!({"id": "blank", "by": 3}),
            "lower",
            &blank,
        ),
        (
            "a list position written onto an attribute holding text",
            "mutation Stop($id: ID!, $stop: String!, $at: Int!) \
             { setStop(id: $id, stop: $stop, at: $at) { id stops } }",
            json!({"id": "texted", "stop": "rest", "at": 1}),
            "setStop",
            &texted,
        ),
        (
            "a list position past the end of an attribute holding text",
            "mutation Stop($id: ID!, $stop: String!, $at: Int!) \
             { setStop(id: $id, stop: $stop, at: $at) { id stops } }",
            json!({"id": "texted", "stop": "rest", "at": 6}),
            "setStop",
            &texted,
        ),
    ];
    for (case, document, variables, field, expected) in rows {
        let refused = answered(
            case,
            &graphql,
            &json!({"query": document, "variables": variables}),
        )
        .await;
        assert_eq!(
            refused.pointer(&format!("/data/{field}")),
            Some(&Value::Null),
            "case {case:?}: a field whose call the table refused resolves to null, got {refused}"
        );
        let errors = refused
            .get("errors")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            errors.len(),
            1,
            "case {case:?}: expected exactly one error, got {refused}"
        );
        assert_eq!(
            errors[0].get("errorType"),
            Some(&json!("DynamoDB:DynamoDbException")),
            "case {case:?}: the error must name the class the table's answer belongs to, got \
             {refused}"
        );
        // The sentence is the called service's own, inside the envelope naming the relayed call:
        // the service, the status, and the id of the very answer it came from — which that
        // service spells as one unbroken token rather than as a UUID.
        let message = errors[0]
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let (sentence, trailer) = message
            .split_once(RELAYED_TRAILER)
            .unwrap_or_else(|| panic!("case {case:?}: expected the relayed trailer in {message:?}"));
        assert!(
            !sentence.is_empty(),
            "case {case:?}: the message must open with the sentence the table answered, got \
             {message:?}"
        );
        let request_id = trailer
            .strip_suffix(&format!("){RELAYED_ATTEMPTS}"))
            .unwrap_or_else(|| panic!("case {case:?}: expected the trailer to end {message:?}"));
        assert!(
            ::service_common::unbroken_request_id::is_unbroken_request_id(request_id),
            "case {case:?}: the relayed id must have the form the called service spells its \
             request ids in, got {request_id:?}"
        );
        // And the item stands exactly as it did: a refused update changed nothing.
        let id = expected
            .pointer(&format!("/{KEY_ATTRIBUTE}/S"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let held = held(&router, id).await;
        assert_eq!(
            held.pointer("/Item"),
            Some(*expected),
            "case {case:?}: the refused update must leave the item as it stood, got {held}"
        );
    }
}

/// RULE: a request object whose EXPRESSION BLOCK is stated without the expression it holds over
/// is refused before any call, naming the block that is incomplete; a BATCH naming no table is
/// refused naming the operation that needed one. Both are faults of the resolver's own
/// definition, so both carry the class AppSync words those with.
#[tokio::test]
async fn a_request_object_no_call_can_be_made_from_is_refused_as_appsync_words_it() {
    let router = emulator();
    let table_arn = create_table(&router).await;
    let role = create_role(&router, "appsync-update-request-role", &table_arn).await;
    let graphql = create_api(&router, &role).await;
    seed(&router, "probed", json!({"label": {"S": "kept"}})).await;

    // The rows span the BLOCK (a projection on a read, a condition on a write, a filter on a
    // selection, the key condition of a query), the FORM the incomplete block takes (empty, and
    // carrying names but no expression), and the batch that names no table at all.
    let rows: &[(&str, Value, &str)] = &[
        (
            "a projection block with no expression",
            json!({"operation": "GetItem", "block": "projection"}),
            "Expression block '$[projection]' requires an expression",
        ),
        (
            "a projection block carrying names but no expression",
            json!({"operation": "GetItem", "block": "projection", "names": true}),
            "Expression block '$[projection]' requires an expression",
        ),
        (
            "a condition block with no expression",
            json!({"operation": "PutItem", "block": "condition"}),
            "Expression block '$[condition]' requires an expression",
        ),
        (
            "a filter block with no expression",
            json!({"operation": "Scan", "block": "filter"}),
            "Expression block '$[filter]' requires an expression",
        ),
        (
            "a key-condition block with no expression",
            json!({"operation": "Query", "block": "query"}),
            "Expression block '$[query]' requires an expression",
        ),
        (
            "a read batch whose tables member names no table",
            json!({"operation": "BatchGetItem", "tables": true}),
            "BatchGetItem requires at least one DynamoDB table to be provided.",
        ),
        (
            "a read batch stating no tables member at all",
            json!({"operation": "BatchGetItem"}),
            "BatchGetItem requires DynamoDB tables to be provided.",
        ),
    ];
    let document = "query Probe($operation: String!, $block: String, $names: Boolean, \
                    $tables: Boolean) \
                    { probe(operation: $operation, block: $block, names: $names, \
                    tables: $tables) }";
    for (case, variables, expected) in rows {
        let refused = answered(
            case,
            &graphql,
            &json!({"query": document, "variables": variables}),
        )
        .await;
        assert_eq!(
            refused.pointer("/data/probe"),
            Some(&Value::Null),
            "case {case:?}: a field whose request object was refused resolves to null, got \
             {refused}"
        );
        let error = refused.pointer("/errors/0").cloned().unwrap_or(Value::Null);
        assert_eq!(
            (error.get("errorType"), error.get("message")),
            (Some(&json!("Code")), Some(&json!(expected))),
            "case {case:?}: expected the refusal AppSync words, got {refused}"
        );
    }

    // And the write among them wrote nothing: a request object no call was made from reached no
    // table.
    let held = held(&router, "probed").await;
    assert_eq!(
        held.pointer("/Item"),
        Some(&json!({"id": {"S": "probed"}, "label": {"S": "kept"}})),
        "case the item a refused write addressed: got {held}"
    );
}

/// Write one item into the table through DynamoDB's own API, under `id` and with `values` beside
/// it — the state the rows change, seeded by the service that OWNS it.
async fn seed(router: &MultiServiceRouter, id: &str, values: Value) {
    let mut item = values;
    item[KEY_ATTRIBUTE] = json!({"S": id});
    dynamodb(router, "PutItem", json!({"TableName": TABLE, "Item": item})).await;
}

/// What the table holds at `id`, read back through that same API.
async fn held(router: &MultiServiceRouter, id: &str) -> Value {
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

/// POST one signed GraphQL document to the address the API published and answer the document it
/// was served, whether or not the fields it selected resolved — which is what a case asserting a
/// field's ERROR reads ([`signed_graphql`] asserts there is none).
async fn answered(case: &str, graphql: &str, document: &Value) -> Value {
    let (status, _, served) = try_post_answer(
        case,
        graphql,
        GRAPHQL_PATH,
        "POST",
        document,
        &[("authorization", &sigv4_material())],
    )
    .await
    .unwrap_or_else(|| panic!("case {case:?}: the published GraphQL endpoint must answer"));
    assert_eq!(
        status, 200,
        "case {case:?}: a field that did not resolve is still answered 200, got {status} and \
         {served}"
    );
    served
}

/// Create the `AWS_IAM` API with [`SCHEMA`], the `AMAZON_DYNAMODB` data source reached under
/// `role_arn`, and one resolver per field, and answer the address its `GRAPHQL` endpoint
/// publishes.
async fn create_api(router: &MultiServiceRouter, role_arn: &str) -> String {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({"name": "update-operations", "authenticationType": "AWS_IAM"})),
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
    graphql
}

/// Every resolver of this suite: the type and the field it is defined on, and the request handler
/// it is defined by — each stating its change through the `operations` the DynamoDB helper module
/// publishes, except the last, which returns the request OBJECT its arguments describe so a case
/// can drive a request object no call can be made from.
const RESOLVERS: &[(&str, &str, &str)] = &[
    (
        "Mutation",
        "bump",
        "import { operations, update } from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return update({\n    \
         key: {id: ctx.args.id},\n    \
         update: {hits: operations.increment(ctx.args.by)},\n  \
         });\n}\n",
    ),
    (
        "Mutation",
        "lower",
        "import { operations, update } from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return update({\n    \
         key: {id: ctx.args.id},\n    \
         update: {stock: operations.decrement(ctx.args.by)},\n  \
         });\n}\n",
    ),
    (
        "Mutation",
        "setStop",
        "import { operations, update } from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return update({\n    \
         key: {id: ctx.args.id},\n    \
         update: {stops: [operations.updateListItem(ctx.args.stop, ctx.args.at)]},\n  \
         });\n}\n",
    ),
    (
        "Mutation",
        "award",
        "import { operations, update } from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return update({\n    \
         key: {id: ctx.args.id},\n    \
         update: {\n      \
         score: operations.add(ctx.args.score),\n      \
         badge: operations.add({tier: ctx.args.tier}),\n    \
         },\n  \
         });\n}\n",
    ),
    (
        "Query",
        "probe",
        "export function request(ctx) {\n  \
         const built = {operation: ctx.args.operation};\n  \
         if (ctx.args.operation === 'GetItem' || ctx.args.operation === 'PutItem') {\n    \
         built.key = {id: {S: 'probed'}};\n  }\n  \
         if (ctx.args.operation === 'PutItem') {\n    \
         built.attributeValues = {label: {S: 'written'}};\n  }\n  \
         if (ctx.args.tables) {\n    \
         built.tables = {};\n  }\n  \
         if (ctx.args.block) {\n    \
         built[ctx.args.block] = ctx.args.names ? {expressionNames: {'#n': 'label'}} : {};\n  }\n  \
         return built;\n}\n",
    ),
];
