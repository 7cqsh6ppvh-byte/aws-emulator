// SPDX-License-Identifier: CC0-1.0

//! The VERB an API Gateway `AWS` integration makes its backend request with, and what the
//! stream api's endpoint dispatches on it.
//!
//! RULE, in two halves that only meet here:
//!
//! * an `AWS` integration's backend request is made with the verb the integration DECLARES.
//!   `Integration$httpMethod` "specifies the integration's HTTP method type"
//!   (`smithy_query(query="doc", shape="Integration", member="httpMethod")`, the member
//!   `PutIntegration$integrationHttpMethod` writes), so the verb is a property of the
//!   integration: it travels to the addressed api unchanged, whatever verb the CLIENT called
//!   the method with, and what that api serves on it is that api's own decision;
//! * the stream api's endpoint dispatches its whole API on ONE method. Its model declares the
//!   `awsJson1_1` protocol alone and binds no HTTP method per operation
//!   (`smithy_query(query="service_info")` and `smithy_query(query="operation",
//!   operation="PutRecords")`), so every operation is named out of band in `X-Amz-Target` over
//!   a POST at the service root. A request arriving on any other verb names no route at that
//!   endpoint: it is answered with the fixed element [`UNKNOWN_OPERATION_BODY`] under a 4xx —
//!   nothing of the request, nothing of any stream — and NO operation runs for it, so a write
//!   sent that way lands nothing.
//!
//! Together they decide what a developer who mis-declares the integration's verb sees: the
//! stage relays the endpoint's refusal through the integration response whose
//! `selectionPattern` matches the 4xx class, and the record is never written. The twin
//! integration declaring the verb the endpoint dispatches on, on the same stream and the same
//! role, writes normally.
//!
//! Only a cross-service suite can pin this: the verb is API Gateway's to send, the refusal is
//! the stream api's to give, and the role the call is made under is IAM's, so the rule is
//! observable only where all three are mounted on one engine.
//!
//! The rows vary what the rule generalises over: the backend verb (the one the endpoint
//! dispatches on, a replace, a read, a remove and a patch verb), the ACTION the `uri` names (a
//! single-record write, a batch write), and the verb the CLIENT called the method with — which
//! the backend verb is independent of.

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

/// The stream the stage's rows address.
const STREAM: &str = "backend-verb-orders";

/// The stream the endpoint is addressed on its own wire for, so the two tests share no state.
const DIRECT_STREAM: &str = "backend-verb-direct";

/// The stage the api is deployed to.
const STAGE: &str = "live";

/// The service shape an `awsJson1_1` `X-Amz-Target` names an operation of the stream api under
/// (`smithy_query(query="service_info")` on that model).
const KINESIS_TARGET_PREFIX: &str = "Kinesis_20131202";

/// The media type that protocol carries.
const KINESIS_MEDIA_TYPE: &str = "application/x-amz-json-1.1";

/// The whole body the endpoint answers a request it dispatches no route for with: an empty
/// element naming the fault, with one trailing newline. It is FIXED text — no message, no
/// error code member, nothing of the request or of any stream in it.
const UNKNOWN_OPERATION_BODY: &str = "<UnknownOperationException/>\n";

/// The status that answer carries on the stream api's own wire: a route the endpoint binds
/// nothing for, which is the 4xx class the stage's patterned integration response selects on.
const UNROUTED_STATUS: u16 = 404;

/// A trust policy that lets API Gateway assume the role it is attached to. It carries none of
/// the characters that are significant in an `application/x-www-form-urlencoded` body.
const APIGATEWAY_TRUST: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
    r#""Principal":{"Service":"apigateway.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#
);

/// The actions the integration role here is granted, on the stream the rows address.
const STREAM_ACTIONS: &str = r#""kinesis:PutRecord","kinesis:PutRecords""#;

/// How long to wait between polls of a clock-owed transition, and the generous budget such a
/// transition is given before the suite calls it a failure. Nothing here asserts on how long a
/// transition took: the condition is polled for until it holds.
const POLL: Duration = Duration::from_millis(50);

/// See [`POLL`].
const BUDGET: Duration = Duration::from_secs(120);

/// The status the api maps the 4xx class onto, as `IntegrationResponse$statusCode` carries it
/// and as the method response declares it.
const MAPPED_REFUSAL_STATUS: u16 = 400;

