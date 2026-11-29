// SPDX-License-Identifier: CC0-1.0

//! What a deployed method whose `AWS` integration names AMAZON DYNAMODB's `Query` action
//! answers, end to end over the wire: the page the table holds, mapped by the template the
//! developer stored, and the service's own refusal when the integration's role may not make
//! the call.
//!
//! RULE: an `AWS` integration "integrat[es] the API method request with an AWS service action"
//! (`IntegrationType`), so the method is served by MAKING that call against the service the
//! `uri` names, with the rendered `requestTemplates` as its input document, and the method
//! response is what that service answered mapped through the integration response the
//! answer's status selects. Two things follow for a LIST-valued action like `Query`, and this
//! suite is about both:
//!
//! * the answer is the service's OWN page — the items the table holds for the key condition,
//!   in sort-key order, narrowed by whatever `Limit` and `ExclusiveStartKey` the rendered
//!   document carried — so paging through a deployed stage is paging through the table;
//! * a response template maps that page by ITERATING it (`#foreach`), which is how a template
//!   turns a list of items into the document the api publishes.
//!
//! And for a call the policies in force on the role do not allow, the refusal the mapping
//! reads is the one the addressed service's own frontend words: DynamoDB is `awsJson1_0`, and
//! the class of an authorization refusal travels in the body's `__type` as the
//! FULLY-QUALIFIED shape id of the framework that decided it, which is what an integration
//! response branching on `$input.path('$.__type')` sees.
//!
//! The rows vary what the rule generalises over: the whole page, a page bounded by `Limit`,
//! a page continued from an `ExclusiveStartKey`, the descending order
//! (`ScanIndexForward=false`), a key condition the table holds nothing for, and the call the
//! role may not make. The sort keys are numbers whose NUMERIC order differs from their
//! lexicographic one, so a row asserts the order DynamoDB keeps rather than one the emulator
//! happens to produce.

use serde_json::{json, Value};

use crate::dynamodb_service_integration::{dynamodb, given_role};
use crate::execute_api_data_plane::{
    deploy, integration_response, invoke, method_response, put_integration, put_method,
};
use crate::rest_api_lifecycle::{
    create_api, create_resource, gateway_with_dynamodb_and_iam, string_member, Gateway,
};

/// The region every request of this suite is addressed in.
const REGION: &str = "us-east-1";

/// The stage the api is deployed to.
const STAGE: &str = "live";

/// The table the integration queries.
const TABLE: &str = "orders";

/// The partition key every row of this suite queries, and one the table holds nothing for.
const CUSTOMER: &str = "acme";
const EMPTY_CUSTOMER: &str = "nobody";

/// The sort keys the table holds for [`CUSTOMER`], written in an order that is neither their
/// numeric nor their lexicographic one: a `Query` reports them in NUMERIC order, which is what
/// tells the two apart (`"100" < "2"` as text, `100 > 2` as numbers).
const PLACED: &[i64] = &[20, 2, 100, 1, 10];

/// Those keys in the order a `Query` reports them, ascending and descending.
const ASCENDING: &str = "1,2,10,20,100";
const DESCENDING: &str = "100,20,10,2,1";

/// A role the integration names as its `credentials`, which may query the table.
const ROLE: &str = "apigateway-query";

/// A role that may be assumed but holds no grant for the query, so the service refuses it.
const UNGRANTED_ROLE: &str = "apigateway-query-ungranted";

/// The resource the two methods sit under.
const QUERY_PART: &str = "orders";
const DENIED_PART: &str = "denied";

/// The media type both template maps are keyed by, which is the type a request declaring none
/// is read as for template selection.
const JSON: &str = "application/json";

/// The class DynamoDB's own frontend words an authorization refusal in, which is what the
/// integration response below copies out of the backend's `__type`: the framework that decides
/// such a refusal owns the namespace, exactly as the other classes it decides ahead of the api
/// do.
const ACCESS_DENIED_TYPE: &str = "com.amazon.coral.service#AccessDeniedException";

/// The `Query` input document the integration renders: the key condition over the partition
/// key the query string names, with `Limit`, `ExclusiveStartKey` and `ScanIndexForward` stated
/// only where the request carried them — the form a mapping template states an optional member
/// in.
const REQUEST_TEMPLATE: &str = concat!(
    r#"{"TableName":"orders","KeyConditionExpression":"customer = :c","#,
    r#""ExpressionAttributeValues":{":c":{"S":"$input.params('customer')"}}"#,
    r#"#if($input.params('limit') != ''),"Limit":$input.params('limit')#end"#,
    r#"#if($input.params('after') != ''),"ExclusiveStartKey":{"customer":"#,
    r#"{"S":"$input.params('customer')"},"placed":{"N":"$input.params('after')"}}#end"#,
    r#"#if($input.params('forward') != ''),"ScanIndexForward":$input.params('forward')#end}"#
);

/// The document the api publishes for a page: the sort keys the page carried, in the order the
/// service answered them, how many there were, and whether the page says another follows.
const RESPONSE_TEMPLATE: &str = concat!(
    "#set($page = $input.path('$'))",
    r##"{"placed":"#foreach($item in $page.Items)$item.placed.N"##,
    r##"#if($foreach.hasNext),#end#end","count":$page.Count,"##,
    r##""more":#if($page.LastEvaluatedKey)true#{else}false#end}"##
);

