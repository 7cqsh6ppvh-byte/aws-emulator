// SPDX-License-Identifier: CC0-1.0

//! What a conditional `DeleteItem` of an `AMAZON_DYNAMODB` data source comes to when the table
//! refuses it because the key holds NOTHING for the condition to hold of.
//!
//! The rule these cases assert, one level above the recorded case (one table keyed by a single
//! attribute, one delete guarded by an equality on a revision attribute):
//!
//! > After the table refuses a single-item write of such a data source on the condition the
//! > request stated, AppSync re-reads the key and compares what it holds with the RESULT the
//! > write asked for; the refusal is absorbed into a normal answer — 200, the field's value, no
//! > `errors` member — exactly when the two agree, and is reported as the refusal that service
//! > worded otherwise. A delete asks for the key to hold no item, so a refused delete of a key
//! > holding none is such an answer whatever condition it stated, and a refused delete of a key
//! > still holding a row is the condition failure it has.
//!
//! The rows span what the rule generalises over: how the key came to be empty (never written, or
//! emptied by a delete of the same resolver), the FORM of the condition that cannot hold of an
//! empty key (an equality on an attribute, a comparison, a function over one, a conjunction),
//! whether the comparison's read was asked to be strongly consistent, and the SHAPE of the key
//! the delete addresses (one attribute, or a partition and a sort key). The legs that must keep
//! reporting the failure — a stored row whose revision is not the one stated, a stored row a
//! function's condition does not hold of — are rows of the same walk, so the absorption cannot
//! be read as swallowing every refusal.
//!
//! Every assertion reads what the TABLES hold through DynamoDB's own API, so an answer that does
//! not follow from the stored rows cannot pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api::LOOPBACK_HOST;
use crate::event_api_data_plane::appsync;
use crate::graphql_api_dynamodb_conditional_and_delta_log::create_table;
use crate::graphql_api_iam_realtime_dynamodb_flow::{create_role, dynamodb, emulator};
use crate::graphql_api_mapping_template_resolvers::{
    install_schema, post_graphql, GraphqlApi, REGION,
};

/// The two tables the suite's data sources address: one keyed by a single attribute, as the
/// recorded case is, and one keyed by a partition AND a sort key, so the comparison is driven
/// over both key shapes.
const DOCS_TABLE: &str = "appsync-absorbed-docs";
const PARTS_TABLE: &str = "appsync-absorbed-parts";

/// The attributes they are keyed by, and the attribute every condition of the suite is written
/// over.
const DOC_KEY: &str = "slug";
const PART_PARTITION_KEY: &str = "pk";
const PART_SORT_KEY: &str = "sk";
const REVISION: &str = "rev";

/// The one sort-key value every row of the composite table is written under.
const ONLY_PART: &str = "only";

/// The body every seeded row carries.
const BODY: &str = "a draft";

/// The data sources the resolvers are bound to, one per table.
const DOCS_SOURCE: &str = "Docs";
const PARTS_SOURCE: &str = "Parts";

/// The class AppSync reports a write the TABLE refused under: the service the call was made to
/// and the class of the exception its client raised.
const CONDITION_REFUSED: &str = "DynamoDB:ConditionalCheckFailedException";

/// The fixed text the sentence of that class opens with, which is the requirement; what follows
/// it names the service and the status, and carries values of the one call it was answered for.
const CONDITION_REFUSED_SENTENCE: &str = "The conditional request failed";

/// The schema every API of this suite is created with: one field per condition form the rows
/// drive, over the two key shapes.
const SCHEMA: &str = "schema { query: Query mutation: Mutation }\n\
     \n\
     type Doc {\n  slug: ID!\n  rev: Int\n  body: String\n}\n\
     \n\
     type Part {\n  pk: ID!\n  sk: ID!\n  rev: Int\n}\n\
     \n\
     type Query {\n  getDoc(slug: ID!): Doc\n}\n\
     \n\
     type Mutation {\n  \
     retire(slug: ID!, rev: Int!): Doc\n  \
     retireAbove(slug: ID!, rev: Int!): Doc\n  \
     retireRevised(slug: ID!): Doc\n  \
     retireBoth(slug: ID!, rev: Int!): Doc\n  \
     retireStrongly(slug: ID!, rev: Int!): Doc\n  \
     retirePart(pk: ID!, sk: ID!, rev: Int!): Part\n}\n";

