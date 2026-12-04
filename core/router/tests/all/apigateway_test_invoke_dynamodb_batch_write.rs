// SPDX-License-Identifier: CC0-1.0

//! What `TestInvokeMethod` does with a REST method whose integration is of type `AWS` and
//! whose `uri` names the BATCH write action of Amazon DynamoDB: the whole path from the
//! simulated invocation to the items in the tables, across three services on one engine.
//!
//! RULE: a simulated invocation PERFORMS the method's integration, so a method of type `AWS`
//! is served by MAKING the call its `uri` names — `Integration$uri` gives the form
//! `arn:aws:apigateway:{region}:{subdomain}:path|action/{service_api}` — with the rendered
//! `Integration$requestTemplates` as that action's request document, under the role
//! `Integration$credentials` names; the `status` and `body` the operation reports are the
//! answer that service gave, mapped through the integration response whose `selectionPattern`
//! matches it. A reported 200 therefore means the backing action RAN: every write the rendered
//! document asked for is afterwards readable through Amazon DynamoDB's own api, and a document
//! that service refused has written nothing at all.
//!
//! The rows vary what the rule generalises over: HOW MANY operations one rendered document
//! carries (one, a few, the documented maximum of a call, and one past it), WHICH KIND of
//! write it asks for (a put that stores, a delete that removes, both in one document), HOW
//! MANY tables one document addresses (one, two), WHERE each value comes from (rendered from
//! the client's payload, fixed in the template itself), and WHICH grant the integration role
//! holds (the action on every table of the account, the action on the one table's own ARN, and
//! a role holding the action on nothing).
//!
//! Only a cross-service suite can pin this: the tables and the items are DynamoDB's, the role
//! and its policies are IAM's, and the api, the method and its integration are API Gateway's,
//! so the rule is observable only where all three are mounted on one engine.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request here is signed for, and the Region the integration ARNs name.
const REGION: &str = "us-east-1";

/// The long-term key every emulator publishes, which is what these calls are signed with. The
/// signature itself is never checked: this router runs with request authentication off, as
/// every suite in this crate runs it.
const AMBIENT_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The table the batch documents write to.
const TABLE: &str = "test-invoke-batch-items";

/// A SECOND table, for the row whose one rendered document addresses two of them.
const OTHER_TABLE: &str = "test-invoke-batch-others";

/// The key schema every table here carries: the attribute each written item is addressed by.
const KEY: &str = "id";

/// The attribute each written item carries the client's own value in.
const VALUE: &str = "value";

/// The attribute every template writes a value FIXED IN THE TEMPLATE into, so a row proves
/// both halves of a rendered document: what came from the request and what the developer
/// wrote.
const SOURCE: &str = "source";

/// The value of that attribute, as the templates below spell it.
const SOURCE_VALUE: &str = "mapping-template";

/// How many put-or-delete operations ONE call of the batch action may carry: "you can only
/// request up to 25 item put or delete operations", from the action's own doc
/// (`smithy_query(query="doc",shape="BatchWriteItem")`), which the request map's `@length`
/// 1..25 states as well.
const MAX_BATCH_WRITES: usize = 25;

/// How long to wait between polls of a clock-owed transition, and the generous budget such a
/// transition is given before the suite calls it a failure. Nothing here asserts on how long a
/// transition took: the condition is polled for until it holds.
const POLL: Duration = Duration::from_millis(50);

/// See [`POLL`].
const BUDGET: Duration = Duration::from_secs(120);

/// A trust policy that lets API Gateway assume the role it is attached to. It carries none of
/// the characters that are significant in an `application/x-www-form-urlencoded` body.
const APIGATEWAY_TRUST: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
    r#""Principal":{"Service":"apigateway.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#
);

/// The action every integration here is authorized by.
const BATCH_ACTION: &str = "BatchWriteItem";

/// What one call answered.
struct Answer {
    status: u16,
    body: Bytes,
}

impl Answer {
    /// The body as text.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    /// The body as JSON, `Null` when it is neither JSON nor present.
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

/// The three services this rule spans, over ONE engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_dynamodb_dynamodb_20120810::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_apigateway_backplanecontrolservice::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={AMBIENT_KEY}/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// Dispatch one request as it arrives on the wire.
async fn dispatch(
    router: &MultiServiceRouter,
    method: &str,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Bytes,
) -> Answer {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = router
        .dispatch(builder.body(body).expect("a well-formed request"))
        .await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        body,
    }
}

