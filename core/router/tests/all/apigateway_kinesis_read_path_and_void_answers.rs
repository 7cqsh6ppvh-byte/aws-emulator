// SPDX-License-Identifier: CC0-1.0

//! The READ PATH of an API Gateway `AWS` integration to AMAZON KINESIS DATA STREAMS, and the
//! BODY that api answers an operation that has no output with.
//!
//! Three rules meet here, each observable only where API Gateway, the stream api and IAM are
//! mounted on one engine — the role and its policies are IAM's, the stream and its records are
//! the stream api's, and the api, the stage and the integration are API Gateway's:
//!
//! * an `AWS` integration's call is authorized ON THE RESOURCE THE CALL'S OWN REQUEST NAMES.
//!   Where the request names none — a batch, an account-wide action, or an operation whose
//!   input identifies its resource only through an opaque token the service itself minted, as
//!   `GetRecords` identifies a shard by the iterator `GetShardIterator` handed out — the only
//!   ARN this plane can state is the api's type-scoped wildcard standing in for every resource
//!   of the account, which no grant written on ONE resource covers; such a call is admitted
//!   when the role's policies allow the ACTION at all and the service it is made to decides the
//!   rest, and refused only where no readable grant allows that action. So a role granted a
//!   read on a stream can read it through the stage, and a role granted only a write on the
//!   same stream is refused the read, in the refusal that api words.
//! * because the call is admitted, the SERVICE's own input validation is what a malformed
//!   integration request meets: a `CreateStream` request whose document omits the required
//!   stream name is refused by the stream api, in its own `ValidationException`, rather than
//!   pre-empted by an authorization refusal.
//! * an operation of the stream api whose modelled output declares NO MEMBER answers with an
//!   EMPTY body rather than with the empty JSON object a members-less output structure renders
//!   as, and the stage relays that empty body to its own caller.
//!
//! The fourth check is the stage's own account of the call: `TestInvokeMethod`'s execution log
//! states the HEADERS the integration request carried to the service — the media type an
//! `awsJson1_1` call travels under and the `X-Amz-Target` naming the operation — which is how a
//! developer reads what an AWS integration really sent.
//!
//! The rows vary what each rule generalises over: whether the integration request's document
//! names its resource by name or names none at all, which action it names (a read of a shard, a
//! shard iterator, an account-wide listing, a single-record write, a create, a removal),
//! WHICH grant the role carries (the action itself, the action through the service's own
//! wildcard, another action on the same stream), and — for the body rule — whether the
//! operation models output members.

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

/// The stage every api here is deployed to.
const STAGE: &str = "live";

/// The service shape an `awsJson1_1` `X-Amz-Target` names an operation of the stream api under
/// (`smithy_query(query="service_info")` on that model).
const KINESIS_TARGET_PREFIX: &str = "Kinesis_20131202";

/// The media type that protocol carries.
const KINESIS_MEDIA_TYPE: &str = "application/x-amz-json-1.1";

/// A trust policy that lets API Gateway assume the role it is attached to. It carries none of
/// the characters that are significant in an `application/x-www-form-urlencoded` body.
const APIGATEWAY_TRUST: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
    r#""Principal":{"Service":"apigateway.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#
);

/// How long to wait between polls of a clock-owed transition, and the generous budget such a
/// transition is given before the suite calls it a failure. Nothing here asserts on how long a
/// transition took: the condition is polled for until it holds.
const POLL: Duration = Duration::from_millis(50);

/// See [`POLL`].
const BUDGET: Duration = Duration::from_secs(120);

/// The status the api maps the 4xx class onto, as `IntegrationResponse$statusCode` carries it
/// and as the method response declares it, so a refusal the service answered reaches the
/// caller as a refusal rather than through the api's default response.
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

/// The three services these rules span, over ONE engine.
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