/// What the table holds for the key a case addressed once that case has been answered.
enum Held<'a> {
    /// The key holds no item at all.
    Nothing,
    /// The row is there, carrying this revision.
    Revision(i64),
    /// The row is there and carries no revision at all, only this body.
    Body(&'a str),
}

/// RULE: a conditional delete the table refused is answered normally exactly when the key it
/// addresses holds no item, and reports the condition failure when it still holds a row.
#[tokio::test]
async fn a_refused_delete_of_a_key_holding_nothing_is_answered_as_the_work_already_done() {
    let suite = setup("absent").await;

    /// One case of the walk: what it exercises, the mutation it drives with its arguments,
    /// whether the answer carries the condition failure, and what the table holds for that key
    /// afterwards.
    struct Case<'a> {
        case: &'a str,
        field: &'a str,
        variables: Value,
        refused: bool,
        held: Held<'a>,
    }

    // The documents the cases are made against: two the suite seeds and empties through the
    // resolver itself, two it seeds and leaves, and keys the tables never held at all.
    for (slug, revision) in [
        ("emptied-equal", 1),
        ("emptied-strongly", 1),
        ("kept-equal", 2),
    ] {
        seed_doc(&suite.router, slug, revision).await;
    }
    // One row carrying NO revision at all, which is the row the condition written as a function
    // over that attribute does not hold of.
    seed_bare_doc(&suite.router, "kept-bare").await;
    seed_part(&suite.router, "kept-part", 2).await;
    // The first delete of each of these keys is the one its condition DOES hold for, so the key
    // is emptied by the resolver itself rather than behind its back.
    for (slug, field) in [
        ("emptied-equal", "retire"),
        ("emptied-strongly", "retireStrongly"),
    ] {
        let emptied = mutated(&suite, "seeding", field, json!({"slug": slug, "rev": 1})).await;
        assert!(
            errors(&emptied).is_empty(),
            "seeding {slug:?}: the delete its condition holds for carries no errors, got {emptied}"
        );
    }

    let cases = vec![
        Case {
            case: "an equality on a revision, against a key the table never held",
            field: "retire",
            variables: json!({"slug": "never-written", "rev": 1}),
            refused: false,
            held: Held::Nothing,
        },
        Case {
            case: "that same delete sent again after it emptied the key",
            field: "retire",
            variables: json!({"slug": "emptied-equal", "rev": 1}),
            refused: false,
            held: Held::Nothing,
        },
        Case {
            case: "a comparison, against a key the table never held",
            field: "retireAbove",
            variables: json!({"slug": "never-written", "rev": 1}),
            refused: false,
            held: Held::Nothing,
        },
        Case {
            case: "a function over the attribute, against a key the table never held",
            field: "retireRevised",
            variables: json!({"slug": "never-written"}),
            refused: false,
            held: Held::Nothing,
        },
        Case {
            case: "a conjunction of both, against a key the table never held",
            field: "retireBoth",
            variables: json!({"slug": "never-written", "rev": 1}),
            refused: false,
            held: Held::Nothing,
        },
        Case {
            case: "a condition whose comparison reads consistently, after it emptied the key",
            field: "retireStrongly",
            variables: json!({"slug": "emptied-strongly", "rev": 1}),
            refused: false,
            held: Held::Nothing,
        },
        Case {
            case: "a composite key the table never held",
            field: "retirePart",
            variables: json!({"pk": "never-written", "sk": ONLY_PART, "rev": 1}),
            refused: false,
            held: Held::Nothing,
        },
        Case {
            case: "a stored row whose revision is not the one the delete states",
            field: "retire",
            variables: json!({"slug": "kept-equal", "rev": 1}),
            refused: true,
            held: Held::Revision(2),
        },
        Case {
            case: "a stored row the function's condition does not hold of",
            field: "retireRevised",
            variables: json!({"slug": "kept-bare"}),
            refused: true,
            held: Held::Body(BODY),
        },
        Case {
            case: "a stored composite row whose revision is not the one stated",
            field: "retirePart",
            variables: json!({"pk": "kept-part", "sk": ONLY_PART, "rev": 1}),
            refused: true,
            held: Held::Revision(2),
        },
    ];
    for case in &cases {
        let what = case.case;
        let body = mutated(&suite, what, case.field, case.variables.clone()).await;
        let reported = errors(&body);
        if case.refused {
            assert_eq!(
                reported.len(),
                1,
                "case {what:?}: expected the refusal the table answered, got {body}"
            );
            assert_eq!(
                reported[0]["errorType"].as_str(),
                Some(CONDITION_REFUSED),
                "case {what:?}: expected the class {CONDITION_REFUSED:?}, got {body}"
            );
            let message = reported[0]["message"].as_str().unwrap_or_default();
            assert!(
                message.starts_with(CONDITION_REFUSED_SENTENCE),
                "case {what:?}: expected the sentence to open with \
                 {CONDITION_REFUSED_SENTENCE:?}, got {message:?}"
            );
        } else {
            assert!(
                body["errors"].is_null(),
                "case {what:?}: expected the work already done to read as a success carrying no \
                 errors member at all, got {body}"
            );
        }
        assert_eq!(
            body["data"][case.field],
            Value::Null,
            "case {what:?}: expected the field to answer null, got {body}"
        );
        assert_held(what, &suite, case.field, &case.variables, &case.held).await;
    }
}

