// SPDX-License-Identifier: CC0-1.0

//! What a client reads when a call of an `AMAZON_DYNAMODB` data source is REFUSED and the step's
//! response half never names `$ctx.error`, driven over the API's own published `GRAPHQL` endpoint.
//!
//! The rule these rows assert, one level above the recorded cases (a `Query` carrying a
//! pagination token AppSync never minted, and a `PutItem` whose `attribute_not_exists` condition
//! could not hold on a key that is already taken):
//!
//! > A refusal a call of such a data source came to — one this endpoint makes about an ARGUMENT
//! > of the request object it cannot read, before the table is touched, and one the TABLE itself
//! > answered — is reported inside a `200` answer as EXACTLY ONE error of the field's own path,
//! > carrying the class the refusal is of and the sentence it was worded with, with the field
//! > resolving to NOTHING. A response half that never names `$ctx.error` decides nothing about
//! > such a refusal, so whatever value it rendered over the result the call did not produce is
//! > not the field's answer; and the refused call leaves the table exactly as it was.
//!
//! The rows span what the rule generalises over: WHERE the refusal came from (an argument this
//! endpoint reads, and the condition the table weighed); the call it was made for (`Query`,
//! `Scan`, `PutItem`, `DeleteItem`); the FORM a response half that never names the error takes
//! (one rendering members off `$ctx.result`, one rendering the whole result, and one rendering a
//! value of its own that mentions neither); and the forms a value that is no continuation of this
//! endpoint takes (text a client composed, and three base64url payloads it could have built).
//! Beside each refusal stands the call that is SERVED — the selection without a
//! token, the put of a free key, the identical put of the row the key already holds, the delete
//! whose condition the stored row meets — so a refusal of the whole field cannot pass for one of
//! the argument or the condition.
//!
//! Nothing is asserted off this service's own store: every row a case claims was left alone, or
//! written, is read back both through Amazon DynamoDB's own reader and through the API's own
//! reader field, so a write that was really made cannot pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api::LOOPBACK_HOST;
use crate::event_api_data_plane::appsync;
use crate::graphql_api_dynamodb_conditional_and_delta_log::create_table;
use crate::graphql_api_iam_realtime_dynamodb_flow::{create_role, dynamodb, emulator};
use crate::graphql_api_mapping_template_resolvers::{
    install_schema, post_graphql, GraphqlApi, REGION,
};

/// The two tables the data sources of this suite address: the one the selections read, keyed by a
/// partition AND a sort key, and the one the conditional writes claim a key of.
const ROWS_TABLE: &str = "appsync-unnamed-rows";
const SEATS_TABLE: &str = "appsync-unnamed-seats";

/// The attributes each of them is keyed by.
const PARTITION_KEY: &str = "pk";
const SORT_KEY: &str = "sk";
const SEAT_KEY: &str = "id";

/// The data sources the resolvers are bound to, one per table.
const ROWS_SOURCE: &str = "Rows";
const SEATS_SOURCE: &str = "Seats";

/// The partition every selection reads, and a second one holding a row of its own: a page of the
/// one must never carry the row of the other.
const OWNER: &str = "ada";
const OTHER_OWNER: &str = "grace";

/// The sort keys the rows table is seeded with, written in an order that is not their sort-key
/// order.
const SEEDED_ROWS: [&str; 3] = ["row-0002", "row-0001", "row-0003"];

/// The seats the seats table is seeded with, which is what the `Scan` of that table reads.
const SEEDED_SEATS: [(&str, &str); 2] = [("seat-1", "ada"), ("seat-2", "grace")];

/// The class AppSync reports an ARGUMENT of a request it cannot read under, and the one fixed
/// sentence it states for a pagination token that is no continuation it issued. The service's own
/// copies are `service::graphql_api::dynamodb`'s `ILLEGAL_ARGUMENT_ERROR_TYPE` and
/// `state::INVALID_PAGINATION_TOKEN_MESSAGE`.
const ILLEGAL_ARGUMENT: &str = "IllegalArgument";
const INVALID_TOKEN_SENTENCE: &str = "Invalid pagination token given.";

