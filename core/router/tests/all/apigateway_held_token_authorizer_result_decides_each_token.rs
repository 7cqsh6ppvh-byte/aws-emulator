// SPDX-License-Identifier: CC0-1.0

//! What a client of a DEPLOYED REST stage is answered when the method behind it is gated by a
//! `TOKEN` Lambda authorizer whose results are HELD, and what the backend's own downstream store
//! holds afterwards — asserted on the emulator as it is ASSEMBLED.
//!
//! RULE UNDER TEST, one level above the recorded case: **a deployed method whose
//! `authorizationType` is `CUSTOM` is decided by the POLICY the Lambda function of its
//! `Authorizer` returned for the value the request carried at the authorizer's `identitySource`,
//! and while that authorizer's `authorizerResultTtlInSeconds` is greater than zero the returned
//! result is HELD by the stage under that value: a later request presenting the SAME value is
//! decided by the held result with the function not invoked again — even after the state the
//! function would decide from has changed — a request presenting a DIFFERENT value is a
//! different entry, so it earns its own invocation and is decided by the policy that invocation
//! returned, and `FlushStageAuthorizersCache` drops what the stage holds, so the next request of
//! an already decided value invokes the function again and is decided by what it returns NOW.
//! Whichever result decides a request — one just returned or one held — the decision is taken
//! BEFORE the method's integration is dispatched: a policy allowing `execute-api:Invoke` on the
//! addressed method hands the request to the integration and the client is served what the
//! integration produced, while a policy that does not admit it is answered a terminal `403`
//! naming the `AccessDeniedException` class in `x-amzn-errortype`, and the integration NEVER
//! runs, so no side effect the backend would have made on any other service happens. Every one
//! of those requests is ANSWERED: none is left open.**
//!
//! `Method$authorizationType` gives `CUSTOM` "for using a custom authorizer" and
//! `Authorizer$authorizerUri` is "the authorizer's Uniform Resource Identifier (URI) … For
//! `TOKEN` or `REQUEST` authorizers, this must be a well-formed Lambda function URI", so the
//! decision is a function's RETURN VALUE; `Authorizer$authorizerResultTtlInSeconds` is "the TTL
//! in seconds of cached authorizer results. If it equals 0, authorization caching is disabled.
//! If it is greater than 0, API Gateway will cache authorizer responses … The maximum value is
//! 3600, or 1 hour", which is what makes a held result decide a later request at all;
//! `Authorizer$identitySource` is "the identity source for which authorization is requested", so
//! the value a request carries there is what one entry is held under.
//!
//! What the neighbouring assembled-router suites already pin, and this one does not repeat:
//! [`crate::apigateway_token_authorizer_deny_leaves_the_backends_table_untouched`] and
//! [`crate::apigateway_token_authorizer_deny_and_access_log`] pin the three answers a `CUSTOM`
//! gate can give when NOTHING is held (every row's own token reaches the function, the
//! authorizer's TTL being zero), and [`crate::apigateway_gated_stage_answers_every_request`]
//! pins that such a stage answers requests that arrive together and counts each answer once.
//! What only this suite reaches is the HELD half of the same rule end to end: that a result
//! obtained from a real Lambda authorizer is reused for its own identity and for no other, that
//! reuse is observable because the request is served the HELD decision even once the function
//! would now decide the other way, that a flush is what ends it, and that the integration — and
//! so the item it would write to DynamoDB — follows the decision that actually served the
//! request rather than the last one the function returned. A gateway that re-invoked the
//! function every time, that served one identity's held result to another, that ignored the
//! flush, or that let the integration run for a refused request fails here.
//!
//! The rows differ along what the rule generalises over: WHICH value the request presents at the
//! identity source, WHETHER a result is already held for it, WHETHER the authorizer's own
//! backing state still agrees with what was held, WHETHER the held result is an allow or a deny,
//! and whether the stage's held results were flushed first — and the rows run in order, each
//! re-reading every item the rows before it addressed, so an absence that only holds because
//! nothing was ever written fails on the later rows.
//!
//! Four crates have to agree for that to hold — CloudFormation archives the inline handlers into
//! packages this emulator can run and provisions the table, Lambda runs both functions,
//! DynamoDB serves the table the authorizer reads and the backend writes, and API Gateway
//! resolves the stage, holds the decision and performs (or does not perform) the integration —
//! so the suite lives here rather than in any one of them.
//!
//! Assembling the router costs stack, so it runs on an explicitly sized thread for the same
//! reason the sibling suites do.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::{form_encode, physical_ids_of};