/// RULE (the same one, as an invariance): a delete of a key is IDEMPOTENT once the key is empty,
/// so repeating the refused delete answers the same way however many times it is sent, while a
/// repeat whose stored row still differs keeps reporting the failure.
#[tokio::test]
async fn repeating_a_refused_delete_answers_the_same_way_every_time() {
    let suite = setup("repeated").await;
    seed_doc(&suite.router, "retried", 1).await;
    seed_doc(&suite.router, "guarded", 2).await;
    // How many times each delete is repeated: enough that an answer holding only for the first
    // repeat would be caught, and small enough to stay a quick walk.
    let repeats = 4;
    let first = mutated(
        &suite,
        "the delete its condition holds for",
        "retire",
        json!({"slug": "retried", "rev": 1}),
    )
    .await;
    assert!(
        errors(&first).is_empty(),
        "the delete its condition holds for carries no errors, got {first}"
    );
    assert_eq!(
        first["data"]["retire"]["slug"],
        json!("retried"),
        "the delete its condition holds for answers the row it removed, got {first}"
    );
    for repeat in 1..=repeats {
        let case = format!("repeat {repeat} of the delete of an emptied key");
        let body = mutated(&suite, &case, "retire", json!({"slug": "retried", "rev": 1})).await;
        assert!(
            body["errors"].is_null(),
            "case {case:?}: expected no errors member at all, got {body}"
        );
        assert_eq!(
            body["data"]["retire"],
            Value::Null,
            "case {case:?}: expected the field to answer null, got {body}"
        );
        let case = format!("repeat {repeat} of the delete the stored row differs from");
        let body = mutated(&suite, &case, "retire", json!({"slug": "guarded", "rev": 1})).await;
        let reported = errors(&body);
        assert_eq!(
            reported.len(),
            1,
            "case {case:?}: expected the refusal the table answered, got {body}"
        );
        assert_eq!(
            reported[0]["errorType"].as_str(),
            Some(CONDITION_REFUSED),
            "case {case:?}: expected the class {CONDITION_REFUSED:?}, got {body}"
        );
    }
    assert_held(
        "the row no delete was admitted for",
        &suite,
        "retire",
        &json!({"slug": "guarded"}),
        &Held::Revision(2),
    )
    .await;
    assert_held(
        "the key the first delete emptied",
        &suite,
        "retire",
        &json!({"slug": "retried"}),
        &Held::Nothing,
    )
    .await;
}

