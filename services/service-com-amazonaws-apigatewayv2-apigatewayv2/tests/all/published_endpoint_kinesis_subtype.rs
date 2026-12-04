// SPDX-License-Identifier: CC0-1.0

//! The first-class `Kinesis-PutRecord` subtype of an HTTP api, driven AT THE ADDRESS THE API
//! PUBLISHES — over a real connection to the value `Api$ApiEndpoint` carries, with the record
//! read back out of Amazon Kinesis Data Streams' own shard.
//!
//! RULE: **the value an api publishes as its `ApiEndpoint` is an address THIS emulator answers
//! on — the `host:port` the socket serving that api's data plane landed on, dialled as given,
//! with the api's own id behind the reserved data-plane path — and a request made there is
//! resolved all the way to the route's integration, so an `AWS_PROXY` route naming the
//! `Kinesis-PutRecord` subtype puts the record its `RequestParameters` map onto the stream they
//! name, as a session of the role its `CredentialsArn` names, and the client dialling the
//! published value is answered that action's own document — or the owning service's own
//! refusal, relayed, in which case nothing lands on the shard.**
//!
//! `Api$ApiEndpoint` is "The URI of the API, of the form
//! `{api-id}.execute-api.{region}.amazonaws.com`. The stage name is typically appended to this
//! URI to form a complete path to a deployed API stage" — a value whose whole purpose is that a
//! client DIALS it and appends the stage and route path to it. A published address nothing
//! answers on takes every route of the api with it, whatever the route's integration is, which
//! is why the half of the scenario that proves the subtype really lands the mapped `Data` and
//! `PartitionKey` is asserted HERE, on the wire, with the record read back through Kinesis's own
//! `GetShardIterator`/`GetRecords`.
//!
//! Nothing asserted below is a value this gateway fills in: the answer is the document
//! `PutRecord` produced, and the record itself is read out of the service that holds it, which is
//! why that service is mounted beside this one.
//!
//! The rows span what the rule generalises over: where each mapped parameter comes from (the
//! posted body, a member selected out of it, a header, a path variable, a query-string
//! parameter, a static value), the form of the record that lands (a non-ASCII JSON document, a
//! nested member of one, a line of plain text, a static value), and whether the integration's
//! role holds the action at all.
//!
//! What the owning suites pin and this one does not restate: the whole catalogue of first-class
//! subtypes and the per-subtype order its refusal lists a required set in
//! (`integration_validation.rs`, `subtype_required_parameter_order.rs`), the whole
//! mapping-expression catalogue (`http_api_service_action_integration.rs`), the FORM of the
//! published value for every address this emulator may be reached at
//! (`published_endpoint_is_dialable_as_given.rs`, `http_api_published_invoke_address.rs`), and
//! what the published socket decides for a request that addresses no api of it
//! (`published_invoke_socket_front_door.rs`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

use crate::api_lifecycle::{as_str, error_code};
use crate::published_invoke_socket_front_door::{
    announced_parts, request_with_body, Answered, Published,
};
use crate::query_form::form_encode;

/// The Region every request below is signed for, and so the Region the api, the role and the
/// stream of this suite live in.
const REGION: &str = "us-east-1";

/// The access-key id standing for the account's own published credential: neither the token
/// service nor IAM holds a record of it, so every request this suite makes on its own behalf
/// speaks for the account's ambient identity.
const ACCOUNT_KEY: &str = "AKIDEMULATOR";

/// The endpoint this emulator is taken to be served at, which is what makes it publish a
/// dialable address for an api's data plane at all — a well-formed authority nothing dials: the
/// socket the api is published on binds a loopback port of its own.
const SERVED_AT: &str = "https://127.0.0.1:9297";

/// The inline policy name this suite writes a role's grant under.
const INLINE_POLICY: &str = "inline";

/// The service principal an integration role trusts, which is the one API Gateway assumes a
/// `CredentialsArn` role as.
const GATEWAY_PRINCIPAL: &str = "apigateway.amazonaws.com";