/// See [`MAPPED_REFUSAL_STATUS`].
const MAPPED_REFUSAL_STATUS_CODE: &str = "400";

/// The pattern that integration response selects a backend answer of the 4xx class by.
const REFUSAL_SELECTION_PATTERN: &str = r"4\d{2}";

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
        service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(Arc::clone(&engine)),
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

/// One API Gateway control-plane call that has to answer `expected`.
async fn apigw_ok(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    expected: u16,
) -> Value {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let answer = dispatch(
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
    .await;
    assert_eq!(
        answer.status,
        expected,
        "setup {case:?}: expected HTTP {expected} from {method} {path}, got {} with {:?}",
        answer.status,
        answer.text()
    );
    answer.json()
}

/// One call of the stream api over its own wire, with the verb `method`.
async fn kinesis_with(
    router: &MultiServiceRouter,
    method: &str,
    operation: &str,
    body: Value,
) -> Answer {
    dispatch(
        router,
        method,
        &format!("kinesis.{REGION}.amazonaws.com"),
        "/",
        &[
            ("content-type", KINESIS_MEDIA_TYPE),
            ("authorization", &authorization("kinesis")),
            (
                "x-amz-target",
                &format!("{KINESIS_TARGET_PREFIX}.{operation}"),
            ),
        ],
        Bytes::from(body.to_string()),
    )
    .await
}

/// One call of the stream api, on the verb its API is dispatched on, that has to answer 200.
async fn kinesis_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: Value,
) -> Value {
    let answer = kinesis_with(router, "POST", operation, body).await;
    assert_eq!(
        answer.status,
        200,
        "setup {case:?}: expected HTTP 200 from {operation}, got {} with {:?}",
        answer.status,
        answer.text()
    );
    answer.json()
}