/// Keep this at or above the size the sibling router suites use.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every request here is signed for, and so the Region of both functions, of the
/// table and of the api's own invoke host. It is the Region the shared stack-settling helper
/// ([`wait_for_stack_status`]) reads a stack in.
const REGION: &str = "us-east-1";

/// The account this emulator serves, which the invoke grants' `SourceArn` carries.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The stack holding the two functions and the table, and the status the setup waits for.
const STACK: &str = "held-authorizer-result-gate";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The logical ids the template declares, which the physical names are read back by.
const BACKEND_RESOURCE: &str = "Backend";
const AUTHORIZER_RESOURCE: &str = "Gate";
const TABLE_RESOURCE: &str = "Written";

/// The api under test, the stage it is deployed to, and the resource path of its one method.
const API_UNDER_TEST: &str = "held-authorizer-result-api";
const STAGE: &str = "live";
const RESOURCE_PATH: &str = "guarded";

/// The verb the method is deployed under, and so the verb every request below carries.
const VERB: &str = "GET";

/// The header the authorizer declares as its identity source, and the query parameter each row
/// names its own item by.
const TOKEN_HEADER: &str = "authorization";
const KEY_PARAMETER: &str = "key";

/// The table's hash key, the member the backend records the verb it was handed under, and the
/// member the authorizer records the run that last reached it under.
const HASH_KEY: &str = "pk";
const VERB_MEMBER: &str = "verb";
const RUN_MEMBER: &str = "run";

/// The item the authorizer's function overwrites on every run of it, which is how "the function
/// was invoked again" is read: the value is the run's own `aws_request_id`, so it differs per
/// invocation and is unchanged while nothing invoked the function.
const RUN_ITEM: &str = "gate-run";

/// What the suite withdraws a token's authority with: an item the authorizer's function reads
/// for the token it was handed, and denies the call when it finds. This is the state the held
/// result is shown to OUTLIVE — the function would decide the other way now, and the held
/// result still decides the request.
const REVOKED_PREFIX: &str = "revoked:";

/// The value the authorizer's function admits, and a second value it never admits.
const ADMITTED_TOKEN: &str = "let-me-in";
const OTHER_TOKEN: &str = "keep-me-out";

/// `Authorizer$authorizerResultTtlInSeconds` the authorizer runs under: "the maximum value is
/// 3600, or 1 hour", taken so that no row's outcome can depend on how long this suite took on
/// this host — what ends an entry here is a flush, never the clock.
const HELD_TTL: u64 = 3600;

/// How long one invocation of either function is given, as its own `Timeout`: well past what a
/// run needs on any host, because what is under test is the decision and the write, not how
/// fast an interpreter gets through a handler.
const FUNCTION_TIMEOUT: u64 = 120;

/// How long to wait for work another service owes — a stack reaching `CREATE_COMPLETE`, a
/// function reaching `Active`, a table reaching `ACTIVE` — and how long between two looks.
/// Generous on purpose: everything waited for happens in this process, so a loaded host does not
/// decide the outcome.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// How long ONE request to the deployed stage is given to be answered at all. The gate answers
/// out of records already in memory, so an answer takes a fraction of this; what the span has to
/// be is long enough that a loaded host never decides the outcome, and short enough that it
/// bites well before any cap the run itself is under, so a stage that has stopped answering is
/// reported as this row failing rather than as a hang.
const ANSWER_DEADLINE: Duration = Duration::from_secs(30);