/// One API Gateway control-plane call.
async fn apigw(router: &MultiServiceRouter, method: &str, path: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    dispatch(
        router,
        method,
        &format!("apigateway.{REGION}.amazonaws.com"),
        path,
        &[
            ("content-type", "application/json"),
            ("authorization", &authorization("apigateway")),
        ],
        Bytes::from(payload),
    )
    .await
}

/// One API Gateway control-plane call that has to succeed with `expected`.
async fn apigw_ok(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    expected: u16,
) -> Value {
    let answer = apigw(router, method, path, body).await;
    assert_eq!(
        answer.status,
        expected,
        "setup {case:?}: expected HTTP {expected} from {method} {path}, got {} with {:?}",
        answer.status,
        answer.text()
    );
    answer.json()
}

/// One Amazon DynamoDB call over its own `awsJson1_0` wire.
async fn ddb(router: &MultiServiceRouter, operation: &str, body: Value) -> Answer {
    dispatch(
        router,
        "POST",
        &format!("dynamodb.{REGION}.amazonaws.com"),
        "/",
        &[
            ("content-type", "application/x-amz-json-1.0"),
            ("authorization", &authorization("dynamodb")),
            ("x-amz-target", &format!("DynamoDB_20120810.{operation}")),
        ],
        Bytes::from(body.to_string()),
    )
    .await
}

/// One Amazon DynamoDB call that has to answer 200.
async fn ddb_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let answer = ddb(router, operation, body).await;
    assert_eq!(
        answer.status,
        200,
        "{case}: expected HTTP 200 from DynamoDB {operation}, got {} with {:?}",
        answer.status,
        answer.text()
    );
    answer.json()
}

/// One IAM awsQuery call that has to succeed, answering its body.
async fn iam_ok(router: &MultiServiceRouter, case: &str, body: String) -> String {
    let answer = dispatch(
        router,
        "POST",
        "iam.amazonaws.com",
        "/",
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("authorization", &authorization("iam")),
        ],
        Bytes::from(body),
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "setup {case:?}: expected HTTP 200 from IAM, got {} with {:?}",
        answer.status,
        answer.text()
    );
    answer.text()
}

/// The member `name` of a JSON object, as text.
fn member(case: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("setup {case:?}: no {name:?} in {body}"))
        .to_string()
}

/// The text of the first `<name>…</name>` element of an XML body.
fn xml_element(body: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].to_string())
}

/// One identity-based policy granting `actions` on `resource`, written with none of the
/// characters a form body treats specially.
fn policy(actions: &str, resource: &str) -> String {
    format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow","Action":[{actions}],"Resource":"{resource}"}}]}}"#
    )
}

/// One IAM role: created with [`APIGATEWAY_TRUST`] as its trust policy and `document` as its
/// one inline policy, answering its ARN.
async fn role(router: &MultiServiceRouter, name: &str, document: &str) -> String {
    let created = iam_ok(
        router,
        &format!("CreateRole({name})"),
        format!(
            "Action=CreateRole&Version=2010-05-08&RoleName={name}\
             &AssumeRolePolicyDocument={APIGATEWAY_TRUST}"
        ),
    )
    .await;
    let arn = xml_element(&created, "Arn")
        .unwrap_or_else(|| panic!("setup CreateRole({name}): no <Arn> in {created}"));
    iam_ok(
        router,
        &format!("PutRolePolicy({name})"),
        format!(
            "Action=PutRolePolicy&Version=2010-05-08&RoleName={name}\
             &PolicyName=batch-write&PolicyDocument={document}"
        ),
    )
    .await;
    arn
}