/// The document the api publishes for a refusal: the class the backend named it by, copied out
/// of the `__type` an `awsJson1_0` error carries — the mapping a client branching on the
/// refusal is written with.
const REFUSAL_TEMPLATE: &str = r#"{"refused":"$input.path('$.__type')"}"#;

/// One invoke of the query method: the query string it carries and the page it is served.
struct Row {
    case: &'static str,
    /// The query string, which is where every input of the rendered document comes from.
    query: &'static str,
    /// The sort keys the served document reports, in order.
    placed: &'static str,
    /// Whether the served document reports that another page follows.
    more: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "the whole partition, which the service reports in sort-key order",
        query: "customer=acme",
        placed: ASCENDING,
        more: false,
    },
    Row {
        case: "a page bounded by the Limit the query string carried",
        query: "customer=acme&limit=2",
        placed: "1,2",
        more: true,
    },
    Row {
        case: "a page continued from the ExclusiveStartKey the query string carried",
        query: "customer=acme&limit=2&after=2",
        placed: "10,20",
        more: true,
    },
    Row {
        case: "the last page, which reports no key to continue from",
        query: "customer=acme&limit=2&after=20",
        placed: "100",
        more: false,
    },
    Row {
        case: "a page larger than the partition, which is the whole of it",
        query: "customer=acme&limit=50",
        placed: ASCENDING,
        more: false,
    },
    Row {
        case: "the descending order the request asked for",
        query: "customer=acme&forward=false",
        placed: DESCENDING,
        more: false,
    },
    Row {
        case: "a key condition the table holds nothing for, which is an empty page",
        query: "customer=nobody",
        placed: "",
        more: false,
    },
];

