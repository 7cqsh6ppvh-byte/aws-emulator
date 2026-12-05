// SPDX-License-Identifier: CC0-1.0

//! What a client is TOLD about a data-source call of an AppSync resolver that did not answer —
//! end to end over the real `MultiServiceRouter`, with AppSync, DynamoDB, Lambda, IAM and
//! CloudFormation mounted on one engine.
//!
//! RULE 1 — a call that FAILED is handed to the step's response half as `$ctx.error`, and only a
//! half that NAMES that failure has decided it. A half that raises reports the error it raised; a
//! half that names `$ctx.error` and renders a value of its own has turned the failure into
//! application data, so the field carries that value and the result reports no error at all; and
//! a half written for the answer alone — `$util.toJson($ctx.result)`, which never names
//! `$ctx.error` — decided nothing about it, so the refusal the call came to is the field's own
//! error beside a null field. The rule is about the half rather than about the call, so the rows
//! drive it over three failures of three different classes: a conditional `UpdateItem` whose
//! failure a Custom `conditionalCheckFailedHandler` REJECTS, a conditional `PutItem` that names
//! no such handler, and a write the data source's own service role does not admit.
//!
//! RULE 2 — the refusal a REJECTED condition failure is reported with carries the row the table
//! holds as the error's own `data`: that row is what the handler was shown to decide the failure,
//! and it is what a caller rebases the write it was refused onto. The verdict that DISCARDS the
//! same failure still answers that row as the field's value with no error, under the very same
//! response half — so the two verdicts are told apart on the wire.
//!
//! Every write a case makes through the published endpoint is read back through DynamoDB's OWN
//! api, so what a field reports is what that service holds.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::appsync_lambda_data_source_and_authorizer::{
    allowing, appsync_ok, build_router, create_function, create_role, post_published_uri,
};
use crate::cloudformation_dynamodb_table_in_place_update::dynamodb;

/// The Region every call of this suite is made in, which is also the Region the data sources
/// name their table in.
const REGION: &str = "us-east-1";

/// The table every resolver of this suite writes, and its one key attribute.
const TABLE: &str = "appsync-reported-cards";
const KEY_ATTRIBUTE: &str = "id";

/// The row every case is weighed against, and the two attributes it carries beside its key: the
/// label a write changes and the revision a conditional write states.
const CARD: &str = "card-1";
const LABEL_ATTRIBUTE: &str = "label";
const REVISION_ATTRIBUTE: &str = "rev";

/// The two data sources the fields resolve against: the one whose role admits every call it
/// makes, and the one whose role admits none of them — so a write through it fails on the
/// permissions in force rather than on anything the table holds.
const DATA_SOURCE: &str = "cards";
const LOCKED_DATA_SOURCE: &str = "lockedCards";

/// The `version` every request object of this suite states, as the AppSync DynamoDB resolver
/// reference writes it.
const REQUEST_VERSION: &str = "2017-02-28";

/// The class and the sentence DynamoDB refuses a write whose condition did not hold with, as the
/// field reports them: the service the call was made to, and the class of the exception its
/// client raised.
const CONDITION_ERROR_TYPE: &str = "DynamoDB:ConditionalCheckFailedException";
const CONDITION_MESSAGE: &str = "The conditional request failed";

/// The class a refusal DynamoDB's own model declares no error for is reported under — the
/// service's base exception — which is what a call the permissions in force do not admit is.
const BASE_ERROR_TYPE: &str = "DynamoDB:DynamoDbException";

/// The clause the envelope a relayed refusal carries opens with, where that refusal's own
/// sentence ends: what follows it is the call's own request id and attempt count, which are
/// values of the one run.
const RELAYED_ENVELOPE_OPENING: &str = " (Service:";

/// The label a write asks the decider to DISCARD its failure under, and the label it answers a
/// handled failure with. Both are the suite's own: what the decider answers is read off the
/// arguments the field was called with.
const DISCARDED_PREFIX: &str = "quiet-";
const HANDLED_LABEL: &str = "handled";