/// The sentence API Gateway answers a call the deciding policy explicitly DENIES with.
const EXPLICIT_DENY: &str = "User is not authorized to access this resource with an explicit \
                             deny in an identity-based policy";

/// The class a refused call names in `x-amzn-errortype`, and the header it names it in.
const ERROR_TYPE_HEADER: &str = "x-amzn-errortype";
const ACCESS_DENIED_EXCEPTION: &str = "AccessDeniedException";

/// The authorizer's function, with the values this suite names written into it by
/// [`authorizer_handler`]: it records the run that reached it, decides from the token it was
/// handed AND from the authority the table still holds for that token, and names the method the
/// call addressed as the policy's resource, exactly as AWS's own Lambda-authorizer blueprint
/// does.
const AUTHORIZER_HANDLER: &str = r#"
import os

import boto3


def handler(event, context):
    table = os.environ["TABLE"]
    client = boto3.client("dynamodb")
    client.put_item(
        TableName=table,
        Item={"pk": {"S": "RUN_ITEM_KEY"}, "run": {"S": context.aws_request_id}},
    )
    token = event.get("authorizationToken") or ""
    withdrawn = "Item" in client.get_item(
        TableName=table,
        Key={"pk": {"S": "REVOKED_KEY_PREFIX" + token}},
        ConsistentRead=True,
    )
    allowed = token == "ADMITTED_TOKEN_VALUE" and not withdrawn
    return {
        "principalId": "probe-user",
        "policyDocument": {
            "Version": "2012-10-17",
            "Statement": [
                {
                    "Action": "execute-api:Invoke",
                    "Effect": "Allow" if allowed else "Deny",
                    "Resource": event["methodArn"],
                }
            ],
        },
    }
"#;

/// The function behind the method: its ONLY observable effect is the item it puts in the table,
/// so a run of it is observable in DynamoDB and a call that never reached it leaves nothing.
const BACKEND_HANDLER: &str = r#"
import json
import os

import boto3


def handler(event, context):
    parameters = event.get("queryStringParameters") or {}
    key = parameters.get("key") or "no-key"
    boto3.client("dynamodb").put_item(
        TableName=os.environ["TABLE"],
        Item={"pk": {"S": key}, "verb": {"S": event.get("httpMethod") or ""}},
    )
    return {
        "statusCode": 200,
        "headers": {"Content-Type": "application/json"},
        "body": json.dumps({"ok": True}),
    }
"#;

/// The authorizer's source with this suite's own item keys and admitted value in it, so the
/// handler and the assertions below cannot drift apart.
fn authorizer_handler() -> String {
    AUTHORIZER_HANDLER
        .replace("RUN_ITEM_KEY", RUN_ITEM)
        .replace("REVOKED_KEY_PREFIX", REVOKED_PREFIX)
        .replace("ADMITTED_TOKEN_VALUE", ADMITTED_TOKEN)
}

/// One answered request: its status, its headers and its body verbatim.
struct Answered {
    status: u16,
    headers: http::HeaderMap,
    body: Bytes,
}

impl Answered {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }

    /// The sentence a refused answer carries: a gateway response words it under `message` or
    /// under `Message` depending on which response it is, so both spellings are read.
    fn message(&self) -> String {
        let body = self.json();
        for name in ["message", "Message"] {
            if let Some(message) = body.get(name).and_then(Value::as_str) {
                return message.to_string();
            }
        }
        self.text()
    }

    fn summary(&self) -> String {
        format!("{} {}", self.status, self.text())
    }
}