/// The table the integration queries, created through DynamoDB's own API and waited for until
/// that service first reports it `ACTIVE` — a table that is not is one no call lands on.
async fn given_table(gateway: &Gateway) {
    let (status, created) = dynamodb(
        gateway,
        "CreateTable",
        json!({
            "TableName": TABLE,
            "KeySchema": [
                {"AttributeName": "customer", "KeyType": "HASH"},
                {"AttributeName": "placed", "KeyType": "RANGE"},
            ],
            "AttributeDefinitions": [
                {"AttributeName": "customer", "AttributeType": "S"},
                {"AttributeName": "placed", "AttributeType": "N"},
            ],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup CreateTable({TABLE}): expected 200, got {status} {created:?}"
    );
    // The table is queryable once the owning service has made it ACTIVE, which its own clock
    // owes: polled for the condition rather than waited out for a fixed span.
    let deadline = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    loop {
        let (_, described) = dynamodb(gateway, "DescribeTable", json!({"TableName": TABLE})).await;
        if described["Table"]["TableStatus"] == json!("ACTIVE") {
            break;
        }
        assert!(
            std::time::SystemTime::now() < deadline,
            "setup: expected the table to become ACTIVE, last saw {described:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    for placed in PLACED {
        let (status, written) = dynamodb(
            gateway,
            "PutItem",
            json!({
                "TableName": TABLE,
                "Item": {
                    "customer": {"S": CUSTOMER},
                    "placed": {"N": placed.to_string()},
                },
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "setup PutItem({placed}): expected 200, got {status} {written:?}"
        );
    }
}

/// One method of the api whose `AWS` integration queries the table under `credentials`, with
/// the page mapping on its success branch and the refusal mapping on its 4xx branch.
async fn given_method(gateway: &Gateway, api: &str, root: &str, part: &str, credentials: &str) {
    let created = create_resource(gateway, api, root, part).await;
    let resource = string_member(&created, "id", part);
    put_method(
        gateway,
        api,
        &resource,
        "GET",
        json!({ "authorizationType": "NONE" }),
    )
    .await;
    put_integration(
        gateway,
        api,
        &resource,
        "GET",
        json!({
            "type": "AWS",
            // `integrationHttpMethod` travels under its `jsonName`, which is what
            // `smithy_query(query="operation",operation="PutIntegration")` reports for it.
            "httpMethod": "POST",
            "uri": format!("arn:aws:apigateway:{REGION}:dynamodb:action/Query"),
            "credentials": credentials,
            "passthroughBehavior": "NEVER",
            "requestTemplates": { JSON: REQUEST_TEMPLATE },
        }),
    )
    .await;
    for (status, pattern, template) in [
        ("200", None, RESPONSE_TEMPLATE),
        ("400", Some(r"4\d{2}"), REFUSAL_TEMPLATE),
    ] {
        method_response(gateway, api, &resource, "GET", status, json!({})).await;
        let mut request = json!({
            "statusCode": status,
            "responseTemplates": { JSON: template },
        });
        if let Some(pattern) = pattern {
            request["selectionPattern"] = json!(pattern);
        }
        integration_response(gateway, api, &resource, "GET", status, request).await;
    }
}

/// The document the stage served for `query`, as `(status, body)`.
async fn served(gateway: &Gateway, api: &str, part: &str, query: &str) -> (u16, Value) {
    let answered = invoke(
        gateway,
        api,
        "GET",
        &format!("/{STAGE}/{part}?{query}"),
        &[],
    )
    .await;
    let body = serde_json::from_str(&answered.body).unwrap_or(Value::Null);
    (answered.status, body)
}

#[tokio::test]
async fn a_deployed_method_querying_a_table_serves_the_page_that_table_holds() {
    let gateway = gateway_with_dynamodb_and_iam();
    given_table(&gateway).await;

    let account = engine::emulator_account_id();
    let granted = given_role(
        &gateway,
        ROLE,
        json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Action": "dynamodb:Query",
                "Resource": format!("arn:aws:dynamodb:{REGION}:{account}:table/{TABLE}"),
            }],
        }),
    )
    .await;
    let ungranted = given_role(
        &gateway,
        UNGRANTED_ROLE,
        json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Action": "dynamodb:DescribeTable",
                "Resource": "*",
            }],
        }),
    )
    .await;

    let (api, root) = create_api(&gateway, "dynamodb-query-integration").await;
    given_method(&gateway, &api, &root, QUERY_PART, &granted).await;
    given_method(&gateway, &api, &root, DENIED_PART, &ungranted).await;
    deploy(&gateway, &api, STAGE).await;

    for row in ROWS {
        let case = row.case;
        let (status, body) = served(&gateway, &api, QUERY_PART, row.query).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the page the service answered, got {status} with {body}"
        );
        assert_eq!(
            body["placed"],
            json!(row.placed),
            "case {case:?}: expected the sort keys {:?}, got {body}",
            row.placed
        );
        let count = row.placed.split(',').filter(|key| !key.is_empty()).count();
        assert_eq!(
            body["count"],
            json!(count),
            "case {case:?}: expected a page of {count}, got {body}"
        );
        assert_eq!(
            body["more"],
            json!(row.more),
            "case {case:?}: expected more == {}, got {body}",
            row.more
        );
    }

    // Paging through the stage walks the partition EXACTLY once and in order: the pages of two
    // the rows above read one at a time, taken one after another from the stage alone, come to
    // the whole partition in sort-key order.
    let mut walked: Vec<String> = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let query = match &after {
            Some(key) => format!("customer={CUSTOMER}&limit=2&after={key}"),
            None => format!("customer={CUSTOMER}&limit=2"),
        };
        let (status, page) = served(&gateway, &api, QUERY_PART, &query).await;
        assert_eq!(
            status, 200,
            "case paging: expected a page, got {status} with {page}"
        );
        let placed = page["placed"].as_str().unwrap_or_default().to_string();
        assert!(
            !placed.is_empty(),
            "case paging: expected a page carrying keys after {after:?}, got {page}"
        );
        walked.extend(placed.split(',').map(str::to_string));
        if page["more"] != json!(true) {
            break;
        }
        after = walked.last().cloned();
        assert!(
            walked.len() <= PLACED.len(),
            "case paging: the walk reported more keys than the partition holds, got {walked:?}"
        );
    }
    assert_eq!(
        walked.join(","),
        ASCENDING,
        "case paging: expected the whole partition in sort-key order, got {walked:?}"
    );

    // The call the role may not make is refused BY THE SERVICE, and the class the mapping
    // copies out of the refusal is the fully-qualified one that service's frontend words it
    // in — the whole of what an integration mapping and an SDK branch on.
    let (status, refused) = served(&gateway, &api, DENIED_PART, "customer=acme").await;
    assert_eq!(
        status, 400,
        "case a role that may not query: expected the status the service refused with, got \
         {status} with {refused}"
    );
    assert_eq!(
        refused,
        json!({"refused": ACCESS_DENIED_TYPE}),
        "case a role that may not query: expected the class the service named the refusal by, \
         got {refused}"
    );

    // Nothing of the page was invented: the table reports the same keys through DynamoDB's own
    // api, which is what makes the stage's answer that service's page rather than one shaped
    // like it.
    let (status, queried) = dynamodb(
        &gateway,
        "Query",
        json!({
            "TableName": TABLE,
            "KeyConditionExpression": "customer = :c",
            "ExpressionAttributeValues": {":c": {"S": CUSTOMER}},
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the owning service's own read: expected 200, got {status} with {queried}"
    );
    let held: Vec<String> = queried["Items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| item["placed"]["N"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        held.join(","),
        ASCENDING,
        "case the owning service's own read: expected {ASCENDING}, got {held:?}"
    );

    // The partition the table holds nothing for is empty THERE too, so the empty page above is
    // the table's and not a mapping that dropped the items.
    let (_, none) = dynamodb(
        &gateway,
        "Query",
        json!({
            "TableName": TABLE,
            "KeyConditionExpression": "customer = :c",
            "ExpressionAttributeValues": {":c": {"S": EMPTY_CUSTOMER}},
        }),
    )
    .await;
    assert_eq!(
        none["Count"],
        json!(0),
        "case the owning service's own read of an empty partition: expected no items, got {none}"
    );
}