/// How long a poll loop waits for a state another service owes, and how often it looks again.
/// Generous: what is under test is what the endpoint answers, never how fast the host reaches a
/// transition.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The schema every API of this suite is created with: one mutation per pair of a failure and the
/// response half that runs over it.
fn schema() -> String {
    let fields: Vec<String> = definitions("")
        .iter()
        .map(|definition| {
            format!(
                "  {}(id: String, label: String, rev: Int): Card\n",
                definition.field
            )
        })
        .collect();
    format!(
        "type Card {{\n  {KEY_ATTRIBUTE}: String\n  {LABEL_ATTRIBUTE}: String\n  \
         {REVISION_ATTRIBUTE}: Int\n}}\n\n\
         type Query {{\n  card(id: String): Card\n}}\n\n\
         type Mutation {{\n{}}}\n\n\
         schema {{ query: Query mutation: Mutation }}\n",
        fields.join("")
    )
}

/// The decider every conditional write of this suite names for its failed condition: it answers
/// the verdict the LABEL the field was called with asks for, so one function serves every row and
/// what it answers is computed from the event AppSync handed it.
const DECIDER: &str = r#"
def handler(event, context):
    label = (event.get("arguments") or {}).get("label") or ""
    return {"action": "discard"} if label.startswith("quiet-") else {"action": "reject"}
"#;

/// One response half this suite drives the rule over: what it is called in a case, and the
/// template that defines it.
#[derive(Clone, Copy)]
struct Half {
    name: &'static str,
    template: &'static str,
}

/// The three halves: the one written for the answer alone, which never names the failure; the one
/// that re-raises it as the field's own error; and the one that reads it and answers a value of
/// its own instead.
const HALVES: [Half; 3] = [
    Half {
        name: "Silent",
        template: "$util.toJson($ctx.result)",
    },
    Half {
        name: "Raising",
        template: "#if($ctx.error)\n\
                   $util.error($ctx.error.message, $ctx.error.type)\n\
                   #end\n$util.toJson($ctx.result)",
    },
    Half {
        name: "Handling",
        template: "#if($ctx.error)\n\
                   {\"id\": $util.toJson($ctx.args.id), \"label\": \"handled\"}\n\
                   #else\n$util.toJson($ctx.result)\n#end",
    },
];

/// One resolver this suite attaches: the field it answers, the data source it resolves against,
/// the request object it renders and the response half that runs over what that call came to.
struct Definition {
    field: String,
    data_source: &'static str,
    request: String,
    response: &'static str,
}