/// The emulator as it is ASSEMBLED, on one engine: both functions run on the Lambda this router
/// mounts, and the table the authorizer reads and the backend writes is the one this suite reads.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<::engine::InMemoryEngine> = Arc::new(::engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // Signature verification belongs to the emulator, not to this check: the credential scope is
    // what routes an SDK request, and an invoke of the deployed stage carries none at all, as a
    // client of that URL sends none.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`. The signature itself is
/// never checked here.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{signing_name}/\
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
) -> Answered {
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
    Answered {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// One CloudFormation call over its awsQuery wire, which has to be accepted.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let answered = dispatch(
        router,
        "POST",
        &format!("cloudformation.{REGION}.amazonaws.com"),
        "/",
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("authorization", &authorization("cloudformation")),
        ],
        Bytes::from(body),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "setup: CloudFormation {action} must answer 200, got {}",
        answered.summary()
    );
    answered.text()
}

/// One AWS Lambda call over its `restJson1` wire.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answered {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    dispatch(
        router,
        method,
        &format!("lambda.{REGION}.amazonaws.com"),
        path,
        &[
            ("content-type", "application/json"),
            ("authorization", &authorization("lambda")),
        ],
        Bytes::from(payload),
    )
    .await
}

/// One Amazon DynamoDB call over its `awsJson1_0` wire.
async fn dynamodb(router: &MultiServiceRouter, operation: &str, body: Value) -> Answered {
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

/// One DynamoDB call that has to be accepted.
async fn accepted_dynamodb(
    router: &MultiServiceRouter,
    what: &str,
    operation: &str,
    body: Value,
) -> Value {
    let answered = dynamodb(router, operation, body).await;
    assert_eq!(
        answered.status,
        200,
        "{what}: DynamoDB {operation} must answer 200, got {}",
        answered.summary()
    );
    answered.json()
}

/// One API Gateway control-plane call that has to answer `expected`.
async fn apigw(
    router: &MultiServiceRouter,
    what: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    expected: u16,
) -> Value {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let answered = dispatch(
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
        answered.status,
        expected,
        "{what}: must answer HTTP {expected}, got {}",
        answered.summary()
    );
    answered.json()
}

/// A required string member of a response body.
fn as_str(what: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("setup {what:?}: must carry a non-empty {member:?}, got {body}"))
}

/// The template the suite deploys: the two handlers, archived into deployment packages by
/// CloudFormation — which is how a function whose handler is written here comes to exist at all
/// — and the table both of them reach, named to each through the environment variable the
/// transform carries through.
fn template() -> String {
    let function = |source: String| {
        json!({
            "Type": "AWS::Serverless::Function",
            "Properties": {
                "Runtime": "python3.12",
                "Handler": "index.handler",
                "Timeout": FUNCTION_TIMEOUT,
                "InlineCode": source,
                "Environment": { "Variables": { "TABLE": { "Ref": TABLE_RESOURCE } } },
                "Policies": [
                    { "DynamoDBCrudPolicy": { "TableName": { "Ref": TABLE_RESOURCE } } },
                ],
            },
        })
    };
    json!({
        "Transform": "AWS::Serverless-2016-10-31",
        "Resources": {
            BACKEND_RESOURCE: function(BACKEND_HANDLER.to_string()),
            AUTHORIZER_RESOURCE: function(authorizer_handler()),
            TABLE_RESOURCE: {
                "Type": "AWS::Serverless::SimpleTable",
                "Properties": { "PrimaryKey": { "Name": HASH_KEY, "Type": "String" } },
            },
        },
    })
    .to_string()
}

/// The ARN Lambda reports for `name`, once it reports it `Active` — a transition that service
/// owes, so this looks until it reports it rather than sleeping a span on its behalf.
async fn active_function_arn(router: &MultiServiceRouter, name: &str) -> String {
    let deadline = Instant::now() + BUDGET;
    let configuration = loop {
        let reported = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{name}/configuration"),
            None,
        )
        .await
        .json();
        if reported.get("State").and_then(Value::as_str) == Some("Active")
            || Instant::now() >= deadline
        {
            break reported;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    };
    assert_eq!(
        configuration.get("State").and_then(Value::as_str),
        Some("Active"),
        "setup: Lambda must report {name:?} Active, got {configuration}"
    );
    as_str("GetFunctionConfiguration", &configuration, "FunctionArn")
}