/// The class AppSync reports a write the TABLE refused under — the service the call was made to
/// and the class of the exception its client raised — and the fixed sentence that service words a
/// condition that did not hold with.
const CONDITION_REFUSED: &str = "DynamoDB:ConditionalCheckFailedException";
const CONDITION_REFUSED_SENTENCE: &str = "The conditional request failed";

/// The envelope the SDK layer that relayed the call states around a failed one: the clause it
/// opens with, the service and the status that service answered, and the clause that counts the
/// attempts. The request id inside it is the relayed call's own, which is a per-run value and no
/// part of the sentence.
const RELAYED_OPENING: &str = " (Service: ";
const RELAYED_CALL: &str = "DynamoDb, Status Code: 400, Request ID: ";
const RELAYED_ATTEMPTS: &str = " (SDK Attempt Count: ";

/// The schema every API of this suite is created with: one type per table, a page type per
/// selection, and the fields the resolvers are attached to.
const SCHEMA: &str = "schema { query: Query mutation: Mutation }\n\
     \n\
     type Row {\n  pk: String!\n  sk: String!\n}\n\
     \n\
     type Seat {\n  id: ID!\n  holder: String\n}\n\
     \n\
     type RowPage {\n  items: [Row]\n  nextToken: String\n}\n\
     \n\
     type SeatPage {\n  items: [Seat]\n  nextToken: String\n  scannedCount: Int\n}\n\
     \n\
     type Query {\n  \
     listRows(pk: String!, limit: Int, nextToken: String): RowPage\n  \
     scanSeats(limit: Int, nextToken: String): SeatPage\n  \
     getSeat(id: ID!): Seat\n}\n\
     \n\
     type Mutation {\n  \
     reserve(id: ID!, holder: String!): Seat\n  \
     release(id: ID!, holder: String!): Seat\n}\n";

/// RULE: a selection resuming from a value this endpoint never minted as a continuation is
/// refused as an illegal ARGUMENT of the field — one error of the field's path, the fixed
/// sentence, nothing of the value carried and nothing under the field — although the response
/// half renders an object of its members and never names the error.
#[tokio::test]
async fn a_selection_resuming_from_a_token_never_minted_is_refused_as_an_argument() {
    use base64::Engine as _;

    let suite = setup("tokens").await;
    let encode =
        |payload: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload.as_bytes());
    // The forms a value that is no continuation of this endpoint takes: text a client composed,
    // a payload that decodes to no document, one that decodes to a document that is no key, and
    // one that decodes to the very key a page of this table would have stopped at — which
    // continues a selection only where this endpoint minted it.
    let carried: Vec<(&str, String)> = vec![
        ("text of no payload at all", "not-a-real-token".to_string()),
        ("a payload that decodes to no document", encode("{not json")),
        (
            "a payload that decodes to a document that is no key",
            encode("[1, 2]"),
        ),
        (
            "a payload that renders a key of the table",
            encode(
                &json!({PARTITION_KEY: {"S": OWNER}, SORT_KEY: {"S": SEEDED_ROWS[1]}}).to_string(),
            ),
        ),
    ];

    for selection in selections() {
        // The same selection WITHOUT a token is served first, so what a refusal turns on is the
        // value that was carried and not the field.
        let case = format!("{} served with no token", selection.case);
        let served = posted(&suite, &case, selection.document, selection.variables(None)).await;
        assert_eq!(
            (errors(&served).len(), read_page(&selection, &served)),
            (0, selection.page.clone()),
            "case {case:?}: the selection must answer the page the table holds, got {served}"
        );

        for (form, token) in &carried {
            let case = format!("{} carrying {form}", selection.case);
            let answered = posted(
                &suite,
                &case,
                selection.document,
                selection.variables(Some(token)),
            )
            .await;
            let reported = errors(&answered);
            assert_eq!(
                (
                    answered.pointer(&format!("/data/{}", selection.field)),
                    reported.len(),
                    reported.first().and_then(|error| error["errorType"].as_str()),
                    reported.first().and_then(|error| error["message"].as_str()),
                    reported.first().map(|error| error["path"].clone()),
                ),
                (
                    Some(&Value::Null),
                    1,
                    Some(ILLEGAL_ARGUMENT),
                    Some(INVALID_TOKEN_SENTENCE),
                    Some(json!([selection.field])),
                ),
                "case {case:?}: expected one illegal-argument error of the field and nothing \
                 under it, got {answered}"
            );
            let stated = reported
                .first()
                .and_then(|error| error["message"].as_str())
                .unwrap_or_default()
                .to_string();
            assert!(
                !stated.contains(token.as_str()),
                "case {case:?}: the refusal must carry nothing of the value, got {stated:?}"
            );
        }

        // And the selection with no token still answers the page it would otherwise have been
        // resumed to: what was refused was the value, not the field.
        let case = format!("{} served again with no token", selection.case);
        let again = posted(&suite, &case, selection.document, selection.variables(None)).await;
        assert_eq!(
            (errors(&again).len(), read_page(&selection, &again)),
            (0, selection.page.clone()),
            "case {case:?}: the selection must still answer its page after a refused token, got \
             {again}"
        );
    }
}