/// The `IntegrationSubtype` under test, exactly as `Integration$IntegrationSubtype` spells the
/// action it names, and the IAM action a statement on an integration role names for it
/// (`<arnNamespace>:<OperationName>`, the namespace Kinesis publishes its actions under —
/// `smithy_query(query="service_info")` on the Amazon Kinesis model).
const PUT_RECORD: &str = "Kinesis-PutRecord";
const PUT_RECORD_ACTION: &str = "kinesis:PutRecord";

/// Another action of the same service, which an ungranted row's role holds instead: a grant
/// that is not the one the subtype needs.
const LIST_SHARDS_ACTION: &str = "kinesis:ListShards";

/// The parameters `Kinesis-PutRecord` requires, in the order AWS's own refusal lists them.
///
/// Written out here rather than read off the catalog under test, so the ORDER is asserted
/// against AWS. Source: the parameter order API Gateway publishes for this subtype in its
/// AWS-service integration reference for HTTP APIs, which is the order its refusal reproduces —
/// note that it is not the alphabetical one.
const REQUIRED_PARAMETERS: &[&str] = &["StreamName", "Data", "PartitionKey"];

/// The `X-Amz-Target` prefix Amazon Kinesis Data Streams is called under (its `OPERATIONS.md`,
/// "Wire protocol"), and the media type its `awsJson1_1` body is carried in.
const KINESIS_TARGET_PREFIX: &str = "Kinesis_20131202";
const KINESIS_MEDIA_TYPE: &str = "application/x-amz-json-1.1";

/// The status and media type a performed action's document is answered under.
const PERFORMED: u16 = 200;
const JSON_MEDIA_TYPE: &str = "application/json";

/// The status both the control plane's refusal of a write and a relayed client refusal carry.
const CLIENT_REFUSAL: u16 = 400;

/// The error the control plane names for a write it will not take, and the AWS-common
/// authorization refusal the owning service answers a call its caller may not make.
const BAD_REQUEST: &str = "BadRequestException";
const ACCESS_DENIED: &str = "AccessDeniedException";

/// The member a relayed refusal states the owning service's own detail text under: the
/// member that service's own error shape declares it in — `message` on the AWS JSON
/// protocols — since a relayed refusal is that service's own document.
const DETAIL_MEMBER: &str = "message";

/// The reserved stage "that serves an api's root", reached with no stage segment at all — so
/// the invoke URL is the published value with the route path appended.
const ROOT_STAGE: &str = "$default";

/// The stream status a create owes a stream, and the iterator type that starts a read at the
/// oldest record the shard holds (`smithy_query(query="shape",shape="ShardIteratorType")`).
const STREAM_ACTIVE: &str = "ACTIVE";
const TRIM_HORIZON: &str = "TRIM_HORIZON";

/// How long a poll waits for a stream to report the status its create owes it, and how long one
/// turn of it waits before looking again.
///
/// Generous on purpose: what is waited for is the CONDITION, re-read until it holds, so a slow
/// or loaded host only takes more turns of the loop and the budget is never what a case asserts.
const ACTIVE_DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// This service, Amazon Kinesis Data Streams, IAM and the token service over ONE shared engine,
/// as `core/router/src/lib.rs` mounts them, with this emulator taken to be SERVED on a port —
/// which is what makes an api publish a socket of its own rather than the endpoint a request
/// arrived at.
struct Emulator {
    router: MultiServiceRouter,
}