/// Look until DynamoDB first reports `table` `ACTIVE` — "you can perform read and write
/// operations only on an ACTIVE table" — which is that service's own transition.
async fn wait_until_table_active(router: &MultiServiceRouter, table: &str) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let described = dynamodb(router, "DescribeTable", json!({ "TableName": table }))
            .await
            .json();
        let status = described
            .get("Table")
            .and_then(|table| table.get("TableStatus"))
            .and_then(Value::as_str);
        if status == Some("ACTIVE") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: DynamoDB must report {table:?} ACTIVE, got {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Grant `apigateway.amazonaws.com` the invocation of `name`, scoped to the methods and the
/// authorizers of `api` — the `aws:SourceArn` such a grant is narrowed by, as a client scripts
/// it.
async fn grant(router: &MultiServiceRouter, name: &str, statement: &str, api: &str) {
    let granted = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{name}/policy"),
        Some(json!({
            "StatementId": statement,
            "Action": "lambda:InvokeFunction",
            "Principal": "apigateway.amazonaws.com",
            "SourceArn": format!("arn:aws:execute-api:{REGION}:{ACCOUNT}:{api}/*/*"),
        })),
    )
    .await;
    assert_eq!(
        granted.status,
        201,
        "setup: AddPermission({name:?}) must answer 201, got {}",
        granted.summary()
    );
}

/// The item `table` holds under `key`, read through DynamoDB's own strongly consistent `GetItem`,
/// or `None` when it holds none — which is what "the integration never ran" looks like to a
/// client of the backend's store.
async fn item_under(router: &MultiServiceRouter, table: &str, key: &str) -> Option<Value> {
    accepted_dynamodb(
        router,
        &format!("the item under {key:?}"),
        "GetItem",
        json!({
            "TableName": table,
            "Key": { HASH_KEY: { "S": key } },
            "ConsistentRead": true,
        }),
    )
    .await
    .get("Item")
    .cloned()
}