/// Assert that the table the field `field` resolves against holds `expected` for the key its
/// arguments address, read through DynamoDB's own reader.
async fn assert_held(case: &str, suite: &Suite, field: &str, variables: &Value, expected: &Held<'_>) {
    let held = stored(&suite.router, field, variables).await;
    match expected {
        Held::Nothing => assert!(
            held.is_null(),
            "case {case:?}: expected the key to hold nothing, got {held}"
        ),
        Held::Revision(revision) => assert_eq!(
            held[REVISION]["N"].as_str(),
            Some(revision.to_string().as_str()),
            "case {case:?}: expected the table to still hold revision {revision}, got {held}"
        ),
        Held::Body(body) => assert_eq!(
            held["body"]["S"].as_str(),
            Some(*body),
            "case {case:?}: expected the table to still hold the body {body:?}, got {held}"
        ),
    }
}

/// Write one document straight into the table, through DynamoDB's own writer, so the row a
/// resolver's delete is weighed against is seeded outside the comparison under test.
async fn seed_doc(router: &MultiServiceRouter, slug: &str, revision: i64) {
    let written = dynamodb(
        router,
        "PutItem",
        json!({
            "TableName": DOCS_TABLE,
            "Item": {
                DOC_KEY: {"S": slug},
                REVISION: {"N": revision.to_string()},
                "body": {"S": BODY},
            },
        }),
    )
    .await;
    assert!(
        written.is_object(),
        "seeding {slug:?}: PutItem must be served, got {written}"
    );
}

/// The same, for a row carrying no revision attribute at all.
async fn seed_bare_doc(router: &MultiServiceRouter, slug: &str) {
    let written = dynamodb(
        router,
        "PutItem",
        json!({
            "TableName": DOCS_TABLE,
            "Item": {DOC_KEY: {"S": slug}, "body": {"S": BODY}},
        }),
    )
    .await;
    assert!(
        written.is_object(),
        "seeding {slug:?}: PutItem must be served, got {written}"
    );
}

/// The same, for one row of the table keyed by a partition and a sort key.
async fn seed_part(router: &MultiServiceRouter, partition: &str, revision: i64) {
    let written = dynamodb(
        router,
        "PutItem",
        json!({
            "TableName": PARTS_TABLE,
            "Item": {
                PART_PARTITION_KEY: {"S": partition},
                PART_SORT_KEY: {"S": ONLY_PART},
                REVISION: {"N": revision.to_string()},
            },
        }),
    )
    .await;
    assert!(
        written.is_object(),
        "seeding {partition:?}: PutItem must be served, got {written}"
    );
}