/// RULE: a single-item write the table refused on the condition it stated is reported as the
/// class and the sentence that service answered — one error of the field's path, nothing under
/// the field, and the stored row left as it was — although no response half of these resolvers
/// ever names the error; and the writes the condition does admit are answered by that same
/// response half.
#[tokio::test]
async fn a_conditional_write_the_table_refused_is_reported_as_the_class_it_answered() {
    let suite = setup("conditions").await;

    for write in writes() {
        let what = write.case;
        let document = format!(
            "mutation M($id: ID!, $holder: String!) {{ {}(id: $id, holder: $holder) \
             {{ id holder }} }}",
            write.field
        );
        let body = posted(&suite, what, &document, write.variables.clone()).await;
        let reported = errors(&body);
        let resolved = body.pointer(&format!("/data/{}", write.field));
        if write.refused {
            assert_eq!(
                (
                    resolved,
                    reported.len(),
                    reported.first().and_then(|error| error["errorType"].as_str()),
                    reported.first().map(|error| error["path"].clone()),
                ),
                (
                    Some(&Value::Null),
                    1,
                    Some(CONDITION_REFUSED),
                    Some(json!([write.field])),
                ),
                "case {what:?}: expected the refusal the table answered and nothing under the \
                 field, got {body}"
            );
            // The sentence is the one that service words this class with; what follows it is the
            // envelope of the relayed call, whose request id is that call's own.
            let message = reported
                .first()
                .and_then(|error| error["message"].as_str())
                .unwrap_or_default();
            let (sentence, envelope) = message
                .split_once(RELAYED_OPENING)
                .unwrap_or((message, ""));
            assert_eq!(
                sentence, CONDITION_REFUSED_SENTENCE,
                "case {what:?}: expected the sentence that service words the class with, got \
                 {message:?}"
            );
            assert!(
                envelope.starts_with(RELAYED_CALL) && envelope.contains(RELAYED_ATTEMPTS),
                "case {what:?}: expected the relayed call's own envelope, got {message:?}"
            );
        } else {
            assert_eq!(
                (reported.len(), resolved),
                (0, Some(&write.answered)),
                "case {what:?}: expected the response half to answer the write, got {body}"
            );
        }

        // What the table holds for the key now, through DynamoDB's own reader — where the row the
        // refusal left behind really is — and through the API's own reader field.
        let id = write.variables["id"].as_str().unwrap_or_default().to_string();
        let held = stored(&suite.router, &id).await;
        match write.held {
            Some(holder) => assert_eq!(
                held["holder"]["S"].as_str(),
                Some(holder),
                "case {what:?}: expected the table to hold {holder:?} for {id:?}, got {held}"
            ),
            None => assert!(
                held.is_null(),
                "case {what:?}: expected the key {id:?} to hold nothing, got {held}"
            ),
        }
        let read = posted(
            &suite,
            what,
            "query G($id: ID!) { getSeat(id: $id) { id holder } }",
            json!({"id": id}),
        )
        .await;
        let expected = match write.held {
            Some(holder) => json!({"id": id, "holder": holder}),
            None => Value::Null,
        };
        assert_eq!(
            read.pointer("/data/getSeat"),
            Some(&expected),
            "case {what:?}: expected the API's reader to answer the row the table holds, got \
             {read}"
        );
    }
}