/// The run the authorizer's function last recorded, or `None` while it has never run: the value
/// changes exactly when the function was invoked again.
async fn recorded_run(router: &MultiServiceRouter, table: &str) -> Option<String> {
    item_under(router, table, RUN_ITEM)
        .await
        .and_then(|item| {
            item.get(RUN_MEMBER)
                .and_then(|value| value.get("S"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
}

/// What the suite does to the authority the authorizer's function decides from, before a row's
/// request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Authority {
    /// Left exactly as the row before it left it.
    Unchanged,
    /// The admitted value's authority is withdrawn, so the function would deny it from now on.
    Withdrawn,
    /// It is given back, so the function would admit it again.
    Restored,
}

/// One row: what it changes before the request, whether it flushes what the stage holds, what the
/// request presents at the identity source, and what the stage owes it.
struct Row {
    case: &'static str,
    authority: Authority,
    /// Whether `FlushStageAuthorizersCache` is called before the request.
    flushed: bool,
    token: &'static str,
    status: u16,
    /// The sentence a refused answer carries, or `None` for a row the integration serves.
    message: Option<&'static str>,
    /// Whether the method's integration — the backend function, and so its write — runs.
    integration_runs: bool,
    /// Whether the authorizer's own function is invoked for this request, or the stage decides it
    /// from what it already holds.
    authorizer_runs: bool,
}

/// The table the rule is asserted over, in order.
const ROWS: &[Row] = &[
    Row {
        case: "the admitted token's first request, which the stage holds nothing for",
        authority: Authority::Unchanged,
        flushed: false,
        token: ADMITTED_TOKEN,
        status: 200,
        message: None,
        integration_runs: true,
        authorizer_runs: true,
    },
    Row {
        case: "the same token again, decided by what the stage holds for it",
        authority: Authority::Unchanged,
        flushed: false,
        token: ADMITTED_TOKEN,
        status: 200,
        message: None,
        integration_runs: true,
        authorizer_runs: false,
    },
    Row {
        case: "the same token once its authority was withdrawn, still inside the held window",
        authority: Authority::Withdrawn,
        flushed: false,
        token: ADMITTED_TOKEN,
        status: 200,
        message: None,
        integration_runs: true,
        authorizer_runs: false,
    },
    Row {
        case: "another token, which the held result decides nothing for",
        authority: Authority::Unchanged,
        flushed: false,
        token: OTHER_TOKEN,
        status: 403,
        message: Some(EXPLICIT_DENY),
        integration_runs: false,
        authorizer_runs: true,
    },
    Row {
        case: "that other token again, decided by the deny the stage now holds for it",
        authority: Authority::Unchanged,
        flushed: false,
        token: OTHER_TOKEN,
        status: 403,
        message: Some(EXPLICIT_DENY),
        integration_runs: false,
        authorizer_runs: false,
    },
    Row {
        case: "the withdrawn token once the stage's held results were flushed",
        authority: Authority::Unchanged,
        flushed: true,
        token: ADMITTED_TOKEN,
        status: 403,
        message: Some(EXPLICIT_DENY),
        integration_runs: false,
        authorizer_runs: true,
    },
    Row {
        case: "that withdrawn token again, now that the refusal is what the stage holds",
        authority: Authority::Unchanged,
        flushed: false,
        token: ADMITTED_TOKEN,
        status: 403,
        message: Some(EXPLICIT_DENY),
        integration_runs: false,
        authorizer_runs: false,
    },
    Row {
        case: "the token with its authority back, once the held results were flushed again",
        authority: Authority::Restored,
        flushed: true,
        token: ADMITTED_TOKEN,
        status: 200,
        message: None,
        integration_runs: true,
        authorizer_runs: true,
    },
];

/// RULE: a `CUSTOM`-gated method of a deployed stage answers every request with the policy that
/// decided it — the one its authorizer's function just returned, or the one the stage still holds
/// for the value the request presented — and takes that decision before dispatching the
/// integration, so a refused request leaves no item in the table the backend would have written.
#[test]
fn a_held_token_authorizer_result_decides_each_token_until_a_flush_ends_it() {
    std::thread::Builder::new()
        .name("apigateway-held-authorizer-result".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            // The MULTI-THREADED flavour the emulator serves on (`core/router/src/main.rs`),
            // because one invoke here drives two nested in-process calls on it — the authorizer's
            // invocation and the integration's — and each of those handlers drives a third, its
            // own read or write of the table.
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                // The IO and TIME drivers a service's background work needs.
                .enable_all()
                .build()
                .expect("build a multi-thread runtime");
            runtime.block_on(suite());
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread must not panic");
}

async fn suite() {
    let router = emulator();

    // 1. The stack: both functions and the table they reach.
    let body = template();
    cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &body),
            // A template declaring a macro is acknowledged with CAPABILITY_AUTO_EXPAND, and the
            // role the transform synthesizes for each function with CAPABILITY_IAM.
            ("Capabilities.member.1", "CAPABILITY_IAM"),
            ("Capabilities.member.2", "CAPABILITY_AUTO_EXPAND"),
        ],
    )
    .await;
    let (reached, described) = wait_for_stack_status(&router, STACK, CREATE_COMPLETE).await;
    assert_eq!(
        reached, CREATE_COMPLETE,
        "setup: the stack must reach {CREATE_COMPLETE}, got {described}"
    );
    let resources =
        cloudformation(&router, "DescribeStackResources", &[("StackName", STACK)]).await;
    let physical: BTreeMap<String, String> = physical_ids_of(&resources);
    let named = |logical: &str| {
        physical
            .get(logical)
            .cloned()
            .unwrap_or_else(|| panic!("setup: no physical id for {logical:?}, got {physical:?}"))
    };
    let backend = named(BACKEND_RESOURCE);
    let authorizer_function = named(AUTHORIZER_RESOURCE);
    let table = named(TABLE_RESOURCE);
    let backend_arn = active_function_arn(&router, &backend).await;
    let authorizer_arn = active_function_arn(&router, &authorizer_function).await;
    wait_until_table_active(&router, &table).await;

    // 2. The api, exactly as a CLI deployment builds one: the resource, the TOKEN authorizer
    //    whose results are HELD, the gated method, the proxy integration, the grants and the
    //    deployment that mints the stage.
    let api_record = apigw(
        &router,
        "setup CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": API_UNDER_TEST })),
        201,
    )
    .await;
    let api = as_str("CreateRestApi", &api_record, "id");
    let root = as_str("CreateRestApi", &api_record, "rootResourceId");
    let resource = apigw(
        &router,
        "setup CreateResource",
        "POST",
        &format!("/restapis/{api}/resources/{root}"),
        Some(json!({ "pathPart": RESOURCE_PATH })),
        201,
    )
    .await;
    let resource_id = as_str("CreateResource", &resource, "id");
    let authorizer = apigw(
        &router,
        "setup CreateAuthorizer",
        "POST",
        &format!("/restapis/{api}/authorizers"),
        Some(json!({
            "name": "token-gate",
            "type": "TOKEN",
            "identitySource": format!("method.request.header.{TOKEN_HEADER}"),
            "authorizerUri": format!(
                "arn:aws:apigateway:{REGION}:lambda:path/2015-03-31/functions/{authorizer_arn}/\
                 invocations"
            ),
            // Greater than zero, so what the function returns for one identity is HELD under it:
            // the rows differ in what is held and in what ends it, not in the policy the
            // function would return.
            "authorizerResultTtlInSeconds": HELD_TTL,
        })),
        201,
    )
    .await;
    let authorizer_id = as_str("CreateAuthorizer", &authorizer, "id");
    assert_eq!(
        authorizer
            .get("authorizerResultTtlInSeconds")
            .and_then(Value::as_u64),
        Some(HELD_TTL),
        "setup: the authorizer must hold its results for {HELD_TTL}s, got {authorizer}"
    );
    grant(&router, &authorizer_function, "apigw-authorizer", &api).await;
    grant(&router, &backend, "apigw-backend", &api).await;
    let method = format!("/restapis/{api}/resources/{resource_id}/methods/{VERB}");
    apigw(
        &router,
        "setup PutMethod",
        "PUT",
        &method,
        Some(json!({ "authorizationType": "CUSTOM", "authorizerId": authorizer_id })),
        201,
    )
    .await;
    apigw(
        &router,
        "setup PutIntegration",
        "PUT",
        &format!("{method}/integration"),
        Some(json!({
            "type": "AWS_PROXY",
            // `integrationHttpMethod` travels under its `jsonName`, which is what
            // `smithy_query(query="operation",operation="PutIntegration")` reports.
            "httpMethod": "POST",
            "uri": format!(
                "arn:aws:apigateway:{REGION}:lambda:path/2015-03-31/functions/{backend_arn}/\
                 invocations"
            ),
        })),
        201,
    )
    .await;
    apigw(
        &router,
        "setup CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    )
    .await;

    // 3. The rows. Each one presents its own value at the identity source and names the item the
    //    backend would write for it, so what the table holds is read per row — and each row's own
    //    witness of whether the function ran is the run it recorded.
    let invoke_host = format!("{api}.execute-api.{REGION}.amazonaws.com");
    let revocation = format!("{REVOKED_PREFIX}{ADMITTED_TOKEN}");
    // Every key the rows have addressed so far, with whether the table owes an item under it.
    let mut owed: Vec<(String, bool)> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let key = format!("marker-{index}");

        match row.authority {
            Authority::Unchanged => {}
            Authority::Withdrawn => {
                accepted_dynamodb(
                    &router,
                    &format!("case {case:?}"),
                    "PutItem",
                    json!({
                        "TableName": table,
                        "Item": { HASH_KEY: { "S": revocation.as_str() } },
                    }),
                )
                .await;
            }
            Authority::Restored => {
                accepted_dynamodb(
                    &router,
                    &format!("case {case:?}"),
                    "DeleteItem",
                    json!({
                        "TableName": table,
                        "Key": { HASH_KEY: { "S": revocation.as_str() } },
                    }),
                )
                .await;
            }
        }
        if row.flushed {
            apigw(
                &router,
                &format!("case {case:?}: FlushStageAuthorizersCache"),
                "DELETE",
                &format!("/restapis/{api}/stages/{STAGE}/cache/authorizers"),
                None,
                202,
            )
            .await;
        }

        let ran_before = recorded_run(&router, &table).await;
        // EVERY request earns a terminal answer: the gate answers its own refusals rather than
        // leaving the client waiting on an authorizer, so a request that never terminates is this
        // row FAILING with its own case named, not the suite hanging.
        let answered = tokio::time::timeout(
            ANSWER_DEADLINE,
            dispatch(
                &router,
                VERB,
                &invoke_host,
                &format!("/{STAGE}/{RESOURCE_PATH}?{KEY_PARAMETER}={key}"),
                &[(TOKEN_HEADER, row.token)],
                Bytes::new(),
            ),
        )
        .await
        .unwrap_or_else(|_elapsed| {
            panic!("case {case:?}: the stage never answered the request at all")
        });

        assert_eq!(
            answered.status, row.status,
            "case {case:?}: expected HTTP {} from the stage, got {}",
            row.status,
            answered.summary()
        );
        match row.message {
            Some(sentence) => assert_eq!(
                answered.message(),
                sentence,
                "case {case:?}: expected the refusal {sentence:?}, got {}",
                answered.summary()
            ),
            None => assert_eq!(
                answered.json(),
                json!({ "ok": true }),
                "case {case:?}: expected the integration's own answer, got {}",
                answered.summary()
            ),
        }
        if row.status == 403 {
            assert_eq!(
                answered.header(ERROR_TYPE_HEADER).as_deref(),
                Some(ACCESS_DENIED_EXCEPTION),
                "case {case:?}: expected {ERROR_TYPE_HEADER:?} to name \
                 {ACCESS_DENIED_EXCEPTION:?}, got {:?}",
                answered.header(ERROR_TYPE_HEADER)
            );
        }

        // WHO decided it: the authorizer's function recorded a new run only where the stage held
        // nothing usable for the presented value. The answer above is terminal, so this reading
        // waits on nothing.
        let ran_after = recorded_run(&router, &table).await;
        assert_eq!(
            ran_after != ran_before,
            row.authorizer_runs,
            "case {case:?}: expected the authorizer's function to {} invoked for this request, \
             got the recorded run {ran_before:?} then {ran_after:?}",
            if row.authorizer_runs {
                "be"
            } else {
                "NOT be"
            }
        );
        assert!(
            ran_after.is_some(),
            "case {case:?}: expected the authorizer's recorded run to be readable, got none"
        );

        // What the BACKEND did: the item this row names is in the table only where the deciding
        // policy admitted the call, and every key the rows before it addressed still reads the
        // same way.
        owed.push((key, row.integration_runs));
        for (written, expected) in &owed {
            let held = item_under(&router, &table, written).await;
            let wanted =
                expected.then(|| json!({ HASH_KEY: { "S": written }, VERB_MEMBER: { "S": VERB } }));
            assert_eq!(
                held, wanted,
                "case {case:?}: expected the table to hold {wanted:?} under {written:?}, got \
                 {held:?}"
            );
        }
    }
}