/// Every resolver the API carries: one per pair of a failure and a response half.
///
/// The three failures are of three different classes — a condition a Custom handler rejects, a
/// condition no handler is named for, and a call the data source's role does not admit — so what
/// the rows have in common is only that the call did not answer.
fn definitions(decider_arn: &str) -> Vec<Definition> {
    let failures: [(&str, &'static str, String); 3] = [
        ("relabel", DATA_SOURCE, decided_update(decider_arn)),
        ("claim", DATA_SOURCE, claiming_put(None)),
        ("lock", LOCKED_DATA_SOURCE, claiming_put(None)),
    ];
    failures
        .iter()
        .flat_map(|(prefix, data_source, request)| {
            HALVES.iter().map(move |half| Definition {
                field: format!("{prefix}{}", half.name),
                data_source,
                request: request.clone(),
                response: half.template,
            })
        })
        .collect()
}

/// The `UpdateItem` request object a relabel renders: the change it makes, the revision the
/// caller believes the row carries, and the `conditionalCheckFailedHandler` that decides a
/// condition that did not hold — the strategy that decides it with a function the caller
/// supplies, and that function.
fn decided_update(decider_arn: &str) -> String {
    format!(
        "{{\n  \"version\": \"{REQUEST_VERSION}\",\n  \"operation\": \"UpdateItem\",\n  \
         \"key\": {{\"{KEY_ATTRIBUTE}\": $util.dynamodb.toDynamoDBJson($ctx.args.id)}},\n  \
         \"update\": {{\n    \"expression\": \"SET #l = :l, #r = #r + :one\",\n    \
         \"expressionNames\": {{\"#l\": \"{LABEL_ATTRIBUTE}\", \"#r\": \
         \"{REVISION_ATTRIBUTE}\"}},\n    \
         \"expressionValues\": {{\":l\": $util.dynamodb.toDynamoDBJson($ctx.args.label), \
         \":one\": {{\"N\": \"1\"}}}}\n  }},\n  \
         \"condition\": {{\n    \"expression\": \"#r = :want\",\n    \
         \"expressionNames\": {{\"#r\": \"{REVISION_ATTRIBUTE}\"}},\n    \
         \"expressionValues\": {{\":want\": \
         $util.dynamodb.toDynamoDBJson($ctx.args.rev)}},\n    \
         \"conditionalCheckFailedHandler\": {{\n      \"strategy\": \"Custom\",\n      \
         \"lambdaArn\": \"{decider_arn}\"\n    }}\n  }}\n}}"
    )
}

/// The `PutItem` request object a claim renders: the row it would write, under the condition that
/// the key must not be taken, whose failure `decider_arn` decides where a case names one.
fn claiming_put(decider_arn: Option<&str>) -> String {
    let decided = decider_arn.map_or_else(String::new, |arn| {
        format!(
            ",\n    \"conditionalCheckFailedHandler\": {{\"strategy\": \"Custom\", \
             \"lambdaArn\": \"{arn}\"}}"
        )
    });
    format!(
        "{{\n  \"version\": \"{REQUEST_VERSION}\",\n  \"operation\": \"PutItem\",\n  \
         \"key\": {{\"{KEY_ATTRIBUTE}\": $util.dynamodb.toDynamoDBJson($ctx.args.id)}},\n  \
         \"attributeValues\": {{\"{LABEL_ATTRIBUTE}\": \
         $util.dynamodb.toDynamoDBJson($ctx.args.label)}},\n  \
         \"condition\": {{\"expression\": \"attribute_not_exists({KEY_ATTRIBUTE})\"{decided}}}\n}}"
    )
}

/// One Amazon DynamoDB call over that service's own wire, asserting it was served.
async fn dynamodb_ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, answered) = dynamodb(router, operation, body).await;
    assert_eq!(
        status, 200,
        "setup: DynamoDB {operation} expected 200, got {status} and {answered}"
    );
    answered
}