/// One selection of this suite: what it is called in a case name, the field it drives, the
/// document a client POSTs for it, the partition it reads where it reads one, the member its rows
/// are identified by, and the identifiers the page it answers with no token carries.
struct Selection {
    case: &'static str,
    field: &'static str,
    document: &'static str,
    partition: Option<&'static str>,
    key_member: &'static str,
    page: Vec<String>,
}

impl Selection {
    /// The variables one request of this selection carries: the page size every case is cut at,
    /// the partition where the field takes one, and the continuation where a case carries one.
    fn variables(&self, token: Option<&str>) -> Value {
        let mut variables = json!({"limit": 2});
        if let Some(partition) = self.partition {
            variables["pk"] = json!(partition);
        }
        if let Some(token) = token {
            variables["token"] = json!(token);
        }
        variables
    }
}

/// The two selections the token cases are driven over: the `Query` of one partition, whose
/// response half renders the MEMBERS it reads off the result, and the `Scan` of a whole table,
/// whose response half renders the WHOLE result. Neither names `$ctx.error`.
fn selections() -> Vec<Selection> {
    let mut rows: Vec<String> = SEEDED_ROWS.iter().map(|sk| sk.to_string()).collect();
    rows.sort();
    rows.truncate(2);
    vec![
        Selection {
            case: "a Query of one partition",
            field: "listRows",
            document: "query L($pk: String!, $limit: Int, $token: String) \
                 { listRows(pk: $pk, limit: $limit, nextToken: $token) \
                 { items { pk sk } nextToken } }",
            partition: Some(OWNER),
            key_member: SORT_KEY,
            page: rows,
        },
        Selection {
            case: "a Scan of a whole table",
            field: "scanSeats",
            document: "query S($limit: Int, $token: String) \
                 { scanSeats(limit: $limit, nextToken: $token) { items { id holder } nextToken } }",
            partition: None,
            key_member: SEAT_KEY,
            page: SEEDED_SEATS.iter().map(|(id, _)| id.to_string()).collect(),
        },
    ]
}