/// One table, created through DynamoDB's own API and waited for until that service first
/// reports it `ACTIVE` — a table that is not is one no call lands on.
async fn table(router: &MultiServiceRouter, name: &str) {
    ddb_ok(
        router,
        "setup CreateTable",
        "CreateTable",
        json!({
            "TableName": name,
            "KeySchema": [{ "AttributeName": KEY, "KeyType": "HASH" }],
            "AttributeDefinitions": [{ "AttributeName": KEY, "AttributeType": "S" }],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
}

/// Wait until DynamoDB reports every table in `names` `ACTIVE`.
async fn active(router: &MultiServiceRouter, names: &[&str]) {
    let deadline = Instant::now() + BUDGET;
    for name in names {
        loop {
            let described = ddb_ok(
                router,
                "setup DescribeTable",
                "DescribeTable",
                json!({ "TableName": name }),
            )
            .await;
            if described["Table"]["TableStatus"].as_str() == Some("ACTIVE") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "setup: table {name} never reported ACTIVE, last {described}"
            );
            tokio::time::sleep(POLL).await;
        }
    }
}

/// What `table` holds for `key`, read through DynamoDB's OWN api — so it says what that
/// service holds rather than what the method answered: `None` for a key holding no item, else
/// the item's `value` and `source` attributes.
async fn held(router: &MultiServiceRouter, table: &str, key: &str) -> Option<(String, String)> {
    let answered = ddb_ok(
        router,
        "GetItem",
        "GetItem",
        json!({ "TableName": table, "Key": { KEY: { "S": key } } }),
    )
    .await;
    let item = answered.get("Item")?;
    Some((
        item[VALUE]["S"].as_str().unwrap_or_default().to_string(),
        item[SOURCE]["S"].as_str().unwrap_or_default().to_string(),
    ))
}

/// One resource of the api under `parent`, answering its id.
async fn resource(router: &MultiServiceRouter, api: &str, parent: &str, part: &str) -> String {
    let created = apigw_ok(
        router,
        &format!("CreateResource({part})"),
        "POST",
        &format!("/restapis/{api}/resources/{parent}"),
        Some(json!({ "pathPart": part })),
        201,
    )
    .await;
    member(&format!("CreateResource({part})"), &created, "id")
}

/// The statuses every method here declares an integration response for: the default (no
/// pattern) for a success, and one per class of backend refusal, so what a caller sees is the
/// status the backing service answered rather than one status for every outcome.
const MAPPED_STATUSES: &[(&str, Option<&str>)] =
    &[("200", None), ("400", Some(r"4\d{2}")), ("500", Some(r"5\d{2}"))];

/// One `POST` method on a new resource `part`, whose integration is the Amazon DynamoDB batch
/// write action called with `request_template` as its request document under the role
/// `credentials`. Answers the resource id, which is what `TestInvokeMethod` addresses.
async fn batch_method(
    router: &MultiServiceRouter,
    api: &str,
    root: &str,
    part: &str,
    credentials: &str,
    request_template: &str,
) -> String {
    let resource_id = resource(router, api, root, part).await;
    apigw_ok(
        router,
        part,
        "PUT",
        &format!("/restapis/{api}/resources/{resource_id}/methods/POST"),
        Some(json!({ "authorizationType": "NONE" })),
        201,
    )
    .await;
    apigw_ok(
        router,
        part,
        "PUT",
        &format!("/restapis/{api}/resources/{resource_id}/methods/POST/integration"),
        Some(json!({
            "type": "AWS",
            // `integrationHttpMethod` travels under its `jsonName`, which is what
            // `smithy_query(query="operation",operation="PutIntegration")` reports for it.
            "httpMethod": "POST",
            "uri": format!("arn:aws:apigateway:{REGION}:dynamodb:action/{BATCH_ACTION}"),
            "credentials": credentials,
            "passthroughBehavior": "NEVER",
            "requestTemplates": { "application/json": request_template },
        })),
        201,
    )
    .await;
    for (status, pattern) in MAPPED_STATUSES {
        apigw_ok(
            router,
            part,
            "PUT",
            &format!("/restapis/{api}/resources/{resource_id}/methods/POST/responses/{status}"),
            Some(json!({})),
            201,
        )
        .await;
        let mut response = json!({ "statusCode": status });
        if let Some(pattern) = pattern {
            response["selectionPattern"] = json!(pattern);
        }
        apigw_ok(
            router,
            part,
            "PUT",
            &format!(
                "/restapis/{api}/resources/{resource_id}/methods/POST/integration/responses/{status}"
            ),
            Some(response),
            201,
        )
        .await;
    }
    resource_id
}

/// A rendered `PutRequest` document over the `items` list of the client's payload, into
/// `table`: each item's key and value come from the REQUEST, and its `source` attribute is
/// fixed in the template.
fn put_template(table: &str) -> String {
    format!(
        r#"{{"RequestItems":{{"{table}":[#foreach($item in $input.path('$.items')){{"PutRequest":{{"Item":{{"{KEY}":{{"S":"$item.id"}},"{VALUE}":{{"S":"$item.value"}},"{SOURCE}":{{"S":"{SOURCE_VALUE}"}}}}}}}}#if($foreach.hasNext),#end#end]}}}}"#
    )
}

/// A rendered document carrying BOTH kinds of write into one table: a `PutRequest` per element
/// of `items` and a `DeleteRequest` per key in `deletes`.
fn mixed_template(table: &str) -> String {
    format!(
        r#"{{"RequestItems":{{"{table}":[#foreach($item in $input.path('$.items')){{"PutRequest":{{"Item":{{"{KEY}":{{"S":"$item.id"}},"{VALUE}":{{"S":"$item.value"}},"{SOURCE}":{{"S":"{SOURCE_VALUE}"}}}}}}}},#end#foreach($gone in $input.path('$.deletes')){{"DeleteRequest":{{"Key":{{"{KEY}":{{"S":"$gone"}}}}}}}}#if($foreach.hasNext),#end#end]}}}}"#
    )
}

/// A rendered document addressing TWO tables in one call: the `items` of the payload into
/// `first` and its `others` into `second`.
fn spread_template(first: &str, second: &str) -> String {
    format!(
        r#"{{"RequestItems":{{"{first}":[#foreach($item in $input.path('$.items')){{"PutRequest":{{"Item":{{"{KEY}":{{"S":"$item.id"}},"{VALUE}":{{"S":"$item.value"}},"{SOURCE}":{{"S":"{SOURCE_VALUE}"}}}}}}}}#if($foreach.hasNext),#end#end],"{second}":[#foreach($item in $input.path('$.others')){{"PutRequest":{{"Item":{{"{KEY}":{{"S":"$item.id"}},"{VALUE}":{{"S":"$item.value"}},"{SOURCE}":{{"S":"{SOURCE_VALUE}"}}}}}}}}#if($foreach.hasNext),#end#end]}}}}"#
    )
}

/// One simulated invocation of the method on `resource_id`, carrying `payload` as the body a
/// client sent and the media type that selects the integration's request template. Answers the
/// envelope `TestInvokeMethod` models.
async fn test_invoke(
    router: &MultiServiceRouter,
    case: &str,
    api: &str,
    resource_id: &str,
    payload: &Value,
) -> Value {
    let answered = apigw(
        router,
        "POST",
        &format!("/restapis/{api}/resources/{resource_id}/methods/POST"),
        Some(json!({
            "body": payload.to_string(),
            "headers": { "Content-Type": "application/json" },
        })),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: expected the modelled HTTP 200 of TestInvokeMethod, got {} with {:?}",
        answered.status,
        answered.text()
    );
    answered.json()
}

/// The `status` member of a reported envelope.
fn reported_status(case: &str, reported: &Value) -> u64 {
    reported["status"]
        .as_u64()
        .unwrap_or_else(|| panic!("case {case:?}: expected a reported status, got {reported}"))
}

/// One payload item, as a client writes it.
fn item(id: &str, value: &str) -> Value {
    json!({ "id": id, "value": value })
}

/// The ids and values of `count` generated items of the family `family`.
fn family(family: &str, count: usize) -> Vec<(String, String)> {
    (0..count)
        .map(|n| (format!("{family}-{n}"), format!("value-{n}")))
        .collect()
}

/// Those items as the payload's `items` list.
fn payload_items(items: &[(String, String)]) -> Value {
    Value::Array(
        items
            .iter()
            .map(|(id, value)| item(id, value))
            .collect::<Vec<_>>(),
    )
}

/// What one row expects to be readable after its call.
struct Written {
    table: String,
    id: String,
    value: String,
}

/// RULE: a simulated invocation of a method whose integration is of type `AWS` MAKES the
/// action its `uri` names with the rendered request document, so a reported 200 is the backing
/// write's own answer and every operation that document asked for has landed.
#[tokio::test]
async fn every_write_a_test_invoked_batch_integration_renders_lands_in_its_table() {
    let router = emulator();
    table(&router, TABLE).await;
    table(&router, OTHER_TABLE).await;
    active(&router, &[TABLE, OTHER_TABLE]).await;

    let account = engine::emulator_account_id();
    // Two grants of the same action, which is the only thing that differs between the roles:
    // one on EVERY table of the account, one on the ONE table's own ARN — a document that
    // names no table of its own (a batch addresses the tables its own map is keyed by) is
    // covered by both.
    let on_every_table = role(
        &router,
        "batch-write-every-table",
        &policy(
            r#""dynamodb:BatchWriteItem""#,
            &format!("arn:aws:dynamodb:{REGION}:{account}:table/*"),
        ),
    )
    .await;
    let on_one_table = role(
        &router,
        "batch-write-one-table",
        &policy(
            r#""dynamodb:BatchWriteItem""#,
            &format!("arn:aws:dynamodb:{REGION}:{account}:table/{TABLE}"),
        ),
    )
    .await;

    let created = apigw_ok(
        &router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": "batch-write-integration" })),
        201,
    )
    .await;
    let api = member("CreateRestApi", &created, "id");
    let root = member("CreateRestApi", &created, "rootResourceId");

    let puts = batch_method(&router, &api, &root, "batch", &on_every_table, &put_template(TABLE))
        .await;
    let scoped = batch_method(
        &router,
        &api,
        &root,
        "scoped",
        &on_one_table,
        &put_template(TABLE),
    )
    .await;
    let mixed = batch_method(
        &router,
        &api,
        &root,
        "mixed",
        &on_every_table,
        &mixed_template(TABLE),
    )
    .await;
    let spread = batch_method(
        &router,
        &api,
        &root,
        "spread",
        &on_every_table,
        &spread_template(TABLE, OTHER_TABLE),
    )
    .await;

    // The item the mixed row DELETES, written by a row of its own first, so the delete has
    // something to remove.
    let doomed = family("doomed", 1);
    let one = family("one", 1);
    let few = family("few", 3);
    let full = family("full", MAX_BATCH_WRITES);
    let scoped_items = family("scoped", 2);
    let mixed_items = family("mixed", 2);
    let spread_first = family("spread-first", 2);
    let spread_second = family("spread-second", 1);

    /// (case, the method's resource, the payload, what must be readable, what must be gone)
    type Row = (
        &'static str,
        String,
        Value,
        Vec<Written>,
        Vec<(String, String)>,
    );
    let written = |table: &str, items: &[(String, String)]| -> Vec<Written> {
        items
            .iter()
            .map(|(id, value)| Written {
                table: table.to_string(),
                id: id.clone(),
                value: value.clone(),
            })
            .collect()
    };
    let rows: Vec<Row> = vec![
        (
            "one operation in the document",
            puts.clone(),
            json!({ "items": payload_items(&one) }),
            written(TABLE, &one),
            Vec::new(),
        ),
        (
            "the item a later row deletes",
            puts.clone(),
            json!({ "items": payload_items(&doomed) }),
            written(TABLE, &doomed),
            Vec::new(),
        ),
        (
            "a few operations in one document",
            puts.clone(),
            json!({ "items": payload_items(&few) }),
            written(TABLE, &few),
            Vec::new(),
        ),
        (
            "the documented maximum of one call",
            puts.clone(),
            json!({ "items": payload_items(&full) }),
            written(TABLE, &full),
            Vec::new(),
        ),
        (
            "a role granted the action on the one table's own ARN",
            scoped.clone(),
            json!({ "items": payload_items(&scoped_items) }),
            written(TABLE, &scoped_items),
            Vec::new(),
        ),
        (
            "a put and a delete in one document",
            mixed.clone(),
            json!({
                "items": payload_items(&mixed_items),
                "deletes": [doomed[0].0.clone()],
            }),
            written(TABLE, &mixed_items),
            vec![(TABLE.to_string(), doomed[0].0.clone())],
        ),
        (
            "two tables addressed by one document",
            spread.clone(),
            json!({
                "items": payload_items(&spread_first),
                "others": payload_items(&spread_second),
            }),
            written(TABLE, &spread_first)
                .into_iter()
                .chain(written(OTHER_TABLE, &spread_second))
                .collect(),
            Vec::new(),
        ),
    ];

    for (case, resource_id, payload, expected, gone) in rows {
        let reported = test_invoke(&router, case, &api, &resource_id, &payload).await;
        let status = reported_status(case, &reported);
        assert_eq!(
            status, 200,
            "case {case:?}: expected the simulated invocation to report the backing write's own \
             200, got {reported}"
        );
        // The reported body is the action's OWN answer, mapped by the default integration
        // response: a batch that got everything done hands back no residue.
        let body: Value = serde_json::from_str(reported["body"].as_str().unwrap_or_default())
            .unwrap_or(Value::Null);
        assert_eq!(
            body["UnprocessedItems"],
            json!({}),
            "case {case:?}: expected the action's answer to report no unprocessed request, got \
             {body}"
        );
        for Written { table, id, value } in &expected {
            let actual = held(&router, table, id).await;
            assert_eq!(
                actual,
                Some((value.clone(), SOURCE_VALUE.to_string())),
                "case {case:?}: expected {table}/{id} to hold the rendered item, got {actual:?}"
            );
        }
        for (table, id) in &gone {
            let actual = held(&router, table, id).await;
            assert!(
                actual.is_none(),
                "case {case:?}: expected the rendered delete to remove {table}/{id}, got \
                 {actual:?}"
            );
        }
    }
}

/// RULE (the same one, from the other side): the reported status is what the backing service
/// ANSWERED, so a document that service refused — one asking for more operations than a call
/// may carry — and a call the integration's role may not make are both reported as the refusal
/// they are, and neither has written anything.
#[tokio::test]
async fn a_refused_batch_integration_reports_the_refusal_and_writes_nothing() {
    let router = emulator();
    table(&router, TABLE).await;
    active(&router, &[TABLE]).await;

    let account = engine::emulator_account_id();
    let on_every_table = role(
        &router,
        "batch-write-refusal-allowed",
        &policy(
            r#""dynamodb:BatchWriteItem""#,
            &format!("arn:aws:dynamodb:{REGION}:{account}:table/*"),
        ),
    )
    .await;
    // The same table, the same trust, and a grant that names ANOTHER action: a role holding
    // the batch write action on nothing at all.
    let without_the_action = role(
        &router,
        "batch-write-refusal-withheld",
        &policy(
            r#""dynamodb:GetItem""#,
            &format!("arn:aws:dynamodb:{REGION}:{account}:table/*"),
        ),
    )
    .await;

    let created = apigw_ok(
        &router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": "batch-write-refusals" })),
        201,
    )
    .await;
    let api = member("CreateRestApi", &created, "id");
    let root = member("CreateRestApi", &created, "rootResourceId");

    let allowed = batch_method(
        &router,
        &api,
        &root,
        "allowed",
        &on_every_table,
        &put_template(TABLE),
    )
    .await;
    let withheld = batch_method(
        &router,
        &api,
        &root,
        "withheld",
        &without_the_action,
        &put_template(TABLE),
    )
    .await;

    let past_bound = family("past-bound", MAX_BATCH_WRITES + 1);
    let ungranted = family("ungranted", 2);

    /// (case, the method's resource, the payload, the items that must not exist)
    type Row = (&'static str, String, Value, Vec<(String, String)>);
    let rows: Vec<Row> = vec![
        (
            "one operation past the documented maximum of a call",
            allowed,
            json!({ "items": payload_items(&past_bound) }),
            past_bound.clone(),
        ),
        (
            "a role holding the action on no table",
            withheld,
            json!({ "items": payload_items(&ungranted) }),
            ungranted.clone(),
        ),
    ];

    for (case, resource_id, payload, must_be_absent) in rows {
        let reported = test_invoke(&router, case, &api, &resource_id, &payload).await;
        let status = reported_status(case, &reported);
        assert_eq!(
            status, 400,
            "case {case:?}: expected the refusal's own status to be reported, got {reported}"
        );
        for (id, _) in &must_be_absent {
            let actual = held(&router, TABLE, id).await;
            assert!(
                actual.is_none(),
                "case {case:?}: expected a refused document to write nothing, yet {TABLE}/{id} \
                 holds {actual:?}"
            );
        }
    }
}