/// What the record a row expects the stream to hold is: a document, compared as the JSON it is,
/// or text, compared byte for byte.
enum Expected {
    Text(&'static str),
    Json(&'static str),
}

impl Emulator {
    fn served() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The suite signs nothing: the `Authorization` header carries only the credential scope,
        // which is where a service reads the Region and the caller's access key id. The
        // INTEGRATION's own call is signed by this emulator, with the session it minted.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_apigatewayv2_apigatewayv2::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
                engine,
            ),
        );
        router.set_url_base(EndpointUrl::parse(SERVED_AT).expect("a well-formed endpoint"));
        Self { router }
    }

    /// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
    /// request. The signature is never checked here.
    fn authorization(service: &str) -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential={ACCOUNT_KEY}/20260101/{REGION}/{service}/\
             aws4_request, SignedHeaders=host, Signature=not-verified"
        )
    }

    /// One Kinesis call (`awsJson1_1`, `Kinesis_20131202.<Operation>`), as its status and parsed
    /// body.
    async fn kinesis(&self, operation: &str, body: &Value) -> (u16, Value) {
        let host = format!("kinesis.{REGION}.amazonaws.com");
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", host)
            .header("content-type", KINESIS_MEDIA_TYPE)
            .header("x-amz-target", format!("{KINESIS_TARGET_PREFIX}.{operation}"))
            .header("authorization", Self::authorization("kinesis"))
            .body(bytes::Bytes::from(body.to_string()))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        (status, parsed(&response.into_body()))
    }

    /// One Kinesis call that must be served.
    ///
    /// A shard admits five `GetShardIterator` transactions a second ("GetShardIterator has a
    /// limit of five transactions per second per account per open shard"), and a case that
    /// reads one shard back after every row asks for more than that: the rate's refusal is a
    /// LOOK AGAIN for the condition of that rate refilling, never a duration the case measures.
    async fn kinesis_ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            let (status, answered) = self.kinesis(operation, body).await;
            if status == PERFORMED {
                return answered;
            }
            let throttled = answered["__type"]
                .as_str()
                .is_some_and(|code| code.ends_with("ProvisionedThroughputExceededException"));
            assert!(
                throttled && std::time::Instant::now() < deadline,
                "case {case:?}: expected {operation} to succeed, got {status} with {answered}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }

    /// One awsQuery call to IAM, as the account's own credential, which must be served.
    async fn iam(&self, case: &str, action: &str, params: &[(&str, String)]) {
        let mut body = format!("Action={action}&Version=2010-05-08");
        for (name, value) in params {
            body.push('&');
            body.push_str(name);
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let request = http::Request::builder()
            .method("POST")
            .uri("https://iam.amazonaws.com/")
            .header("content-type", "application/x-www-form-urlencoded")
            .header("authorization", Self::authorization("iam"))
            .body(bytes::Bytes::from(body))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let answered = String::from_utf8_lossy(response.body()).to_string();
        assert_eq!(
            status, PERFORMED,
            "case {case:?}: IAM {action} must succeed, got {status} {answered}"
        );
    }

    /// One control-plane call against this service (`restJson1` under `/v2`), as its status and
    /// parsed body. Addressed at this service's own AWS host, which is a caller that resolves
    /// AWS's own hostnames: what the api publishes is settled by the socket it is served on and
    /// not by the host this call carried.
    async fn control(&self, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
        let payload = match &body {
            Some(value) => bytes::Bytes::from(value.to_string()),
            None => bytes::Bytes::new(),
        };
        let host = format!("apigateway.{REGION}.amazonaws.com");
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{uri}"))
            .header("host", host)
            .header("content-type", "application/json")
            .header("authorization", Self::authorization("apigateway"))
            .body(payload)
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        (status, parsed(&response.into_body()))
    }

    /// A role trusting `principal`, carrying `statements` as its inline identity policy —
    /// written with IAM's own operations, so the role a session is minted of is the record
    /// `iam:CreateRole` wrote. Answers its ARN.
    async fn role(&self, case: &str, name: &str, statements: Option<Value>) -> String {
        let trust = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": {"Service": GATEWAY_PRINCIPAL},
                "Action": "sts:AssumeRole",
            }],
        });
        self.iam(
            case,
            "CreateRole",
            &[
                ("RoleName", name.to_string()),
                ("AssumeRolePolicyDocument", trust.to_string()),
            ],
        )
        .await;
        if let Some(statements) = statements {
            let document = json!({ "Version": "2012-10-17", "Statement": statements }).to_string();
            self.iam(
                case,
                "PutRolePolicy",
                &[
                    ("RoleName", name.to_string()),
                    ("PolicyName", INLINE_POLICY.to_string()),
                    ("PolicyDocument", document),
                ],
            )
            .await;
        }
        format!("arn:aws:iam::{}:role/{name}", engine::emulator_account_id())
    }

    /// A one-shard stream, past the transition its create armed: created through Kinesis's own
    /// `CreateStream` and then re-read until it reports the status it is owed, so what the route
    /// writes to is a stream that service really holds.
    async fn active_stream(&self, case: &str, name: &str) {
        self.kinesis_ok(
            case,
            "CreateStream",
            &json!({ "StreamName": name, "ShardCount": 1 }),
        )
        .await;
        let deadline = Instant::now() + ACTIVE_DEADLINE;
        loop {
            let (status, summary) = self
                .kinesis("DescribeStreamSummary", &json!({ "StreamName": name }))
                .await;
            if status == PERFORMED
                && summary["StreamDescriptionSummary"]["StreamStatus"] == json!(STREAM_ACTIVE)
            {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the stream {name} to report {STREAM_ACTIVE}, got \
                 {status} {summary}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// The id of the one shard `stream` was created with, as Kinesis's own shard map states it.
    async fn shard(&self, case: &str, stream: &str) -> String {
        let listed = self
            .kinesis_ok(case, "ListShards", &json!({ "StreamName": stream }))
            .await;
        let shards = listed["Shards"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: ListShards reported no Shards: {listed}"));
        assert_eq!(
            shards.len(),
            1,
            "case {case:?}: expected the one shard the create asked for, got {listed}"
        );
        shards[0]["ShardId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the shard map carries no ShardId: {listed}"))
            .to_string()
    }

    /// Every record `stream` holds, read back through Kinesis's own operations from the oldest
    /// record its shard carries.
    async fn records(&self, case: &str, stream: &str) -> Vec<Value> {
        let shard = self.shard(case, stream).await;
        let iterator = self
            .kinesis_ok(
                case,
                "GetShardIterator",
                &json!({
                    "StreamName": stream,
                    "ShardId": shard,
                    "ShardIteratorType": TRIM_HORIZON,
                }),
            )
            .await;
        let iterator = iterator["ShardIterator"].as_str().unwrap_or_else(|| {
            panic!("case {case:?}: GetShardIterator answered no ShardIterator: {iterator}")
        });
        let read = self
            .kinesis_ok(case, "GetRecords", &json!({ "ShardIterator": iterator }))
            .await;
        read["Records"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: GetRecords reported no Records: {read}"))
            .clone()
    }

    /// An api carrying one integration per `(route key, integration)` pair and the stage that
    /// serves its root, with auto-deploy on; answers the address it PUBLISHED, split as a client
    /// that dials it addresses it.
    ///
    /// The split also holds the published value to the rule: a `host:port` on the interface the
    /// core binds, with the api's own id behind the reserved data-plane path
    /// (`published_invoke_socket_front_door::announced_parts`, the one reading of an announced
    /// address every suite that dials one shares).
    async fn api(&self, case: &str, routes: &[(String, Value)]) -> Published {
        let api_id = self.created_api(case).await;
        for (route_key, integration) in routes {
            let (status, created) = self
                .control(
                    "POST",
                    &format!("/v2/apis/{api_id}/integrations"),
                    Some(integration.clone()),
                )
                .await;
            assert_eq!(
                status, 201,
                "case {case:?}: CreateIntegration answered {status} {created}"
            );
            let integration_id = created["integrationId"].as_str().unwrap_or_default();
            // The subtype must read back: it is what decides which action the route performs.
            assert_eq!(
                created["integrationSubtype"],
                integration["integrationSubtype"],
                "case {case:?}: expected the subtype to be recorded, got {created}"
            );
            let (status, route) = self
                .control(
                    "POST",
                    &format!("/v2/apis/{api_id}/routes"),
                    Some(json!({
                        "routeKey": route_key,
                        "target": format!("integrations/{integration_id}"),
                    })),
                )
                .await;
            assert_eq!(
                status, 201,
                "case {case:?}: CreateRoute answered {status} {route}"
            );
        }
        let (status, stage) = self
            .control(
                "POST",
                &format!("/v2/apis/{api_id}/stages"),
                Some(json!({ "stageName": ROOT_STAGE, "autoDeploy": true })),
            )
            .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateStage answered {status} {stage}"
        );
        let announced = self.announced(case, &api_id).await;
        let (authority, base) = announced_parts(case, &api_id, &announced);
        Published {
            api_id,
            authority,
            base,
        }
    }

    /// One HTTP api, answering its id.
    async fn created_api(&self, case: &str) -> String {
        let (status, api) = self
            .control(
                "POST",
                "/v2/apis",
                Some(json!({ "name": "record-api", "protocolType": "HTTP" })),
            )
            .await;
        assert_eq!(status, 201, "case {case:?}: CreateApi answered {status} {api}");
        api["apiId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no apiId in {api}"))
            .to_string()
    }

    /// The `ApiEndpoint` the api `api_id` publishes, read back through `GetApi` — so the address
    /// dialled below is one a client holding only the api's id can obtain.
    async fn announced(&self, case: &str, api_id: &str) -> String {
        let (status, api) = self
            .control("GET", &format!("/v2/apis/{api_id}"), None)
            .await;
        assert_eq!(
            status, PERFORMED,
            "case {case:?}: GetApi answered {status} {api}"
        );
        api["apiEndpoint"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no apiEndpoint in {api}"))
            .to_string()
    }
}

/// One request written straight onto the address the api PUBLISHED, with the answer read back
/// as it goes out.
///
/// The target is the published value with the route path appended — the composition
/// `Api$ApiEndpoint` documents, the stage that serves the api's root being reached with no stage
/// segment at all — so what is exercised is the address a client was handed, not a path this
/// test invented. The connection, the request bytes and the reading of the answer are the ONE
/// raw HTTP/1.1 client every suite that drives one of this service's core-owned addresses
/// shares (`published_invoke_socket_front_door::request_with_body`), so none of them can read an
/// answer differently from another. No credential is sent: the routes below carry the default
/// `AuthorizationType` of `NONE`.
async fn post(
    case: &str,
    published: &Published,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Answered {
    let mut fields: Vec<(&str, &str)> = vec![("content-type", JSON_MEDIA_TYPE)];
    fields.extend(headers.iter().copied());
    request_with_body(
        case,
        &published.authority,
        "POST",
        &format!("{}{path}", published.base),
        &published.authority,
        &fields,
        body,
    )
    .await
}

/// One response body as the JSON it is, or the text it is for a body that is not JSON.
fn parsed(body: &[u8]) -> Value {
    if body.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(body)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(body).to_string()))
}

/// The integration a route below carries: the `Kinesis-PutRecord` subtype, performed under
/// `credentials_arn`, with `request_parameters` mapping the action's parameters.
fn subtype_integration(credentials_arn: &str, request_parameters: Value) -> Value {
    json!({
        "integrationType": "AWS_PROXY",
        "integrationSubtype": PUT_RECORD,
        "payloadFormatVersion": "1.0",
        "credentialsArn": credentials_arn,
        "requestParameters": request_parameters,
    })
}

/// A statement granting `action` on every resource, which is what an integration's role needs to
/// perform the action the subtype names.
fn grant(action: &str) -> Value {
    json!([{ "Effect": "Allow", "Action": action, "Resource": "*" }])
}

/// The media type an answer read off the published address states for its body, or the empty
/// string when it stated none.
fn media_type(answered: &Answered) -> &str {
    answered.field("content-type").unwrap_or_default()
}

/// Assert `answered` is the action's own document: the status and the media type a performed
/// action is relayed under.
fn assert_performed(case: &str, answered: &Answered) {
    assert_eq!(
        answered.status, PERFORMED,
        "case {case:?}: expected the action's own answer at the published address, got {answered:?}"
    );
    assert_eq!(
        media_type(answered),
        JSON_MEDIA_TYPE,
        "case {case:?}: expected {JSON_MEDIA_TYPE:?}, got {answered:?}"
    );
}

/// The bytes the record `record` holds: `Record$Data` is a blob, which an `awsJson1_1` answer
/// carries base64-encoded, so the record's own bytes are what the decode gives back.
fn record_data(case: &str, record: &Value) -> String {
    let encoded = record["Data"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the record carries no Data: {record}"));
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap_or_else(|error| {
            panic!("case {case:?}: a record's Data must be base64: {error}: {record}")
        });
    String::from_utf8(decoded)
        .unwrap_or_else(|error| panic!("case {case:?}: the record's data must be text: {error}"))
}

/// Assert the record the stream holds carries the data the mapping resolved: a document compared
/// as the JSON it is, and text compared byte for byte.
fn assert_data(case: &str, expected: &Expected, actual: &str) {
    match expected {
        Expected::Text(text) => assert_eq!(
            actual, *text,
            "case {case:?}: expected the mapped record {text:?}, got {actual:?}"
        ),
        Expected::Json(document) => {
            let wanted: Value = serde_json::from_str(document)
                .unwrap_or_else(|error| panic!("case {case:?}: the expectation must be JSON: {error}"));
            let got: Value = serde_json::from_str(actual).unwrap_or_else(|error| {
                panic!("case {case:?}: expected the mapped document, got {actual:?}: {error}")
            });
            assert_eq!(
                got, wanted,
                "case {case:?}: expected the mapped record {wanted}, got {got}"
            );
        }
    }
}

/// RULE at the published address: a POST to the value the api published puts the record the
/// route's `RequestParameters` map onto the stream they name, and answers `PutRecord`'s own
/// document — so the `ShardId` and `SequenceNumber` the client reads name a record Kinesis
/// itself holds, carrying the mapped `Data` and `PartitionKey`.
#[tokio::test(flavor = "multi_thread")]
async fn a_put_record_subtype_route_lands_the_mapped_record_at_the_published_address() {
    /// One case: the route, the request made to it, the parameters the integration maps, and
    /// the record that must land.
    struct Row {
        case: &'static str,
        route_key: &'static str,
        path: &'static str,
        headers: &'static [(&'static str, &'static str)],
        body: &'static str,
        parameters: fn(&str) -> Value,
        data: Expected,
        partition_key: &'static str,
    }
    let stream = "published-endpoint-records";
    // Rows differ along WHERE each of the three parameters comes from and WHAT the record is: a
    // non-ASCII document posted whole with the key from a header, a nested member of a document
    // with the key from a path variable and the stream from a header, a line of plain text out
    // of a header with the stream and the key from the query string, and a static record with
    // the key from a member of the body.
    let rows: &[Row] = &[
        Row {
            case: "the whole posted body as the record and the key from a header",
            route_key: "POST /put",
            path: "/put",
            headers: &[("x-partition-key", "orders-1")],
            body: r#"{"orderId":"o-1","note":"café","amount":42.5}"#,
            parameters: |stream| {
                json!({
                    "StreamName": stream,
                    "Data": "$request.body",
                    "PartitionKey": "$request.header.x-partition-key",
                })
            },
            data: Expected::Json(r#"{"orderId":"o-1","note":"café","amount":42.5}"#),
            partition_key: "orders-1",
        },
        Row {
            case: "a nested member of the body as the record, the stream from a header and the \
                   key from a path variable",
            route_key: "POST /shipments/{label}",
            path: "/shipments/ship-7",
            headers: &[("x-stream", "published-endpoint-records")],
            body: r#"{"kind":"raised","payload":{"total":12,"tags":["a","b"]}}"#,
            parameters: |_stream| {
                json!({
                    "StreamName": "$request.header.x-stream",
                    "Data": "$request.body.payload",
                    "PartitionKey": "$request.path.label",
                })
            },
            data: Expected::Json(r#"{"total":12,"tags":["a","b"]}"#),
            partition_key: "ship-7",
        },
        Row {
            case: "a header's value as the record, with the stream and the key from the query \
                   string",
            route_key: "POST /header",
            path: "/header?stream=published-endpoint-records&key=tracking-9",
            headers: &[("x-record", "a line of plain text, not a document")],
            body: "{}",
            parameters: |_stream| {
                json!({
                    "StreamName": "$request.querystring.stream",
                    "Data": "$request.header.x-record",
                    "PartitionKey": "$request.querystring.key",
                })
            },
            data: Expected::Text("a line of plain text, not a document"),
            partition_key: "tracking-9",
        },
        Row {
            case: "a static record and the key from a member of the posted body",
            route_key: "POST /static",
            path: "/static",
            headers: &[],
            body: r#"{"customer":"c-42"}"#,
            parameters: |stream| {
                json!({
                    "StreamName": stream,
                    "Data": "a-static-record",
                    "PartitionKey": "$request.body.customer",
                })
            },
            data: Expected::Text("a-static-record"),
            partition_key: "c-42",
        },
    ];

    let case = "an api whose put-record routes are driven at the address it published";
    let emulator = Emulator::served();
    emulator.active_stream(case, stream).await;
    let role = emulator
        .role(case, "apigateway-may-put", Some(grant(PUT_RECORD_ACTION)))
        .await;
    let routes: Vec<(String, Value)> = rows
        .iter()
        .map(|row| {
            (
                row.route_key.to_string(),
                subtype_integration(&role, (row.parameters)(stream)),
            )
        })
        .collect();
    let published = emulator.api(case, &routes).await;
    let shard = emulator.shard(case, stream).await;

    // Every row posted in turn, each answer being the action's own document.
    let mut reported: Vec<String> = Vec::new();
    for row in rows {
        let case = row.case;
        let answered = post(case, &published, row.path, row.headers, row.body).await;
        assert_performed(case, &answered);
        let answer = answered.json();
        assert_eq!(
            answer["ShardId"],
            json!(shard),
            "case {case:?}: expected the stream's own shard, got {answered:?}"
        );
        let sequence_number = answer["SequenceNumber"].as_str().unwrap_or_default();
        assert!(
            !sequence_number.is_empty()
                && sequence_number.chars().all(|digit| digit.is_ascii_digit()),
            "case {case:?}: expected the sequence number the action answered, got {answered:?}"
        );
        reported.push(sequence_number.to_string());
    }

    // What Kinesis itself holds: one record per row, in the order they were put, each carrying
    // the data and the key the mapping resolved and the sequence number the client was told.
    let held = emulator.records(case, stream).await;
    assert_eq!(
        held.len(),
        rows.len(),
        "case {case:?}: expected one record per row, got {held:?}"
    );
    for ((row, record), sequence_number) in rows.iter().zip(&held).zip(&reported) {
        let case = row.case;
        assert_data(case, &row.data, &record_data(case, record));
        assert_eq!(
            record["PartitionKey"],
            json!(row.partition_key),
            "case {case:?}: expected the mapped partition key, got {record}"
        );
        assert_eq!(
            record["SequenceNumber"],
            json!(sequence_number),
            "case {case:?}: expected the record the answer named, got {record}"
        );
    }
}

/// RULE at the WRITE: an `AWS_PROXY` integration naming this subtype whose `RequestParameters`
/// do not define every parameter the action requires configures a call that could never be made,
/// so `CreateIntegration` refuses it with `400` `BadRequestException` naming the subtype and its
/// WHOLE required set in the order AWS publishes for it — never a sorted one, and never only the
/// parameters left out.
#[tokio::test]
async fn a_put_record_route_missing_a_required_parameter_is_refused_at_create() {
    let emulator = Emulator::served();
    let case = "the required parameters of a put-record integration";
    let role = emulator
        .role(case, "apigateway-may-put", Some(grant(PUT_RECORD_ACTION)))
        .await;
    let api_id = emulator.created_api(case).await;
    let expected = format!(
        "Operation: {PUT_RECORD} requires enabling passthrough, or defining all of the \
         following parameters in the parameter mapping: [{}]",
        REQUIRED_PARAMETERS.join(", ")
    );
    // One row per required parameter left out, plus the mapping that defines none of them and
    // one that carries a parameter's name with nothing behind it: a key with no value supplies
    // the action no argument.
    let mut rows: Vec<(String, Value)> = Vec::new();
    for dropped in REQUIRED_PARAMETERS {
        let mapping: serde_json::Map<String, Value> = REQUIRED_PARAMETERS
            .iter()
            .filter(|parameter| *parameter != dropped)
            .map(|parameter| ((*parameter).to_string(), json!("$request.body.value")))
            .collect();
        rows.push((
            format!("{PUT_RECORD} without {dropped}"),
            Value::Object(mapping),
        ));
    }
    rows.push((format!("{PUT_RECORD} with nothing mapped"), json!({})));
    let blank: serde_json::Map<String, Value> = REQUIRED_PARAMETERS
        .iter()
        .enumerate()
        .map(|(index, parameter)| {
            let value = if index == 0 { "   " } else { "$request.body.value" };
            ((*parameter).to_string(), json!(value))
        })
        .collect();
    rows.push((
        format!("{PUT_RECORD} with {} left blank", REQUIRED_PARAMETERS[0]),
        Value::Object(blank),
    ));

    for (case, mapping) in &rows {
        let (status, refused) = emulator
            .control(
                "POST",
                &format!("/v2/apis/{api_id}/integrations"),
                Some(subtype_integration(&role, mapping.clone())),
            )
            .await;
        assert_eq!(
            status, CLIENT_REFUSAL,
            "case {case:?}: expected the write to be refused, got {status} {refused}"
        );
        assert_eq!(
            error_code(&refused),
            BAD_REQUEST,
            "case {case:?}: expected {BAD_REQUEST}, got {refused}"
        );
        assert_eq!(
            as_str(&refused, "message"),
            expected,
            "case {case:?}: wrong refusal sentence, got {refused}"
        );
    }

    // And the mapping that defines all three is taken, so what the rows above show is the
    // missing argument and not the subtype being unconfigurable.
    let complete: serde_json::Map<String, Value> = REQUIRED_PARAMETERS
        .iter()
        .map(|parameter| ((*parameter).to_string(), json!("$request.body.value")))
        .collect();
    let (status, created) = emulator
        .control(
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(subtype_integration(&role, Value::Object(complete))),
        )
        .await;
    assert_eq!(
        status, 201,
        "case {case:?}: a mapping defining every required parameter must be taken, got {status} \
         {created}"
    );
}

/// RULE at the published address, for the action's own refusal: a route whose `CredentialsArn`
/// role does not hold the action is answered the OWNING service's refusal, relayed as it stated
/// it — and the call had no effect, so the stream holds no record.
#[tokio::test(flavor = "multi_thread")]
async fn a_put_record_route_whose_role_lacks_the_action_relays_the_services_own_refusal() {
    let case = "a put-record route under a role holding another action of the same service";
    let stream = "published-endpoint-ungranted";
    let emulator = Emulator::served();
    emulator.active_stream(case, stream).await;
    let role = emulator
        .role(
            case,
            "apigateway-may-not-put",
            Some(grant(LIST_SHARDS_ACTION)),
        )
        .await;
    let published = emulator
        .api(
            case,
            &[(
                "POST /put".to_string(),
                subtype_integration(
                    &role,
                    json!({
                        "StreamName": stream,
                        "Data": "$request.body",
                        "PartitionKey": "$request.header.x-partition-key",
                    }),
                ),
            )],
        )
        .await;

    let answered = post(
        case,
        &published,
        "/put",
        &[("x-partition-key", "orders-1")],
        r#"{"orderId":"o-1"}"#,
    )
    .await;
    assert_eq!(
        answered.status, CLIENT_REFUSAL,
        "case {case:?}: expected the owning service's refusal, got {answered:?}"
    );
    let relayed = answered.json();
    assert_eq!(
        error_code(&relayed),
        ACCESS_DENIED,
        "case {case:?}: expected {ACCESS_DENIED}, got {answered:?}"
    );
    let detail = as_str(&relayed, DETAIL_MEMBER);
    assert!(
        detail.contains(PUT_RECORD_ACTION),
        "case {case:?}: expected the refusal to name {PUT_RECORD_ACTION}, got {detail:?}"
    );
    // A refused call has no effect: nothing reached the shard.
    let held = emulator.records(case, stream).await;
    assert!(
        held.is_empty(),
        "case {case:?}: expected a refused put to leave the shard empty, got {held:?}"
    );
}