/// The identifiers the page one answer carries, sorted: what the page HOLDS is under test here,
/// never the order a selection reads it in.
fn read_page(selection: &Selection, body: &Value) -> Vec<String> {
    let mut read: Vec<String> = body
        .pointer(&format!("/data/{}/items", selection.field))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| {
            item[selection.key_member]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    read.sort();
    read
}

/// One conditional write of the walk: what it exercises, the mutation it drives and its
/// arguments, whether the table refused it, what the field answers where it did not, and the
/// holder the table holds for the key afterwards.
///
/// The rows are driven IN ORDER over one table, so each states what the key holds once it has
/// run.
struct Write {
    case: &'static str,
    field: &'static str,
    variables: Value,
    refused: bool,
    answered: Value,
    held: Option<&'static str>,
}

/// The key two holders both claim, and a second key that is free.
const CLAIMED_KEY: &str = "row4-seat12";
const FREE_KEY: &str = "row4-seat13";

/// What the response half of `release` answers for a delete it was handed: a value of its OWN,
/// naming neither `$ctx.result` nor `$ctx.error`, so a refusal that reached the field cannot be
/// read as this value.
const RELEASED: &str = "released";

/// Every conditional write the walk drives.
fn writes() -> Vec<Write> {
    vec![
        Write {
            case: "a put claiming a key that is free",
            field: "reserve",
            variables: json!({"id": CLAIMED_KEY, "holder": "mira"}),
            refused: false,
            answered: json!({"id": CLAIMED_KEY, "holder": "mira"}),
            held: Some("mira"),
        },
        Write {
            case: "a put whose condition cannot hold on the key another holder took",
            field: "reserve",
            variables: json!({"id": CLAIMED_KEY, "holder": "omar"}),
            refused: true,
            answered: Value::Null,
            held: Some("mira"),
        },
        Write {
            case: "the identical put of the row that key already holds",
            field: "reserve",
            variables: json!({"id": CLAIMED_KEY, "holder": "mira"}),
            refused: false,
            answered: json!({"id": CLAIMED_KEY, "holder": "mira"}),
            held: Some("mira"),
        },
        Write {
            case: "a put claiming another key that is free",
            field: "reserve",
            variables: json!({"id": FREE_KEY, "holder": "omar"}),
            refused: false,
            answered: json!({"id": FREE_KEY, "holder": "omar"}),
            held: Some("omar"),
        },
        Write {
            case: "a conditional delete the stored row does not meet",
            field: "release",
            variables: json!({"id": CLAIMED_KEY, "holder": "omar"}),
            refused: true,
            answered: Value::Null,
            held: Some("mira"),
        },
        Write {
            case: "a conditional delete the stored row meets",
            field: "release",
            variables: json!({"id": CLAIMED_KEY, "holder": "mira"}),
            refused: false,
            answered: json!({"id": CLAIMED_KEY, "holder": RELEASED}),
            held: None,
        },
        Write {
            case: "a conditional delete of a key that holds nothing",
            field: "release",
            variables: json!({"id": CLAIMED_KEY, "holder": "mira"}),
            refused: false,
            answered: json!({"id": CLAIMED_KEY, "holder": RELEASED}),
            held: None,
        },
    ]
}

/// One resolver of the suite: the type and field it is attached to, the data source it resolves
/// against, and the two halves it is defined by.
struct Resolver {
    type_name: &'static str,
    field: &'static str,
    data_source: &'static str,
    request: &'static str,
    response: &'static str,
}

/// The response half that renders the MEMBERS it reads off the result, the one that renders the
/// WHOLE result, and the one that renders a value of its OWN. None of the three names
/// `$ctx.error`, so none of them decides what becomes of a refusal.
const RESULT_MEMBERS: &str = "{\"items\": $util.toJson($ctx.result.items), \
     \"nextToken\": $util.toJson($ctx.result.nextToken)}";
const WHOLE_RESULT: &str = "$util.toJson($ctx.result)";
const OWN_VALUE: &str = "{\"id\": $util.toJson($ctx.args.id), \"holder\": \"released\"}";

/// Every resolver the suite's API carries.
fn resolvers() -> Vec<Resolver> {
    vec![
        Resolver {
            type_name: "Query",
            field: "listRows",
            data_source: ROWS_SOURCE,
            request: LIST_ROWS,
            response: RESULT_MEMBERS,
        },
        Resolver {
            type_name: "Query",
            field: "scanSeats",
            data_source: SEATS_SOURCE,
            request: SCAN_SEATS,
            response: WHOLE_RESULT,
        },
        Resolver {
            type_name: "Query",
            field: "getSeat",
            data_source: SEATS_SOURCE,
            request: GET_SEAT,
            response: WHOLE_RESULT,
        },
        Resolver {
            type_name: "Mutation",
            field: "reserve",
            data_source: SEATS_SOURCE,
            request: RESERVE,
            response: WHOLE_RESULT,
        },
        Resolver {
            type_name: "Mutation",
            field: "release",
            data_source: SEATS_SOURCE,
            request: RELEASE,
            response: OWN_VALUE,
        },
    ]
}

/// The selection of one partition, cut where the field's own arguments say and resumed from the
/// continuation they carry.
const LIST_ROWS: &str = r#"{
  "version": "2017-02-28",
  "operation": "Query",
  "query": {
    "expression": "pk = :pk",
    "expressionValues": {":pk": $util.dynamodb.toDynamoDBJson($ctx.args.pk)}
  },
  "limit": $util.toJson($ctx.args.limit),
  "nextToken": $util.toJson($ctx.args.nextToken)
}"#;

/// The selection of a whole table, cut and resumed the same way.
const SCAN_SEATS: &str = r#"{
  "version": "2018-05-29",
  "operation": "Scan",
  "limit": $util.toJson($ctx.args.limit),
  "nextToken": $util.toJson($ctx.args.nextToken)
}"#;

/// The read of one seat.
const GET_SEAT: &str = r#"{
  "version": "2018-05-29",
  "operation": "GetItem",
  "key": {"id": $util.dynamodb.toDynamoDBJson($ctx.args.id)}
}"#;