/// One call of the stream api over its own wire, on the verb its API is dispatched on.
async fn kinesis(router: &MultiServiceRouter, operation: &str, body: Value) -> Answer {
    dispatch(
        router,
        "POST",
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

/// One call of the stream api that has to answer 200.
///
/// A shard admits five `GetShardIterator` transactions a second ("GetShardIterator has a limit
/// of five transactions per second per account per open shard"), and a case that drives many
/// of a row's calls against one shard asks for more than that: the rate's refusal is a LOOK
/// AGAIN for the condition of the rate refilling, never a duration this case measures.
async fn kinesis_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let answer = kinesis(router, operation, body.clone()).await;
        if answer.status == 200 {
            return answer.json();
        }
        let text = answer.text();
        assert!(
            text.contains("ProvisionedThroughputExceededException")
                && std::time::Instant::now() < deadline,
            "setup {case:?}: expected HTTP 200 from {operation}, got {} with {text:?}",
            answer.status
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

/// One request to the api's own invoke endpoint — the host
/// `{rest-api-id}.execute-api.{region}.amazonaws.com` — carrying no credential at all, as a
/// client of a public method sends it.
async fn invoke(
    router: &MultiServiceRouter,
    api: &str,
    method: &str,
    path: &str,
    body: &Value,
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

/// One IAM role, created with [`APIGATEWAY_TRUST`] as its trust policy and `document` as its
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
             &PolicyName=kinesis-read-path&PolicyDocument={document}"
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

/// Poll the stream api's own `DescribeStreamSummary` until it reports `name` `ACTIVE`, which is
/// the documented way to wait for a create: "You can use DescribeStreamSummary to check the
/// stream status" (`CreateStream`). Nothing is asserted about how long that took.
async fn poll_until_active(router: &MultiServiceRouter, case: &str, name: &str) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let described =
            kinesis_ok(router, case, "DescribeStreamSummary", json!({"StreamName": name})).await;
        let status = described["StreamDescriptionSummary"]["StreamStatus"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if status == "ACTIVE" {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stream {name:?} stayed {status:?}, never ACTIVE: {described}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// One stream of one shard, created through the stream api's own `CreateStream` and waited for
/// until that service first reports it `ACTIVE` — a stream that is not is one no write lands
/// on.
async fn given_stream(router: &MultiServiceRouter, name: &str) {
    kinesis_ok(
        router,
        "CreateStream",
        "CreateStream",
        json!({ "StreamName": name, "ShardCount": 1 }),
    )
    .await;
    poll_until_active(router, "CreateStream", name).await;
}

/// A fresh iterator over the one shard of `name`, from the TRIM_HORIZON: the opaque token the
/// service mints, which is the only thing a `GetRecords` document carries about the shard it
/// reads.
async fn shard_iterator(router: &MultiServiceRouter, name: &str) -> String {
    let shard = only_shard(router, name).await;
    let answered = kinesis_ok(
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
    member("GetShardIterator", &answered, "ShardIterator")
}

/// The one shard id of the stream `name`.
async fn only_shard(router: &MultiServiceRouter, name: &str) -> String {
    let shards = kinesis_ok(router, "ListShards", "ListShards", json!({"StreamName": name})).await;
    member("ListShards", &shards["Shards"][0], "ShardId")
}

/// One method to stand up: where it is reached, which action of the stream api its `AWS`
/// integration names, the request template that IS that action's input document, and the role
/// the call is made under.
struct Method<'a> {
    case: &'a str,
    api: &'a str,
    root: &'a str,
    path_part: &'a str,
    verb: &'a str,
    action: &'a str,
    template: String,
    role: &'a str,
}

/// Stand one method up, answering the id of the resource it is on: the method on its verb at
/// its path part, its `AWS` integration naming its action under its role, and the two
/// integration responses that map what the backend answers — the DEFAULT one, which a success
/// is mapped through, and the one selecting the 4xx class. Neither declares a response
/// template, so what the caller reads is the bytes the backend sent.
async fn given_method(router: &MultiServiceRouter, method: &Method<'_>) -> String {
    let Method {
        case,
        api,
        root,
        path_part,
        verb,
        action,
        template,
        role,
    } = method;
    let created = apigw_ok(
        router,
        case,
        "POST",
        &format!("/restapis/{api}/resources/{root}"),
        Some(json!({ "pathPart": path_part })),
        201,
    )
    .await;
    let resource = member(case, &created, "id");
    apigw_ok(
        router,
        case,
        "PUT",
        &format!("/restapis/{api}/resources/{resource}/methods/{verb}"),
        Some(json!({ "authorizationType": "NONE" })),
        201,
    )
    .await;
    apigw_ok(
        router,
        case,
        "PUT",
        &format!("/restapis/{api}/resources/{resource}/methods/{verb}/integration"),
        Some(json!({
            "type": "AWS",
            // `integrationHttpMethod` travels under its `jsonName`, which is what
            // `smithy_query(query="operation", operation="PutIntegration")` reports; the
            // stream api dispatches its whole API on POST.
            "httpMethod": "POST",
            "uri": format!("arn:aws:apigateway:{REGION}:kinesis:action/{action}"),
            "credentials": role,
            "passthroughBehavior": "NEVER",
            "requestTemplates": { "application/json": template },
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
            case,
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
            case,
            "PUT",
            &format!(
                "/restapis/{api}/resources/{resource}/methods/{verb}/integration/responses/{status}"
            ),
            Some(response),
            201,
        )
        .await;
    }
    resource
}

/// One api with a root resource, answering its id and its root resource id.
async fn given_api(router: &MultiServiceRouter, name: &str) -> (String, String) {
    let created = apigw_ok(
        router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": name })),
        201,
    )
    .await;
    (
        member("CreateRestApi", &created, "id"),
        member("CreateRestApi", &created, "rootResourceId"),
    )
}

/// Deploy `api` to [`STAGE`].
async fn given_stage(router: &MultiServiceRouter, api: &str) {
    apigw_ok(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    )
    .await;
}

/// The data of every record a `GetRecords` answer carries, decoded from the base64 a JSON
/// protocol carries a blob as.
fn record_data(case: &str, answered: &Value) -> Vec<String> {
    answered["Records"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no Records list in {answered}"))
        .iter()
        .map(|record| {
            let encoded = record["Data"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no Data in {record}"));
            let decoded = ::aws_smithy_types::base64::decode(encoded).unwrap_or_else(|error| {
                panic!("case {case:?}: Data {encoded:?} is not base64: {error}")
            });
            String::from_utf8_lossy(&decoded).to_string()
        })
        .collect()
}

/// WHICH grant the role of a row carries.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RowRole {
    /// The read actions themselves, on the one stream the rows address.
    Reader,
    /// Every action of the service, through its own wildcard, on that same stream.
    Wildcard,
    /// A write on that stream and nothing else, so no readable grant allows a read.
    Writer,
}

/// What the client of a row must be answered.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The records the stream holds, read through the iterator the client carried.
    Records,
    /// A shard iterator the service minted.
    Iterator,
    /// The account's stream names.
    Listed,
    /// The stream api's own authorization refusal, relayed through the api's mapping of the
    /// 4xx class.
    Denied,
    /// The stream api's own refusal of a document that omits a required member.
    ServiceValidation,
}

/// One row: a method whose `AWS` integration names one action of the stream api, under one of
/// the roles above.
struct Row {
    case: &'static str,
    path_part: &'static str,
    action: &'static str,
    /// The request template, which IS the action's input document. `{stream}` is replaced with
    /// the stream the rows address.
    template: &'static str,
    role: RowRole,
    expected: Expected,
}

const ROWS: &[Row] = &[
    Row {
        case: "a read whose document names the stream by name",
        path_part: "iterator",
        action: "GetShardIterator",
        template: r#"{"StreamName":"{stream}","ShardId":$input.json('$.shard'),"ShardIteratorType":"TRIM_HORIZON"}"#,
        role: RowRole::Reader,
        expected: Expected::Iterator,
    },
    Row {
        case: "a read whose document names NO resource, only the iterator the service minted",
        path_part: "records",
        action: "GetRecords",
        template: r#"{"ShardIterator":$input.json('$.iterator')}"#,
        role: RowRole::Reader,
        expected: Expected::Records,
    },
    Row {
        case: "an account-wide listing, whose document names no resource either",
        path_part: "streams",
        action: "ListStreams",
        template: r#"{}"#,
        role: RowRole::Reader,
        expected: Expected::Listed,
    },
    Row {
        case: "the same read under a role granted every action of the service on the stream",
        path_part: "records-wildcard",
        action: "GetRecords",
        template: r#"{"ShardIterator":$input.json('$.iterator')}"#,
        role: RowRole::Wildcard,
        expected: Expected::Records,
    },
    Row {
        case: "the same read under a role that may write the stream and not read it",
        path_part: "records-writer",
        action: "GetRecords",
        template: r#"{"ShardIterator":$input.json('$.iterator')}"#,
        role: RowRole::Writer,
        expected: Expected::Denied,
    },
    Row {
        case: "an account-wide listing under that same role, which may not list either",
        path_part: "streams-writer",
        action: "ListStreams",
        template: r#"{}"#,
        role: RowRole::Writer,
        expected: Expected::Denied,
    },
    Row {
        case: "a create whose document omits the required stream name, which the service itself \
               refuses",
        path_part: "nameless",
        action: "CreateStream",
        template: r#"{"ShardCount":1}"#,
        role: RowRole::Wildcard,
        expected: Expected::ServiceValidation,
    },
];

/// The stream every row of [`ROWS`] addresses.
const READ_STREAM: &str = "read-path-orders";

/// What the rows write to that stream before reading it back, one record each.
const WRITTEN: &[&str] = &["first-order", "second-order"];

/// The error code the stream api names an authorization refusal by.
const ACCESS_DENIED_CODE: &str = "AccessDeniedException";

/// The error code it names a broken input constraint by.
const VALIDATION_CODE: &str = "ValidationException";

/// The sentence the stream api refuses a `CreateStream` whose document carries no stream name
/// with: FIXED text around the member path, which is the only variable part.
const NAMELESS_CREATE_MESSAGE: &str = "1 validation error detected: Value null at 'streamName' \
                                       failed to satisfy constraint: Member must not be null";

#[tokio::test]
async fn a_call_whose_document_names_no_resource_is_authorized_by_the_grant_on_its_action() {
    let router = emulator();
    given_stream(&router, READ_STREAM).await;
    for written in WRITTEN {
        kinesis_ok(
            &router,
            "PutRecord",
            "PutRecord",
            json!({
                "StreamName": READ_STREAM,
                "PartitionKey": written,
                "Data": ::aws_smithy_types::base64::encode(written.as_bytes()),
            }),
        )
        .await;
    }

    let reader = role(
        &router,
        "kinesis-read-path-reader",
        &policy(
            r#""kinesis:GetRecords","kinesis:GetShardIterator","kinesis:ListStreams""#,
            &stream_arn(READ_STREAM),
        ),
    )
    .await;
    let wildcard = role(
        &router,
        "kinesis-read-path-wildcard",
        &policy(r#""kinesis:*""#, &stream_arn(READ_STREAM)),
    )
    .await;
    let writer = role(
        &router,
        "kinesis-read-path-writer",
        &policy(r#""kinesis:PutRecord""#, &stream_arn(READ_STREAM)),
    )
    .await;

    let (api, root) = given_api(&router, "kinesis-read-path").await;
    for row in ROWS {
        let role = match row.role {
            RowRole::Reader => &reader,
            RowRole::Wildcard => &wildcard,
            RowRole::Writer => &writer,
        };
        given_method(
            &router,
            &Method {
                case: row.case,
                api: &api,
                root: &root,
                path_part: row.path_part,
                verb: "POST",
                action: row.action,
                template: row.template.replace("{stream}", READ_STREAM),
                role,
            },
        )
        .await;
    }
    given_stage(&router, &api).await;

    let shard = only_shard(&router, READ_STREAM).await;
    for row in ROWS {
        let case = row.case;
        // Each row carries the two values a template of it may read: the shard of the stream
        // and a FRESH iterator over it, so one row's read does not consume another's.
        let sent = json!({
            "shard": shard,
            "iterator": shard_iterator(&router, READ_STREAM).await,
        });
        let answered = invoke(&router, &api, "POST", &format!("/{}", row.path_part), &sent).await;
        let body = answered.json();
        match row.expected {
            Expected::Records => {
                assert_eq!(
                    answered.status,
                    200,
                    "case {case:?}: expected HTTP 200 for a read the role may make, got {} with \
                     {:?}",
                    answered.status,
                    answered.text()
                );
                let held = record_data(case, &body);
                assert_eq!(
                    held,
                    WRITTEN.iter().map(|w| w.to_string()).collect::<Vec<_>>(),
                    "case {case:?}: expected the records the stream holds, got {held:?}"
                );
            }
            Expected::Iterator => {
                assert_eq!(
                    answered.status,
                    200,
                    "case {case:?}: expected HTTP 200, got {} with {:?}",
                    answered.status,
                    answered.text()
                );
                assert!(
                    !body["ShardIterator"]
                        .as_str()
                        .unwrap_or_default()
                        .is_empty(),
                    "case {case:?}: expected the iterator the service minted, got {body}"
                );
            }
            Expected::Listed => {
                assert_eq!(
                    answered.status,
                    200,
                    "case {case:?}: expected HTTP 200, got {} with {:?}",
                    answered.status,
                    answered.text()
                );
                let names: Vec<&str> = body["StreamNames"]
                    .as_array()
                    .map(|names| names.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                assert!(
                    names.contains(&READ_STREAM),
                    "case {case:?}: expected the account's streams to include {READ_STREAM:?}, \
                     got {names:?}"
                );
            }
            Expected::Denied => {
                assert_eq!(
                    answered.status,
                    MAPPED_REFUSAL_STATUS,
                    "case {case:?}: expected the status the api maps the service's refusal onto, \
                     got {} with {:?}",
                    answered.status,
                    answered.text()
                );
                assert_eq!(
                    body["__type"].as_str().unwrap_or_default(),
                    ACCESS_DENIED_CODE,
                    "case {case:?}: expected the refusal that api words, got {body}"
                );
            }
            Expected::ServiceValidation => {
                assert_eq!(
                    answered.status,
                    MAPPED_REFUSAL_STATUS,
                    "case {case:?}: expected the status the api maps the service's refusal onto, \
                     got {} with {:?}",
                    answered.status,
                    answered.text()
                );
                assert_eq!(
                    body["__type"].as_str().unwrap_or_default(),
                    VALIDATION_CODE,
                    "case {case:?}: expected the service's own input refusal rather than an \
                     authorization one, got {body}"
                );
                assert_eq!(
                    body["message"].as_str().unwrap_or_default(),
                    NAMELESS_CREATE_MESSAGE,
                    "case {case:?}: expected the sentence that api words a null required member \
                     with, got {body}"
                );
            }
        }
    }

    // Nothing the rows did wrote to the stream: a read path reads, and the two refusals wrote
    // nothing either — read back through the stream api's own reader, which is what makes this
    // a statement about the stream rather than about what a stage said.
    let held = kinesis_ok(
        &router,
        "GetRecords",
        "GetRecords",
        json!({ "ShardIterator": shard_iterator(&router, READ_STREAM).await }),
    )
    .await;
    let data = record_data("the stream as it stands", &held);
    assert_eq!(
        data,
        WRITTEN.iter().map(|w| w.to_string()).collect::<Vec<_>>(),
        "expected the stream to hold exactly what was written, got {data:?}"
    );
    // And no row's refusal created a stream: the nameless create named none to create.
    let listed = kinesis_ok(&router, "ListStreams", "ListStreams", json!({})).await;
    let names: Vec<&str> = listed["StreamNames"]
        .as_array()
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    assert_eq!(
        names,
        vec![READ_STREAM],
        "expected the one stream this suite created, got {names:?}"
    );
}

/// One step of the body rule: an operation, the document it is called with, and whether its
/// modelled output declares a member for an answer to carry.
struct VoidRow {
    case: &'static str,
    operation: &'static str,
    /// `{stream}` is replaced with the stream the steps address.
    body: &'static str,
    /// Whether the operation's output has members, so its answer IS a document.
    answers_a_document: bool,
}

/// The stream the body rule's steps address.
const VOID_STREAM: &str = "void-answer-stream";

const VOID_ROWS: &[VoidRow] = &[
    VoidRow {
        case: "a create, whose output is modelled with no member",
        operation: "CreateStream",
        body: r#"{"StreamName":"{stream}","ShardCount":1}"#,
        answers_a_document: false,
    },
    VoidRow {
        case: "a tag write, which models no output either",
        operation: "AddTagsToStream",
        body: r#"{"StreamName":"{stream}","Tags":{"owner":"orders"}}"#,
        answers_a_document: false,
    },
    VoidRow {
        case: "a retention change, which models no output either",
        operation: "IncreaseStreamRetentionPeriod",
        body: r#"{"StreamName":"{stream}","RetentionPeriodHours":48}"#,
        answers_a_document: false,
    },
    VoidRow {
        case: "a single-record write, whose output has members",
        operation: "PutRecord",
        body: r#"{"StreamName":"{stream}","PartitionKey":"pk","Data":"aGk="}"#,
        answers_a_document: true,
    },
    VoidRow {
        case: "a read of the stream's own description, whose output has members",
        operation: "DescribeStreamSummary",
        body: r#"{"StreamName":"{stream}"}"#,
        answers_a_document: true,
    },
    VoidRow {
        case: "a tag listing, whose output has members",
        operation: "ListTagsForStream",
        body: r#"{"StreamName":"{stream}"}"#,
        answers_a_document: true,
    },
    VoidRow {
        case: "a removal, which models no output",
        operation: "DeleteStream",
        body: r#"{"StreamName":"{stream}"}"#,
        answers_a_document: false,
    },
];

#[tokio::test]
async fn an_operation_with_no_output_members_answers_an_empty_body() {
    let router = emulator();
    for row in VOID_ROWS {
        let case = row.case;
        let body: Value = serde_json::from_str(&row.body.replace("{stream}", VOID_STREAM))
            .expect("the row's document");
        // The create has to have settled before the stream is written to or described, which is
        // what the poll between the two steps waits for.
        if row.operation == "AddTagsToStream" {
            poll_until_active(&router, case, VOID_STREAM).await;
        }
        let answered = kinesis(&router, row.operation, body).await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: expected HTTP 200 from {}, got {} with {:?}",
            row.operation,
            answered.status,
            answered.text()
        );
        match row.answers_a_document {
            false => assert_eq!(
                answered.text(),
                "",
                "case {case:?}: an operation with no output member answers no body at all, got \
                 {:?}",
                answered.text()
            ),
            true => assert!(
                answered.json().is_object()
                    && !answered
                        .json()
                        .as_object()
                        .map(serde_json::Map::is_empty)
                        .unwrap_or(true),
                "case {case:?}: an operation whose output has members answers its document, got \
                 {:?}",
                answered.text()
            ),
        }
    }
}

/// The stream the relay of a void answer and of a create addresses.
const RELAY_STREAM: &str = "relay-created-stream";

#[tokio::test]
async fn the_stage_relays_a_void_answer_and_a_stream_it_created_becomes_active() {
    let router = emulator();
    // A grant on every stream of the account: the create's own document names the stream it is
    // to create, and the removal names it too, so both are decided on that stream's ARN.
    let granted = role(
        &router,
        "kinesis-relay-granted",
        &policy(
            r#""kinesis:CreateStream","kinesis:DeleteStream","kinesis:DescribeStreamSummary""#,
            &stream_arn("*"),
        ),
    )
    .await;
    let (api, root) = given_api(&router, "kinesis-relay").await;
    given_method(
        &router,
        &Method {
            case: "the create method",
            api: &api,
            root: &root,
            path_part: "streams",
            verb: "POST",
            action: "CreateStream",
            template: r#"{"StreamName":$input.json('$.name'),"ShardCount":1}"#.to_string(),
            role: &granted,
        },
    )
    .await;
    given_method(
        &router,
        &Method {
            case: "the removal method",
            api: &api,
            root: &root,
            path_part: "removals",
            verb: "DELETE",
            action: "DeleteStream",
            template: r#"{"StreamName":$input.json('$.name')}"#.to_string(),
            role: &granted,
        },
    )
    .await;
    given_method(
        &router,
        &Method {
            case: "the summary method",
            api: &api,
            root: &root,
            path_part: "summaries",
            verb: "POST",
            action: "DescribeStreamSummary",
            template: r#"{"StreamName":$input.json('$.name')}"#.to_string(),
            role: &granted,
        },
    )
    .await;
    given_stage(&router, &api).await;

    let sent = json!({ "name": RELAY_STREAM });
    let created = invoke(&router, &api, "POST", "/streams", &sent).await;
    assert_eq!(
        created.status,
        200,
        "the create through the stage must reach the service, got {} with {:?}",
        created.status,
        created.text()
    );
    assert_eq!(
        created.text(),
        "",
        "the create models no output, so the stage relays an empty body, got {:?}",
        created.text()
    );
    // The stream the proxied create minted is a real one of that service, and the transition
    // the create armed falls due — read BOTH ways a client reads it: through the service's own
    // reader, and through the stage's own integration to that reader, which is how a client
    // that only holds the api waits for the stream it asked the api to create.
    poll_until_active(&router, "the proxied create", RELAY_STREAM).await;
    let deadline = Instant::now() + BUDGET;
    loop {
        let answered = invoke(&router, &api, "POST", "/summaries", &sent).await;
        let body = answered.json();
        let status = body["StreamDescriptionSummary"]["StreamStatus"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if answered.status == 200 && status == "ACTIVE" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the proxied stream never became ACTIVE through the stage: last {} {:?}",
            answered.status,
            answered.text()
        );
        tokio::time::sleep(POLL).await;
    }

    let removed = invoke(&router, &api, "DELETE", "/removals", &sent).await;
    assert_eq!(
        removed.status,
        200,
        "the removal through the stage must reach the service, got {} with {:?}",
        removed.status,
        removed.text()
    );
    assert_eq!(
        removed.text(),
        "",
        "the removal models no output either, so the stage relays an empty body, got {:?}",
        removed.text()
    );
    // And the removal the delete armed falls due as well: from then on the stream names no
    // resource of the account at all, which the api's own reader is what says.
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, answered) = {
            let answered = kinesis(
                &router,
                "DescribeStreamSummary",
                json!({"StreamName": RELAY_STREAM}),
            )
            .await;
            (answered.status, answered.json())
        };
        if status == MAPPED_REFUSAL_STATUS
            && answered["__type"].as_str() == Some("ResourceNotFoundException")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the deleted stream is still known: {status} with {answered}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// The stream the simulated invocation writes to.
const LOGGED_STREAM: &str = "logged-write-stream";

/// The line of an execution log that states the headers the integration request carried.
const ENDPOINT_HEADERS_LINE: &str = "Endpoint request headers:";

/// The headers a line of that form states, read as the log states them: `{Name=value, …}`.
fn logged_headers(case: &str, log: &str) -> Vec<(String, String)> {
    let line = log
        .lines()
        .find(|line| line.contains(ENDPOINT_HEADERS_LINE))
        .unwrap_or_else(|| {
            panic!("case {case:?}: the execution log has no endpoint request headers line: {log:?}")
        });
    let open = line.find('{').unwrap_or_else(|| {
        panic!("case {case:?}: the endpoint request headers line states no map: {line:?}")
    });
    let close = line.rfind('}').unwrap_or_else(|| {
        panic!("case {case:?}: the endpoint request headers line states no map: {line:?}")
    });
    line[open + 1..close]
        .split(", ")
        .filter(|entry| !entry.is_empty())
        .map(|entry| match entry.split_once('=') {
            Some((name, value)) => (name.to_string(), value.to_string()),
            None => (entry.to_string(), String::new()),
        })
        .collect()
}

#[tokio::test]
async fn a_simulated_invocation_logs_the_headers_the_integration_request_carried() {
    let router = emulator();
    given_stream(&router, LOGGED_STREAM).await;
    let granted = role(
        &router,
        "kinesis-logged-write",
        &policy(
            r#""kinesis:PutRecord","kinesis:ListStreams""#,
            &stream_arn(LOGGED_STREAM),
        ),
    )
    .await;
    let (api, root) = given_api(&router, "kinesis-logged").await;

    // The rows vary the ACTION the integration names, which is what the logged `X-Amz-Target`
    // reports: a single-record write, whose document names the stream, and an account-wide
    // listing, whose document names none.
    let rows: &[(&str, &str, &str, &str)] = &[
        (
            "a single-record write",
            "record",
            "PutRecord",
            r#"{"StreamName":"{stream}","PartitionKey":"pk","Data":"aGk="}"#,
        ),
        (
            "an account-wide listing",
            "listing",
            "ListStreams",
            r#"{}"#,
        ),
    ];
    for (case, path_part, action, template) in rows {
        let resource = given_method(
            &router,
            &Method {
                case,
                api: &api,
                root: &root,
                path_part,
                verb: "POST",
                action,
                template: template.replace("{stream}", LOGGED_STREAM),
                role: &granted,
            },
        )
        .await;
        let simulated = apigw_ok(
            &router,
            case,
            "POST",
            &format!("/restapis/{api}/resources/{resource}/methods/POST"),
            Some(json!({ "body": "{}" })),
            200,
        )
        .await;
        let log = simulated["log"].as_str().unwrap_or_default();
        assert_eq!(
            simulated["status"].as_u64(),
            Some(200),
            "case {case:?}: expected the simulated invocation to reach the service, got \
             {simulated}"
        );
        let headers = logged_headers(case, log);
        assert_eq!(
            headers
                .iter()
                .find(|(name, _)| name == "Content-Type")
                .map(|(_, value)| value.as_str()),
            Some(KINESIS_MEDIA_TYPE),
            "case {case:?}: expected the media type the call travelled under, got {headers:?}"
        );
        assert_eq!(
            headers
                .iter()
                .find(|(name, _)| name == "X-Amz-Target")
                .map(|(_, value)| value.as_str()),
            Some(format!("{KINESIS_TARGET_PREFIX}.{action}").as_str()),
            "case {case:?}: expected the header naming the operation, got {headers:?}"
        );
        // No credential is ever among them: the call is signed after it is built.
        assert!(
            headers
                .iter()
                .all(|(name, _)| !name.eq_ignore_ascii_case("authorization")),
            "case {case:?}: an execution log states no credential, got {headers:?}"
        );
    }
}

/// One row of the capacity-mode table: what the create's document carries beside the stream
/// name, and what the stream api makes of it.
struct ModeRow {
    case: &'static str,
    path_part: &'static str,
    /// The name of the stream the row creates.
    stream: &'static str,
    /// What the document carries beside `StreamName`, as the template writes it — the empty
    /// string for a document that carries nothing else.
    carried: &'static str,
    /// The capacity mode the created stream reports, or `None` for a row the service refuses.
    mode: Option<&'static str>,
    /// How many open shards it reports, for a row that is served: the count a provisioned
    /// create asked for, and the shard map an on-demand stream starts with
    /// (`service_com_amazonaws_kinesis_kinesis_20131202::state::ON_DEMAND_INITIAL_SHARDS`).
    shards: usize,
    /// The sentence the service refuses the row with, for a row it refuses.
    refusal: Option<&'static str>,
}

/// How the stream api refuses a create that names the provisioned mode and no shard count:
/// FIXED text naming the member and the mode it is required for, with nothing of the request
/// in it.
const PROVISIONED_WITHOUT_COUNT: &str =
    "ShardCount cannot be null when creating stream in PROVISIONED StreamMode";

/// The shard map an ON_DEMAND stream starts with, which is the service's own to size: that
/// mode's starting capacity is 4 MiB/s of writes and a shard carries 1 MiB/s of them
/// (`CreateStream`), as that crate's `ON_DEMAND_INITIAL_SHARDS` states.
const ON_DEMAND_SHARDS: usize = 4;

/// How it refuses one that names the on-demand mode and a shard count, which that mode has no
/// use for: the counterpart sentence, equally fixed.
const ON_DEMAND_WITH_COUNT: &str =
    "ShardCount cannot be set while creating stream in On-Demand StreamMode";

const MODE_ROWS: &[ModeRow] = &[
    ModeRow {
        case: "a create that names neither a shard count nor a capacity mode",
        path_part: "mode-bare",
        stream: "mode-bare-stream",
        carried: "",
        mode: Some("ON_DEMAND"),
        shards: ON_DEMAND_SHARDS,
        refusal: None,
    },
    ModeRow {
        case: "a create that sizes its own shard map and names no mode",
        path_part: "mode-counted",
        stream: "mode-counted-stream",
        carried: r#","ShardCount":2"#,
        mode: Some("PROVISIONED"),
        shards: 2,
        refusal: None,
    },
    ModeRow {
        case: "a create that names the on-demand mode and no count",
        path_part: "mode-on-demand",
        stream: "mode-on-demand-stream",
        carried: r#","StreamModeDetails":{"StreamMode":"ON_DEMAND"}"#,
        mode: Some("ON_DEMAND"),
        shards: ON_DEMAND_SHARDS,
        refusal: None,
    },
    ModeRow {
        case: "a create that names the provisioned mode and a count",
        path_part: "mode-provisioned",
        stream: "mode-provisioned-stream",
        carried: r#","StreamModeDetails":{"StreamMode":"PROVISIONED"},"ShardCount":3"#,
        mode: Some("PROVISIONED"),
        shards: 3,
        refusal: None,
    },
    ModeRow {
        case: "a create that names the provisioned mode and NO count, which that mode requires",
        path_part: "mode-provisioned-bare",
        stream: "mode-provisioned-bare-stream",
        carried: r#","StreamModeDetails":{"StreamMode":"PROVISIONED"}"#,
        mode: None,
        shards: 0,
        refusal: Some(PROVISIONED_WITHOUT_COUNT),
    },
    ModeRow {
        case: "a create that names the on-demand mode and a count it has no use for",
        path_part: "mode-on-demand-counted",
        stream: "mode-on-demand-counted-stream",
        carried: r#","StreamModeDetails":{"StreamMode":"ON_DEMAND"},"ShardCount":2"#,
        mode: None,
        shards: 0,
        refusal: Some(ON_DEMAND_WITH_COUNT),
    },
];

/// RULE: a `CreateStream` request that names NO `StreamModeDetails` is of the capacity mode its
/// own `ShardCount` implies — a request that sizes its own shard map is a provisioned create,
/// and one that names no count has left the shards to the service, which is the on-demand mode
/// — so a create carrying a stream name alone is SERVED rather than refused for the count the
/// other mode requires. A request that names its mode outright is of that mode, and the two
/// pairings that mode has no use for are refused in the service's own fixed sentences.
#[tokio::test]
async fn a_create_that_names_no_capacity_mode_takes_the_one_its_shard_count_implies() {
    let router = emulator();
    let granted = role(
        &router,
        "kinesis-capacity-mode",
        &policy(
            r#""kinesis:CreateStream","kinesis:DescribeStreamSummary""#,
            &stream_arn("*"),
        ),
    )
    .await;
    let (api, root) = given_api(&router, "kinesis-capacity-mode").await;
    for row in MODE_ROWS {
        given_method(
            &router,
            &Method {
                case: row.case,
                api: &api,
                root: &root,
                path_part: row.path_part,
                verb: "POST",
                action: "CreateStream",
                template: format!(
                    r#"{{"StreamName":$input.json('$.name'){}}}"#,
                    row.carried
                ),
                role: &granted,
            },
        )
        .await;
    }
    given_stage(&router, &api).await;

    for row in MODE_ROWS {
        let case = row.case;
        let answered = invoke(
            &router,
            &api,
            "POST",
            &format!("/{}", row.path_part),
            &json!({ "name": row.stream }),
        )
        .await;
        let body = answered.json();
        match (row.mode, row.refusal) {
            (Some(mode), _) => {
                assert_eq!(
                    answered.status,
                    200,
                    "case {case:?}: expected the create to be served, got {} with {:?}",
                    answered.status,
                    answered.text()
                );
                // The stream it minted is a real one of that service, of the mode the rule
                // gives it and with the shard map that mode lays down — read back through the
                // service's own reader once the transition the create armed has fallen due.
                poll_until_active(&router, case, row.stream).await;
                let summary = kinesis_ok(
                    &router,
                    case,
                    "DescribeStreamSummary",
                    json!({ "StreamName": row.stream }),
                )
                .await;
                let summary = &summary["StreamDescriptionSummary"];
                assert_eq!(
                    summary["StreamModeDetails"]["StreamMode"].as_str(),
                    Some(mode),
                    "case {case:?}: expected the capacity mode the request implies, got \
                     {summary}"
                );
                assert_eq!(
                    summary["OpenShardCount"].as_u64(),
                    Some(row.shards as u64),
                    "case {case:?}: expected the shard map that mode lays down, got {summary}"
                );
            }
            (None, Some(refusal)) => {
                assert_eq!(
                    answered.status,
                    MAPPED_REFUSAL_STATUS,
                    "case {case:?}: expected the status the api maps the service's refusal \
                     onto, got {} with {:?}",
                    answered.status,
                    answered.text()
                );
                assert_eq!(
                    body["__type"].as_str().unwrap_or_default(),
                    "InvalidArgumentException",
                    "case {case:?}: expected the service's own refusal, got {body}"
                );
                assert_eq!(
                    body["message"].as_str().unwrap_or_default(),
                    refusal,
                    "case {case:?}: expected the sentence that rule has, got {body}"
                );
                // A refused create stores nothing: the name it named is still free.
                let answered = kinesis(
                    &router,
                    "DescribeStreamSummary",
                    json!({ "StreamName": row.stream }),
                )
                .await;
                assert_eq!(
                    answered.json()["__type"].as_str(),
                    Some("ResourceNotFoundException"),
                    "case {case:?}: a refused create stores no stream, got {} with {:?}",
                    answered.status,
                    answered.text()
                );
            }
            (None, None) => unreachable!("a row is either served or refused"),
        }
    }
}