/// Create the table every case reads or writes, seed the row they are weighed against, and wait
/// until DynamoDB first reports the table `ACTIVE` — a table that is not is one no call lands on.
async fn given_table(router: &MultiServiceRouter) {
    dynamodb_ok(
        router,
        "CreateTable",
        &json!({
            "TableName": TABLE,
            "KeySchema": [{"AttributeName": KEY_ATTRIBUTE, "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": KEY_ATTRIBUTE, "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    let deadline = Instant::now() + BUDGET;
    loop {
        let described = dynamodb_ok(router, "DescribeTable", &json!({"TableName": TABLE})).await;
        if described["Table"]["TableStatus"].as_str() == Some("ACTIVE") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the table must become ACTIVE, last read {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    dynamodb_ok(
        router,
        "PutItem",
        &json!({
            "TableName": TABLE,
            "Item": {
                KEY_ATTRIBUTE: {"S": CARD},
                LABEL_ATTRIBUTE: {"S": "draft"},
                REVISION_ATTRIBUTE: {"N": "1"},
            },
        }),
    )
    .await;
}

/// What the table holds for the card, read through DynamoDB's OWN api — so it says what that
/// service holds rather than what the endpoint answered.
async fn held(router: &MultiServiceRouter) -> Value {
    let read = dynamodb_ok(
        router,
        "GetItem",
        &json!({
            "TableName": TABLE,
            "Key": {KEY_ATTRIBUTE: {"S": CARD}},
            "ConsistentRead": true,
        }),
    )
    .await;
    read.get("Item").cloned().unwrap_or(Value::Null)
}

/// One created GraphQL API: where it is served, and the key a client presents.
struct Api {
    graphql_uri: String,
    api_key: String,
}

/// Create the API with an API key, install [`schema`], attach both data sources and one resolver
/// per field of the schema.
async fn given_api(router: &MultiServiceRouter, name: &str, decider_arn: &str) -> Api {
    let created = appsync_ok(
        router,
        "POST",
        "/v1/apis",
        Some(json!({"name": name, "authenticationType": "API_KEY"})),
    )
    .await;
    let api = &created["graphqlApi"];
    let api_id = api["apiId"].as_str().unwrap_or_default().to_string();
    let graphql_uri = api["uris"]["GRAPHQL"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        graphql_uri.contains("127.0.0.1:"),
        "setup: uris.GRAPHQL must be a URL this emulator serves, got {graphql_uri:?}"
    );
    let key = appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/apikeys"),
        Some(json!({"description": "the suite's key"})),
    )
    .await;
    appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/schemacreation"),
        Some(json!({"definition": ::aws_smithy_types::base64::encode(schema())})),
    )
    .await;
    let deadline = Instant::now() + BUDGET;
    loop {
        let settled =
            appsync_ok(router, "GET", &format!("/v1/apis/{api_id}/schemacreation"), None).await;
        if settled["status"].as_str() == Some("SUCCESS") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the schema creation must be performed, last read {settled}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    // The role every call of the open data source is made under admits them all; the locked
    // one's admits none of the calls its resolvers make, so a write through it is refused on
    // the permissions in force.
    let open = create_role(router, "appsync-reported-open", &allowing("dynamodb:*")).await;
    let locked = create_role(
        router,
        "appsync-reported-locked",
        &allowing("dynamodb:DescribeTable"),
    )
    .await;
    for (source, role) in [(DATA_SOURCE, &open), (LOCKED_DATA_SOURCE, &locked)] {
        appsync_ok(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/datasources"),
            Some(json!({
                "name": source,
                "type": "AMAZON_DYNAMODB",
                "serviceRoleArn": role,
                "dynamodbConfig": {"tableName": TABLE, "awsRegion": REGION},
            })),
        )
        .await;
    }
    for definition in definitions(decider_arn) {
        appsync_ok(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/Mutation/resolvers"),
            Some(json!({
                "fieldName": definition.field,
                "kind": "UNIT",
                "dataSourceName": definition.data_source,
                "requestMappingTemplate": definition.request,
                "responseMappingTemplate": definition.response,
            })),
        )
        .await;
    }
    Api {
        graphql_uri,
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}

/// POST one mutation to the address the API published and answer what it answered.
async fn mutate(case: &str, api: &Api, field: &str, label: &str, revision: i64) -> Value {
    let document = json!({
        "query": format!(
            "mutation Drive($id: String, $label: String, $rev: Int) {{ \
             {field}(id: $id, label: $label, rev: $rev) \
             {{ {KEY_ATTRIBUTE} {LABEL_ATTRIBUTE} {REVISION_ATTRIBUTE} }} }}"
        ),
        "variables": {"id": CARD, "label": label, "rev": revision},
    });
    let (status, answered) = post_published_uri(
        case,
        &api.graphql_uri,
        &document,
        &[("x-api-key", api.api_key.clone())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the endpoint answers a mutation 200, got {status} and {answered}"
    );
    answered
}

/// The errors a result reports, as the `(errorType, sentence)` pairs its entries state — each
/// sentence without the envelope a relayed refusal carries after it, whose request id and attempt
/// count belong to that one call.
fn reported(answered: &Value) -> Vec<(String, String)> {
    answered["errors"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    let message = entry["message"].as_str().unwrap_or_default();
                    (
                        entry["errorType"].as_str().unwrap_or_default().to_string(),
                        message
                            .split_once(RELAYED_ENVELOPE_OPENING)
                            .map_or(message, |(stated, _)| stated)
                            .to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn only_a_response_half_that_names_the_failure_decides_what_a_client_is_told() {
    let router = build_router();
    given_table(&router).await;
    let decider_arn = create_function(&router, "appsync-reported-decider", DECIDER).await;
    let api = given_api(&router, "reported", &decider_arn).await;

    // The write the condition ADMITS, which the same silent half answers: a conditional write
    // that held is reported as the row it left, so the rows below are about a call that failed
    // and not about this resolver refusing everything.
    let accepted = mutate("a relabel at the current revision", &api, "relabelSilent", "final", 1)
        .await;
    assert_eq!(
        accepted,
        json!({"data": {"relabelSilent": {
            KEY_ATTRIBUTE: CARD, LABEL_ATTRIBUTE: "final", REVISION_ATTRIBUTE: 2,
        }}}),
        "case \"a relabel at the current revision\": expected the row the write left, got \
         {accepted}"
    );

    /// One case: the field it drives — which is one pair of a failure and a response half — the
    /// errors the field reports, each as the class it is of and the text its sentence states
    /// about the refusal, and the value the field answers.
    struct Row {
        case: &'static str,
        field: &'static str,
        errors: Vec<(&'static str, &'static str)>,
        answered: Value,
    }
    let refused = |class: &'static str, sentence: &'static str| vec![(class, sentence)];
    // What the sentence of a call the permissions in force did not admit states: the action the
    // call performs, as IAM words a refusal of it.
    let withheld = "is not authorized to perform: dynamodb:PutItem";
    // What a half that READ the failure answered: the value it rendered of its own, with the
    // members it did not state carrying nothing.
    let handled = json!({
        KEY_ATTRIBUTE: CARD, LABEL_ATTRIBUTE: HANDLED_LABEL, REVISION_ATTRIBUTE: Value::Null,
    });
    // The rows differ along the response half that ran over the failure and along the failure
    // itself: the class it is of, whether a handler decided it, and whether the call was refused
    // by the table or by the permissions in force.
    let rows = vec![
        Row {
            case: "a rejected condition failure under a half that never names it",
            field: "relabelSilent",
            errors: refused(CONDITION_ERROR_TYPE, CONDITION_MESSAGE),
            answered: Value::Null,
        },
        Row {
            case: "a rejected condition failure a half re-raises",
            field: "relabelRaising",
            errors: refused(CONDITION_ERROR_TYPE, CONDITION_MESSAGE),
            answered: Value::Null,
        },
        Row {
            case: "a rejected condition failure a half answers its own value for",
            field: "relabelHandling",
            errors: vec![],
            answered: handled.clone(),
        },
        Row {
            case: "an undecided condition failure under a half that never names it",
            field: "claimSilent",
            errors: refused(CONDITION_ERROR_TYPE, CONDITION_MESSAGE),
            answered: Value::Null,
        },
        Row {
            case: "an undecided condition failure a half re-raises",
            field: "claimRaising",
            errors: refused(CONDITION_ERROR_TYPE, CONDITION_MESSAGE),
            answered: Value::Null,
        },
        Row {
            case: "an undecided condition failure a half answers its own value for",
            field: "claimHandling",
            errors: vec![],
            answered: handled.clone(),
        },
        Row {
            case: "a withheld call under a half that never names it",
            field: "lockSilent",
            errors: refused(BASE_ERROR_TYPE, withheld),
            answered: Value::Null,
        },
        Row {
            case: "a withheld call a half re-raises",
            field: "lockRaising",
            errors: refused(BASE_ERROR_TYPE, withheld),
            answered: Value::Null,
        },
        Row {
            case: "a withheld call a half answers its own value for",
            field: "lockHandling",
            errors: vec![],
            answered: handled.clone(),
        },
    ];
    for row in &rows {
        let answered = mutate(row.case, &api, row.field, "stale", 1).await;
        let stated = reported(&answered);
        assert_eq!(
            stated.len(),
            row.errors.len(),
            "case {:?}: expected {} error(s), got {answered}",
            row.case,
            row.errors.len()
        );
        for ((class, sentence), (reported_class, reported_sentence)) in
            row.errors.iter().zip(&stated)
        {
            assert_eq!(
                reported_class, class,
                "case {:?}: expected the class {class:?}, got {answered}",
                row.case
            );
            assert!(
                reported_sentence.contains(sentence),
                "case {:?}: expected a sentence stating {sentence:?}, got \
                 {reported_sentence:?}",
                row.case
            );
        }
        assert_eq!(
            answered["data"][row.field], row.answered,
            "case {:?}: expected the field to answer {}, got {answered}",
            row.case, row.answered
        );
    }
    // Nothing any of them wrote landed: a call that failed left the row exactly as the accepted
    // write had.
    assert_eq!(
        held(&router).await,
        json!({
            KEY_ATTRIBUTE: {"S": CARD},
            LABEL_ATTRIBUTE: {"S": "final"},
            REVISION_ATTRIBUTE: {"N": "2"},
        }),
        "a call that failed writes nothing, whichever half ran over it"
    );
}

#[tokio::test]
async fn a_rejected_condition_failure_reports_the_row_the_table_holds() {
    let router = build_router();
    given_table(&router).await;
    let decider_arn = create_function(&router, "appsync-rejected-decider", DECIDER).await;
    let api = given_api(&router, "rejected", &decider_arn).await;
    let current = json!({
        KEY_ATTRIBUTE: CARD, LABEL_ATTRIBUTE: "draft", REVISION_ATTRIBUTE: 1,
    });

    // The REJECTED verdict: the field reports the refusal, and the error carries the row the
    // handler was shown — the item as the table holds it — as its own `data`.
    let case = "a stale relabel the decider rejects";
    let rejected = mutate(case, &api, "relabelSilent", "stale", 99).await;
    assert_eq!(
        reported(&rejected),
        vec![(
            CONDITION_ERROR_TYPE.to_string(),
            CONDITION_MESSAGE.to_string(),
        )],
        "case {case:?}: expected exactly the condition failure, got {rejected}"
    );
    assert_eq!(
        rejected["errors"][0]["data"], current,
        "case {case:?}: expected the error to carry the stored row, got {rejected}"
    );
    assert_eq!(
        rejected["data"]["relabelSilent"],
        Value::Null,
        "case {case:?}: a field whose write was refused carries no value, got {rejected}"
    );

    // The DISCARDED verdict, under the very same response half: the same failed condition is
    // answered with the row the table holds and no error at all.
    let case = "a stale relabel the decider discards";
    let discarded = mutate(
        case,
        &api,
        "relabelSilent",
        &format!("{DISCARDED_PREFIX}stale"),
        99,
    )
    .await;
    assert_eq!(
        discarded.get("errors"),
        None,
        "case {case:?}: a discarded failure reports no error, got {discarded}"
    );
    assert_eq!(
        discarded["data"]["relabelSilent"], current,
        "case {case:?}: expected the row the table holds, got {discarded}"
    );

    // Neither verdict wrote anything: the row is the one both were weighed against.
    assert_eq!(
        held(&router).await,
        json!({
            KEY_ATTRIBUTE: {"S": CARD},
            LABEL_ATTRIBUTE: {"S": "draft"},
            REVISION_ATTRIBUTE: {"N": "1"},
        }),
        "a condition failure leaves the row it was weighed against untouched"
    );
}