/// Drive one mutation of `field` and answer the document the endpoint served.
async fn mutated(suite: &Suite, case: &str, field: &str, variables: Value) -> Value {
    let document = match field {
        "retireRevised" => {
            format!("mutation M($slug: ID!) {{ {field}(slug: $slug) {{ slug rev body }} }}")
        }
        "retirePart" => format!(
            "mutation M($pk: ID!, $sk: ID!, $rev: Int!) \
             {{ {field}(pk: $pk, sk: $sk, rev: $rev) {{ pk sk rev }} }}"
        ),
        _ => format!(
            "mutation M($slug: ID!, $rev: Int!) \
             {{ {field}(slug: $slug, rev: $rev) {{ slug rev body }} }}"
        ),
    };
    let (status, body) = post_graphql(
        case,
        &suite.api,
        &json!({"query": document, "variables": variables}),
        &[("x-api-key", suite.api.api_key.as_str())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: a GraphQL request is answered 200, got {status} and {body}"
    );
    body
}

/// The errors one answer reports, which is the empty list for an answer that reports none.
fn errors(body: &Value) -> Vec<Value> {
    body["errors"].as_array().cloned().unwrap_or_default()
}

/// The row the table the field resolves against holds for the key its arguments address, read
/// through DynamoDB's own reader.
async fn stored(router: &MultiServiceRouter, field: &str, variables: &Value) -> Value {
    let (table, key) = if field == "retirePart" {
        (
            PARTS_TABLE,
            json!({
                PART_PARTITION_KEY: {"S": variables["pk"]},
                PART_SORT_KEY: {"S": variables["sk"]},
            }),
        )
    } else {
        (DOCS_TABLE, json!({DOC_KEY: {"S": variables["slug"]}}))
    };
    let read = dynamodb(
        router,
        "GetItem",
        json!({"TableName": table, "Key": key, "ConsistentRead": true}),
    )
    .await;
    read["Item"].clone()
}

/// Everything one case drives: the router the services are mounted on and the API whose socket
/// the cases POST to.
struct Suite {
    router: MultiServiceRouter,
    api: GraphqlApi,
}

/// Mount the services, create the two tables, the role and the API with its data sources and
/// resolvers, and answer what a case drives.
async fn setup(name: &str) -> Suite {
    let router = emulator();
    create_table(&router, DOCS_TABLE, &[(DOC_KEY, "HASH")]).await;
    create_table(
        &router,
        PARTS_TABLE,
        &[(PART_PARTITION_KEY, "HASH"), (PART_SORT_KEY, "RANGE")],
    )
    .await;
    // Every table of the topology, so one role admits the calls of both data sources — the
    // post-failure READ among them, which is AppSync's own rather than the client's.
    let role = create_role(&router, &format!("appsync-absorbed-{name}-role"), "*").await;
    let api = create_api(&router, name, &role).await;
    Suite { router, api }
}

/// Create the API with [`SCHEMA`], an API key, the two data sources and one resolver per field.
async fn create_api(router: &MultiServiceRouter, name: &str, role_arn: &str) -> GraphqlApi {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({
            "name": format!("conditional-delete-{name}"),
            "authenticationType": "API_KEY",
        })),
    )
    .await;
    assert_eq!(status, 200, "CreateGraphqlApi must answer 200, got {created}");
    let api_id = created["graphqlApi"]["apiId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let graphql = crate::graphql_api_endpoint_dns_records::published_authority(
        &created["graphqlApi"],
        "GRAPHQL",
    );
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
    for (source, table) in [(DOCS_SOURCE, DOCS_TABLE), (PARTS_SOURCE, PARTS_TABLE)] {
        let (status, answered) = appsync(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/datasources"),
            Some(json!({
                "name": source,
                "type": "AMAZON_DYNAMODB",
                "serviceRoleArn": role_arn,
                "dynamodbConfig": {"tableName": table, "awsRegion": REGION},
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "CreateDataSource({source}) must answer 200, got {answered}"
        );
    }
    for (field, source, request) in resolvers() {
        let (status, answered) = appsync(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/Mutation/resolvers"),
            Some(json!({
                "fieldName": field,
                "kind": "UNIT",
                "dataSourceName": source,
                "requestMappingTemplate": request,
                "responseMappingTemplate": RESPONSE_TEMPLATE,
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "CreateResolver for Mutation.{field} must answer 200, got {answered}"
        );
    }
    GraphqlApi {
        api_id,
        graphql,
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}

/// The response half every resolver shares, as the recorded resolver writes it: a step whose
/// data source did not answer is re-raised as the error of the field, and every other step
/// answers what the call came to.
const RESPONSE_TEMPLATE: &str = "#if($ctx.error)\n\
     $util.error($ctx.error.message, $ctx.error.type)\n\
     #end\n\
     $util.toJson($ctx.result)";

/// Every resolver the suite's API carries: the field, the data source it resolves against and
/// the request mapping template that defines it.
fn resolvers() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        ("retire", DOCS_SOURCE, RETIRE),
        ("retireAbove", DOCS_SOURCE, RETIRE_ABOVE),
        ("retireRevised", DOCS_SOURCE, RETIRE_REVISED),
        ("retireBoth", DOCS_SOURCE, RETIRE_BOTH),
        ("retireStrongly", DOCS_SOURCE, RETIRE_STRONGLY),
        ("retirePart", PARTS_SOURCE, RETIRE_PART),
    ]
}

/// The delete of the document the caller read, stating the revision that row carried — the
/// recorded resolver's own request object.
const RETIRE: &str = r##"{
  "version": "2018-05-29",
  "operation": "DeleteItem",
  "key": {"slug": $util.dynamodb.toDynamoDBJson($ctx.args.slug)},
  "condition": {
    "expression": "#r = :rev",
    "expressionNames": {"#r": "rev"},
    "expressionValues": {":rev": $util.dynamodb.toDynamoDBJson($ctx.args.rev)}
  }
}"##;

/// The same delete, guarded by a COMPARISON rather than by an equality.
const RETIRE_ABOVE: &str = r##"{
  "version": "2018-05-29",
  "operation": "DeleteItem",
  "key": {"slug": $util.dynamodb.toDynamoDBJson($ctx.args.slug)},
  "condition": {
    "expression": "#r <= :rev",
    "expressionNames": {"#r": "rev"},
    "expressionValues": {":rev": $util.dynamodb.toDynamoDBJson($ctx.args.rev)}
  }
}"##;

/// The same delete, guarded by a FUNCTION over the attribute rather than by a comparison of it.
const RETIRE_REVISED: &str = r##"{
  "version": "2018-05-29",
  "operation": "DeleteItem",
  "key": {"slug": $util.dynamodb.toDynamoDBJson($ctx.args.slug)},
  "condition": {
    "expression": "attribute_exists(#r)",
    "expressionNames": {"#r": "rev"}
  }
}"##;

/// The same delete, guarded by a CONJUNCTION of both.
const RETIRE_BOTH: &str = r##"{
  "version": "2018-05-29",
  "operation": "DeleteItem",
  "key": {"slug": $util.dynamodb.toDynamoDBJson($ctx.args.slug)},
  "condition": {
    "expression": "attribute_exists(#r) AND #r = :rev",
    "expressionNames": {"#r": "rev"},
    "expressionValues": {":rev": $util.dynamodb.toDynamoDBJson($ctx.args.rev)}
  }
}"##;

/// The same delete, asking for the comparison's read to be strongly consistent.
const RETIRE_STRONGLY: &str = r##"{
  "version": "2018-05-29",
  "operation": "DeleteItem",
  "key": {"slug": $util.dynamodb.toDynamoDBJson($ctx.args.slug)},
  "condition": {
    "expression": "#r = :rev",
    "expressionNames": {"#r": "rev"},
    "expressionValues": {":rev": $util.dynamodb.toDynamoDBJson($ctx.args.rev)},
    "consistentRead": true
  }
}"##;

/// The same delete over a key of TWO attributes.
const RETIRE_PART: &str = r##"{
  "version": "2018-05-29",
  "operation": "DeleteItem",
  "key": {
    "pk": $util.dynamodb.toDynamoDBJson($ctx.args.pk),
    "sk": $util.dynamodb.toDynamoDBJson($ctx.args.sk)
  },
  "condition": {
    "expression": "#r = :rev",
    "expressionNames": {"#r": "rev"},
    "expressionValues": {":rev": $util.dynamodb.toDynamoDBJson($ctx.args.rev)}
  }
}"##;