/// One request to the api's own invoke endpoint — the host
/// `{rest-api-id}.execute-api.{region}.amazonaws.com` — carrying no credential at all, as a
/// client of a public method sends it.
async fn invoke(
    router: &MultiServiceRouter,
    api: &str,
    method: &str,
    path: &str,
    body: &str,
) -> Answer {
    dispatch(
        router,
        method,
        &format!("{api}.execute-api.{REGION}.amazonaws.com"),
        &format!("/{STAGE}{path}"),
        &[("content-type", "application/json")],
        Bytes::from(body.to_string()),
    )
    .await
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

/// One IAM `awsQuery` call that has to succeed, answering its body.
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

/// One IAM role, created with `trust` as its trust policy and `document` as its one inline
/// policy, answering its ARN.
async fn role(router: &MultiServiceRouter, name: &str, trust: &str, document: &str) -> String {
    let created = iam_ok(
        router,
        &format!("CreateRole({name})"),
        format!(
            "Action=CreateRole&Version=2010-05-08&RoleName={name}\
             &AssumeRolePolicyDocument={trust}"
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
             &PolicyName=backend-verb&PolicyDocument={document}"
        ),
    )
    .await;
    arn
}

/// The ARN of the stream `name` in this account and Region, as that api's `StreamARN` pattern
/// states one (`^arn:aws.*:kinesis:.*:\d{12}:stream/\S+$`).
fn stream_arn(name: &str) -> String {
    format!(
        "arn:aws:kinesis:{REGION}:{account}:stream/{name}",
        account = engine::emulator_account_id()
    )
}

/// One stream, created through the stream api's OWN `CreateStream` and waited for until that
/// service first reports it `ACTIVE` — a stream that is not is one no write lands on.
async fn stream(router: &MultiServiceRouter, name: &str) {
    kinesis_ok(
        router,
        "CreateStream",
        "CreateStream",
        json!({ "StreamName": name, "ShardCount": 1 }),
    )
    .await;
    let deadline = Instant::now() + BUDGET;
    loop {
        let described = kinesis_ok(
            router,
            "DescribeStreamSummary",
            "DescribeStreamSummary",
            json!({ "StreamName": name }),
        )
        .await;
        if described["StreamDescriptionSummary"]["StreamStatus"].as_str() == Some("ACTIVE") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the stream {name:?} never reported ACTIVE, last {described}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Every record the stream holds on its one shard, read through the stream api's OWN
/// `GetShardIterator`/`GetRecords` — so what this answers is what that service holds rather
/// than what any stage said.
async fn records_on(router: &MultiServiceRouter, name: &str) -> Vec<Value> {
    let shards = kinesis_ok(
        router,
        "ListShards",
        "ListShards",
        json!({ "StreamName": name }),
    )
    .await;
    let shard = member("ListShards", &shards["Shards"][0], "ShardId");
    let iterator = kinesis_ok(
        router,
        "GetShardIterator",
        "GetShardIterator",
        json!({
            "StreamName": name,
            "ShardId": shard,
            "ShardIteratorType": "TRIM_HORIZON",
        }),
    )
    .await;
    let read = kinesis_ok(
        router,
        "GetRecords",
        "GetRecords",
        json!({ "ShardIterator": member("GetShardIterator", &iterator, "ShardIterator") }),
    )
    .await;
    read["Records"].as_array().cloned().unwrap_or_default()
}

/// One row: a method of the api whose `AWS` integration names one action of the stream api,
/// declaring one backend verb for it.
struct Row {
    case: &'static str,
    /// The path part the method is reached at, which is also the `PartitionKey` its template
    /// writes — one per row, so each row's record is told apart on the shard.
    path_part: &'static str,
    /// The verb the METHOD is declared on, which is the verb the client calls it with.
    method_verb: &'static str,
    /// The verb the INTEGRATION declares for its backend request.
    backend_verb: &'static str,
    /// The operation the `action` form of the `uri` names.
    action: &'static str,
    /// What the client must be answered.
    expected: Expected,
}

/// What a row's client is answered.
#[derive(PartialEq, Eq)]
enum Expected {
    /// The single-record write's own answer, passed through: a shard and a sequence number.
    Written,
    /// The batch write's answer, passed through: the shard of its one entry.
    Batched,
    /// The endpoint's refusal of a verb it dispatches nothing on, relayed through the api's
    /// mapping of the 4xx class.
    Refused,
}

const ROWS: &[Row] = &[
    Row {
        case: "a batch write backed by the verb the endpoint dispatches its API on",
        path_part: "batch-post",
        method_verb: "POST",
        backend_verb: "POST",
        action: "PutRecords",
        expected: Expected::Batched,
    },
    Row {
        case: "the same batch write backed by a replace verb, which that endpoint dispatches \
               nothing on",
        path_part: "batch-put",
        method_verb: "POST",
        backend_verb: "PUT",
        action: "PutRecords",
        expected: Expected::Refused,
    },
    Row {
        case: "a single-record write backed by a read verb",
        path_part: "record-get",
        method_verb: "POST",
        backend_verb: "GET",
        action: "PutRecord",
        expected: Expected::Refused,
    },
    Row {
        case: "a single-record write backed by a remove verb",
        path_part: "record-delete",
        method_verb: "POST",
        backend_verb: "DELETE",
        action: "PutRecord",
        expected: Expected::Refused,
    },
    Row {
        case: "a single-record write backed by a patch verb",
        path_part: "record-patch",
        method_verb: "POST",
        backend_verb: "PATCH",
        action: "PutRecord",
        expected: Expected::Refused,
    },
    Row {
        case: "a client calling with another verb, backed by the one the endpoint dispatches \
               on, which writes whatever the client's verb is",
        path_part: "client-put-backed-post",
        method_verb: "PUT",
        backend_verb: "POST",
        action: "PutRecord",
        expected: Expected::Written,
    },
    Row {
        case: "the same client verb carried onto the backend, where it names no route",
        path_part: "client-put-backed-put",
        method_verb: "PUT",
        backend_verb: "PUT",
        action: "PutRecord",
        expected: Expected::Refused,
    },
];

/// The request template a row's integration renders as the action's input document: the stream
/// every row addresses, the row's own partition key, and the client's payload in the blob
/// member — base64, which is how a JSON protocol carries a blob.
fn request_template(row: &Row) -> String {
    let key = row.path_part;
    match row.action {
        "PutRecords" => format!(
            r#"{{"StreamName":"{STREAM}","Records":[{{"Data":"$util.base64Encode($input.body)","PartitionKey":"{key}"}}]}}"#
        ),
        _ => format!(
            r#"{{"StreamName":"{STREAM}","PartitionKey":"{key}","Data":"$util.base64Encode($input.body)"}}"#
        ),
    }
}

/// Stand one row's method up: the method, its `AWS` integration declaring the row's backend
/// verb, and the two integration responses that map what the backend answers — the DEFAULT
/// one, which a success is mapped through, and the one selecting the 4xx class. Neither
/// declares a response template, so what the caller reads is the bytes the backend sent.
async fn given_method(router: &MultiServiceRouter, api: &str, root: &str, row: &Row, role: &str) {
    let created = apigw_ok(
        router,
        row.case,
        "POST",
        &format!("/restapis/{api}/resources/{root}"),
        Some(json!({ "pathPart": row.path_part })),
        201,
    )
    .await;
    let resource = member(row.case, &created, "id");
    let verb = row.method_verb;
    apigw_ok(
        router,
        row.case,
        "PUT",
        &format!("/restapis/{api}/resources/{resource}/methods/{verb}"),
        Some(json!({ "authorizationType": "NONE" })),
        201,
    )
    .await;
    apigw_ok(
        router,
        row.case,
        "PUT",
        &format!("/restapis/{api}/resources/{resource}/methods/{verb}/integration"),
        Some(json!({
            "type": "AWS",
            // `integrationHttpMethod` travels under its `jsonName`, which is what
            // `smithy_query(query="operation", operation="PutIntegration")` reports.
            "httpMethod": row.backend_verb,
            "uri": format!("arn:aws:apigateway:{REGION}:kinesis:action/{}", row.action),
            "credentials": role,
            "passthroughBehavior": "NEVER",
            "requestTemplates": { "application/json": request_template(row) },
        })),
        201,
    )
    .await;
    for (status, pattern) in [
        ("200", None),
        (
            MAPPED_REFUSAL_STATUS_CODE,
            Some(REFUSAL_SELECTION_PATTERN),
        ),
    ] {
        apigw_ok(
            router,
            row.case,
            "PUT",
            &format!("/restapis/{api}/resources/{resource}/methods/{verb}/responses/{status}"),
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
            row.case,
            "PUT",
            &format!(
                "/restapis/{api}/resources/{resource}/methods/{verb}/integration/responses/{status}"
            ),
            Some(response),
            201,
        )
        .await;
    }
}

#[tokio::test]
async fn an_aws_integration_calls_its_backend_with_the_verb_it_declares() {
    let router = emulator();
    stream(&router, STREAM).await;
    let granted = role(
        &router,
        "kinesis-backend-verb",
        APIGATEWAY_TRUST,
        &policy(STREAM_ACTIONS, &stream_arn(STREAM)),
    )
    .await;

    let created = apigw_ok(
        &router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": "kinesis-backend-verb" })),
        201,
    )
    .await;
    let api = member("CreateRestApi", &created, "id");
    let root = member("CreateRestApi", &created, "rootResourceId");
    for row in ROWS {
        given_method(&router, &api, &root, row, &granted).await;
    }
    apigw_ok(
        &router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    )
    .await;

    for row in ROWS {
        let case = row.case;
        let sent = format!(r#"{{"order":"{}"}}"#, row.path_part);
        let answered = invoke(
            &router,
            &api,
            row.method_verb,
            &format!("/{}", row.path_part),
            &sent,
        )
        .await;
        let body = answered.json();
        match row.expected {
            Expected::Written => {
                assert_eq!(
                    answered.status,
                    200,
                    "case {case:?}: expected HTTP 200 for a write the endpoint dispatches, got \
                     {} with {:?}",
                    answered.status,
                    answered.text()
                );
                let shard = body["ShardId"].as_str().unwrap_or_default();
                let sequence = body["SequenceNumber"].as_str().unwrap_or_default();
                assert!(
                    !shard.is_empty() && !sequence.is_empty(),
                    "case {case:?}: expected the shard and sequence number the service \
                     answered, got {body:?}"
                );
                // `PutRecordOutput$SequenceNumber` is `^(0|([1-9]\d{0,128}))$`
                // (`smithy_query(query="operation", operation="PutRecord")`).
                assert!(
                    sequence.chars().all(|digit| digit.is_ascii_digit())
                        && (sequence == "0" || !sequence.starts_with('0')),
                    "case {case:?}: expected a sequence number of the modelled form, got \
                     {sequence:?}"
                );
            }
            Expected::Batched => {
                assert_eq!(
                    answered.status,
                    200,
                    "case {case:?}: expected HTTP 200 for a batch the endpoint dispatches, got \
                     {} with {:?}",
                    answered.status,
                    answered.text()
                );
                assert!(
                    !body["Records"][0]["ShardId"]
                        .as_str()
                        .unwrap_or_default()
                        .is_empty(),
                    "case {case:?}: expected the shard the batch's entry was written to, got \
                     {body:?}"
                );
            }
            Expected::Refused => {
                assert_eq!(
                    answered.status,
                    MAPPED_REFUSAL_STATUS,
                    "case {case:?}: expected the status the api maps the backend's 4xx class \
                     onto, got {} with {:?}",
                    answered.status,
                    answered.text()
                );
                assert_eq!(
                    answered.text(),
                    UNKNOWN_OPERATION_BODY,
                    "case {case:?}: expected the endpoint's own refusal of a verb it \
                     dispatches nothing on, relayed as it was sent, got {:?}",
                    answered.text()
                );
            }
        }
    }

    // The writes reached the STREAM, and only the ones the endpoint dispatched: every row
    // answered a success put exactly one record under its own partition key, and no row whose
    // backend verb named no route put any — read back through the stream api's own reader,
    // which is what makes the writes real ones rather than answers shaped like them.
    let held = records_on(&router, STREAM).await;
    let expected: Vec<&Row> = ROWS
        .iter()
        .filter(|row| row.expected != Expected::Refused)
        .collect();
    assert_eq!(
        held.len(),
        expected.len(),
        "expected one record per row the endpoint dispatched ({:?}), got {held:?}",
        expected.iter().map(|row| row.path_part).collect::<Vec<_>>()
    );
    for (record, row) in held.iter().zip(expected) {
        let case = row.case;
        assert_eq!(
            record["PartitionKey"].as_str().unwrap_or_default(),
            row.path_part,
            "case {case:?}: expected the partition key the template wrote, got {record:?}"
        );
    }
}

#[tokio::test]
async fn the_stream_endpoint_dispatches_its_api_on_one_method_alone() {
    let router = emulator();
    stream(&router, DIRECT_STREAM).await;

    // One write on the verb the API is dispatched on, which is the control: the same target,
    // the same document and the same stream as every row below.
    let written = kinesis_with(
        &router,
        "POST",
        "PutRecord",
        json!({
            "StreamName": DIRECT_STREAM,
            "PartitionKey": "dispatched",
            "Data": "ZGlzcGF0Y2hlZA==",
        }),
    )
    .await;
    assert_eq!(
        written.status,
        200,
        "the verb this API is dispatched on must reach the operation, got {} with {:?}",
        written.status,
        written.text()
    );

    // The rows vary the verb alone: a read, a replace, a remove, a patch, a metadata and an
    // options verb, plus the dispatched method spelled in another case, which is another
    // method.
    let verbs = [
        ("a read verb", "GET"),
        ("a replace verb", "PUT"),
        ("a remove verb", "DELETE"),
        ("a patch verb", "PATCH"),
        ("a metadata verb", "HEAD"),
        ("an options verb", "OPTIONS"),
        (
            "the dispatched method spelled in lower case, which is another method",
            "post",
        ),
    ];
    for (case, verb) in verbs {
        let answered = kinesis_with(
            &router,
            verb,
            "PutRecord",
            json!({
                "StreamName": DIRECT_STREAM,
                "PartitionKey": case,
                "Data": "bmV2ZXI=",
            }),
        )
        .await;
        assert_eq!(
            answered.status, UNROUTED_STATUS,
            "case {case:?}: expected the status a route this endpoint binds nothing for is \
             answered with, got {} with {:?}",
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.text(),
            UNKNOWN_OPERATION_BODY,
            "case {case:?}: expected the bare element naming the fault, got {:?}",
            answered.text()
        );
    }

    // No operation ran for any of them: the shard holds the one record the dispatched verb
    // wrote and nothing else.
    let held = records_on(&router, DIRECT_STREAM).await;
    assert_eq!(
        held.len(),
        1,
        "expected the stream to hold only the record the dispatched verb wrote, got {held:?}"
    );
    assert_eq!(
        held[0]["PartitionKey"].as_str().unwrap_or_default(),
        "dispatched",
        "expected the record the dispatched write put, got {:?}",
        held[0]
    );
}