/// The claim of a key the caller believes is free: the grounds of its own refusal are stated, so
/// the table refuses a key that is taken.
const RESERVE: &str = r##"{
  "version": "2017-02-28",
  "operation": "PutItem",
  "key": {"id": $util.dynamodb.toDynamoDBJson($ctx.args.id)},
  "attributeValues": {"holder": $util.dynamodb.toDynamoDBJson($ctx.args.holder)},
  "condition": {"expression": "attribute_not_exists(id)"}
}"##;

/// The delete of a seat the caller believes one holder holds.
const RELEASE: &str = r##"{
  "version": "2018-05-29",
  "operation": "DeleteItem",
  "key": {"id": $util.dynamodb.toDynamoDBJson($ctx.args.id)},
  "condition": {
    "expression": "#h = :h",
    "expressionNames": {"#h": "holder"},
    "expressionValues": {":h": $util.dynamodb.toDynamoDBJson($ctx.args.holder)}
  }
}"##;

/// Everything one case drives: the router the services are mounted on, and the API whose socket
/// the cases POST to.
struct Suite {
    router: MultiServiceRouter,
    api: GraphqlApi,
}

/// Create the two tables, seed the rows every selection reads, create the role both data sources
/// are reached under and the API that carries the resolvers.
async fn setup(name: &str) -> Suite {
    let router = emulator();
    create_table(
        &router,
        ROWS_TABLE,
        &[(PARTITION_KEY, "HASH"), (SORT_KEY, "RANGE")],
    )
    .await;
    create_table(&router, SEATS_TABLE, &[(SEAT_KEY, "HASH")]).await;
    for sk in SEEDED_ROWS {
        for owner in [OWNER, OTHER_OWNER] {
            dynamodb(
                &router,
                "PutItem",
                json!({
                    "TableName": ROWS_TABLE,
                    "Item": {PARTITION_KEY: {"S": owner}, SORT_KEY: {"S": sk}},
                }),
            )
            .await;
        }
    }
    for (id, holder) in SEEDED_SEATS {
        dynamodb(
            &router,
            "PutItem",
            json!({
                "TableName": SEATS_TABLE,
                "Item": {SEAT_KEY: {"S": id}, "holder": {"S": holder}},
            }),
        )
        .await;
    }
    // Every table of the topology, so one role admits the calls of both data sources.
    let role = create_role(&router, &format!("appsync-unnamed-{name}-role"), "*").await;
    let api = create_api(&router, name, &role).await;
    Suite { router, api }
}

/// Create the API with [`SCHEMA`], an API key, one data source per table and one resolver per
/// field, and answer what a client needs to reach it.
async fn create_api(router: &MultiServiceRouter, name: &str, role_arn: &str) -> GraphqlApi {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({
            "name": format!("unnamed-refusal-{name}"),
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
    for (source, table) in [(ROWS_SOURCE, ROWS_TABLE), (SEATS_SOURCE, SEATS_TABLE)] {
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
    for resolver in resolvers() {
        let (status, answered) = appsync(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/{}/resolvers", resolver.type_name),
            Some(json!({
                "fieldName": resolver.field,
                "kind": "UNIT",
                "dataSourceName": resolver.data_source,
                "requestMappingTemplate": resolver.request,
                "responseMappingTemplate": resolver.response,
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "CreateResolver for {}.{} must answer 200, got {answered}",
            resolver.type_name, resolver.field
        );
    }
    GraphqlApi {
        api_id,
        graphql,
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}

/// POST one GraphQL request to the API's published endpoint, as a client does, and answer the
/// document it served.
async fn posted(suite: &Suite, case: &str, document: &str, variables: Value) -> Value {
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

/// The row the seats table holds for `id`, read through DynamoDB's own reader.
async fn stored(router: &MultiServiceRouter, id: &str) -> Value {
    let read = dynamodb(
        router,
        "GetItem",
        json!({
            "TableName": SEATS_TABLE,
            "Key": {SEAT_KEY: {"S": id}},
            "ConsistentRead": true,
        }),
    )
    .await;
    read["Item"].clone()
}
