// SPDX-License-Identifier: CC0-1.0

//! What a function's TENANCY configuration rules out, and what an invocation's `TenantId`,
//! `ClientContext` and payload are held to, end to end over the invoking surface.
//!
//! RULE 1: tenant isolation dedicates each execution environment of a function to ONE tenant
//! ("Tenant isolation mode allows for invocation to be sent to a corresponding execution
//! environment dedicated to a specific tenant ID", `TenancyConfig$TenantIsolationMode`), so a
//! function configured for it may have none of the features that serve an invocation out of an
//! environment no tenant's invocation keyed: a function URL, provisioned concurrency, or
//! SnapStart. Each operation that would configure one of them refuses it and configures
//! nothing.
//!
//! RULE 2: the tenant requirement runs in BOTH directions, and only for a call that enters an
//! execution environment: an invocation that runs an isolated function has to name its tenant,
//! a dry run — which "validate[s] parameter values and verif[ies] that the user or role has
//! permission to invoke the function" and runs nothing — does not, and an invocation that names
//! a tenant of a function configured for no tenancy is refused.
//!
//! RULE 3: a `ClientContext` is "up to 3,583 bytes of base64-encoded data about the invoking
//! client to pass to the function in the context object" — a quota on the DATA that value
//! carries, where it is DELIVERED, which is the synchronous invocation. An asynchronous
//! invocation's answer "only includes a status code" and the event it queues is not that
//! request, so it accepts whatever the request carried and the handler of its delivery sees
//! none.
//!
//! RULE 4: the response-streaming invocation is synchronous, so its request is held to the 6 MB
//! synchronous payload quota, refused before any handler runs.
//!
//! The rows of each table differ along what its rule generalises over: the feature configured
//! and whether the function is isolated (1), the direction of the tenant requirement and the
//! invocation type (2), the size of the context and whether it is delivered (3), and the size
//! of the payload (4).
//!
//! The suites that RUN handlers take the one invocation stream those suites share
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]): this emulator serves a
//! bounded number of runs at once.

use std::io::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::{
    AsyncInvocationOutcome, ComAmazonawsLambdaAwsgirapiserviceState,
};
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// Where `CreateFunction` is bound, and where the function-URL and provisioned-concurrency
/// families are bound (`smithy_query(query="digest")`: `/2021-10-31/functions/{FunctionName}/url`
/// and `/2019-09-30/functions/{FunctionName}/provisioned-concurrency`).
const FUNCTIONS_URI: &str = "/2015-03-31/functions";
/// See [`FUNCTIONS_URI`].
const URL_FUNCTIONS_URI: &str = "/2021-10-31/functions";
/// See [`FUNCTIONS_URI`].
const PROVISIONED_FUNCTIONS_URI: &str = "/2019-09-30/functions";

/// The router picks a service by the SigV4 credential scope's service field. Nothing in it is
/// verified: this harness turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The tenant isolation mode the model declares (`TenantIsolationMode`: `PER_TENANT`).
const PER_TENANT: &str = "PER_TENANT";

/// A tenant satisfying `TenantId`'s pattern (`^[a-zA-Z0-9\._:\/=+\-@ ]+$`, length 1..256).
const TENANT: &str = "tenant-alpha";

/// The header `TenantId` is bound to (`smithy_query(query="operation",operation="Invoke")`).
const TENANT_HEADER: &str = "x-amz-tenant-id";

/// The header `InvocationType` is bound to, and the header `ClientContext` is bound to.
const INVOCATION_TYPE_HEADER: &str = "x-amz-invocation-type";
/// See [`INVOCATION_TYPE_HEADER`].
const CLIENT_CONTEXT_HEADER: &str = "x-amz-client-context";

/// The modelled 400 a precondition of the function's configuration is refused with
/// (`InvalidParameterValueException`, `httpError` 400).
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// The modelled 400 a `ClientContext` this service will not accept is refused with
/// (`InvalidRequestContentException`, `httpError` 400).
const INVALID_REQUEST_CONTENT: &str = "InvalidRequestContentException";

/// The error code and status AWS answers an oversize response-streaming payload with.
const REQUEST_ENTITY_TOO_LARGE: &str = "RequestEntityTooLargeException";
/// See [`REQUEST_ENTITY_TOO_LARGE`].
const TOO_LARGE_STATUS: u16 = 413;

/// "For synchronous invocations, the maximum payload size is 6 MB" (the model's own `Invoke`
/// documentation), which the response-streaming invocation's request is held to.
const MAX_SYNCHRONOUS_PAYLOAD_BYTES: usize = 6 * 1024 * 1024;

/// The runtime every function below runs, which is one SnapStart supports (Python 3.12 and
/// later, from AWS's SnapStart documentation).
const RUNTIME: &str = "python3.12";

/// How long a wait for work the CLOCK owes keeps looking. A ceiling on PATIENCE, never a span
/// anything here counts on.
const BUDGET: Duration = Duration::from_secs(120);

/// How long between two looks while waiting.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The handler the client-context rows run: it RAISES when a client context reached it, so the
/// outcome of a delivery says whether the context was delivered at all.
const CONTEXT_HANDLER_SOURCE: &str = r#"
def handler(event, context):
    carried = getattr(context, "client_context", None)
    if carried is not None:
        raise RuntimeError("a client context reached the handler")
    return {"context_none": True}
"#;

/// What a dispatched request answered.
struct Answer {
    status: u16,
    body: bytes::Bytes,
}

impl Answer {
    /// The body text: the handler's payload for a served invocation, the error envelope for a
    /// refused one.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    /// The wire error code of a refusal (`__type` of this service's envelope), or `""`.
    fn error_code(&self) -> String {
        let parsed: Value = serde_json::from_slice(&self.body).unwrap_or(Value::Null);
        parsed
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_string()
    }

    /// The `Message` or `message` member of a refusal, or `""`.
    fn error_message(&self) -> String {
        let parsed: Value = serde_json::from_slice(&self.body).unwrap_or(Value::Null);
        parsed
            .get("Message")
            .or_else(|| parsed.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// One service mounted on its own engine, reached the way the production router reaches it.
fn router_on(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(engine)));
    router
}

/// A .zip deployment package holding `source` as `index.py`.
fn package(source: &str) -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("index.py", options)
            .expect("the entry starts");
        writer
            .write_all(source.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    buffer.into_inner()
}

/// Dispatch one request with a JSON body and the headers `headers` names.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: &Value,
    headers: &[(&str, &str)],
) -> Answer {
    let payload = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(body).expect("the test request body must serialize")
    };
    bytes_call(router, method, uri, payload, headers).await
}

/// Dispatch one request whose body is exactly `payload`.
async fn bytes_call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    payload: Vec<u8>,
    headers: &[(&str, &str)],
) -> Answer {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("http://lambda.us-east-1.amazonaws.com{uri}"))
        .header("host", "lambda.us-east-1.amazonaws.com")
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json");
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(bytes::Bytes::from(payload))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        body,
    }
}

/// `CreateFunction` for `name`, tenant-isolated when `isolated`, applying SnapStart when
/// `snap_start` — the answer as it came, because some rows expect a refusal.
async fn create_function(
    router: &MultiServiceRouter,
    name: &str,
    isolated: bool,
    snap_start: bool,
    source: &str,
) -> Answer {
    let mut body = json!({
        "FunctionName": name,
        "Role": ROLE,
        "Runtime": RUNTIME,
        "Handler": "index.handler",
        "Timeout": 30,
        "Code": {
            "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(source)),
        },
    });
    if isolated {
        body["TenancyConfig"] = json!({ "TenantIsolationMode": PER_TENANT });
    }
    if snap_start {
        body["SnapStart"] = json!({ "ApplyOn": "PublishedVersions" });
    }
    call(router, "POST", FUNCTIONS_URI, &body, &[]).await
}

/// Make every function's activation due, so nothing here waits for a span the service already
/// owes a function it created.
fn make_functions_active(engine: &Arc<engine::InMemoryEngine>) {
    let state = engine.state::<ComAmazonawsLambdaAwsgirapiserviceState>();
    let mut store = state.lock();
    let past = SystemTime::now() - Duration::from_secs(1);
    for function in store.functions.values_mut() {
        function.active_due = past;
    }
}

/// A base64 client context whose DOCUMENT is exactly `bytes` bytes — which is what the quota
/// holds, the base64 around it being a third longer (four characters per three bytes, RFC
/// 4648 §4).
fn client_context_of(bytes: usize) -> String {
    let overhead = r#"{"custom":{"k":""}}"#.len();
    let document = format!(
        r#"{{"custom":{{"k":"{}"}}}}"#,
        "x".repeat(bytes.saturating_sub(overhead))
    );
    assert_eq!(
        document.len(),
        bytes,
        "the case builder produced a {}-byte document, expected {bytes}",
        document.len()
    );
    base64::engine::general_purpose::STANDARD.encode(document)
}

/// The size of the DOCUMENT a client context carries, which is what the quota holds and what
/// its refusal states.
fn context_document_bytes(encoded: &str) -> usize {
    base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map(|bytes| bytes.len())
        .unwrap_or_default()
}

/// RULE 1: a tenant-isolated function may have no function URL, no provisioned concurrency and
/// no SnapStart, and a function configured for no tenancy may have each of them.
#[tokio::test]
async fn a_tenant_isolated_function_may_not_have_a_url_provisioned_concurrency_or_snapstart() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    // (case, the function, isolated)
    let functions: &[(&str, &str, bool)] = &[
        ("a tenant-isolated function", "isolated-features", true),
        ("a function configured for no tenancy", "plain-features", false),
    ];
    for (case, name, isolated) in functions {
        let created = create_function(&router, name, *isolated, false, CONTEXT_HANDLER_SOURCE).await;
        assert_eq!(
            created.status,
            201,
            "case {case:?}: CreateFunction must succeed, got {} {}",
            created.status,
            created.text()
        );
    }
    make_functions_active(&engine);

    for (case, name, isolated) in functions {
        // A FUNCTION URL.
        let url = call(
            &router,
            "POST",
            &format!("{URL_FUNCTIONS_URI}/{name}/url"),
            &json!({ "AuthType": "AWS_IAM" }),
            &[],
        )
        .await;
        if *isolated {
            assert_eq!(
                (url.status, url.error_code().as_str()),
                (400, INVALID_PARAMETER),
                "case {case:?} with a function URL: expected 400 {INVALID_PARAMETER}, got {} {}",
                url.status,
                url.text()
            );
            let read_back = call(
                &router,
                "GET",
                &format!("{URL_FUNCTIONS_URI}/{name}/url"),
                &Value::Null,
                &[],
            )
            .await;
            assert_eq!(
                read_back.status,
                404,
                "case {case:?}: a refused create configures no URL, got {} {}",
                read_back.status,
                read_back.text()
            );
        } else {
            assert_eq!(
                url.status,
                201,
                "case {case:?} with a function URL: expected 201, got {} {}",
                url.status,
                url.text()
            );
        }

        // PROVISIONED CONCURRENCY, on a published version of each function.
        let published = call(
            &router,
            "POST",
            &format!("{FUNCTIONS_URI}/{name}/versions"),
            &Value::Null,
            &[],
        )
        .await;
        assert_eq!(
            published.status,
            201,
            "case {case:?}: PublishVersion must succeed, got {} {}",
            published.status,
            published.text()
        );
        let provisioned = call(
            &router,
            "PUT",
            &format!("{PROVISIONED_FUNCTIONS_URI}/{name}/provisioned-concurrency?Qualifier=1"),
            &json!({ "ProvisionedConcurrentExecutions": 1 }),
            &[],
        )
        .await;
        if *isolated {
            assert_eq!(
                (provisioned.status, provisioned.error_code().as_str()),
                (400, INVALID_PARAMETER),
                "case {case:?} with provisioned concurrency: expected 400 {INVALID_PARAMETER}, \
                 got {} {}",
                provisioned.status,
                provisioned.text()
            );
            let read_back = call(
                &router,
                "GET",
                &format!("{PROVISIONED_FUNCTIONS_URI}/{name}/provisioned-concurrency?Qualifier=1"),
                &Value::Null,
                &[],
            )
            .await;
            assert_eq!(
                read_back.status,
                404,
                "case {case:?}: a refused call provisions nothing, got {} {}",
                read_back.status,
                read_back.text()
            );
        } else {
            assert_eq!(
                provisioned.status,
                202,
                "case {case:?} with provisioned concurrency: expected 202, got {} {}",
                provisioned.status,
                provisioned.text()
            );
        }

        // SNAPSTART, applied by an update to the function that exists.
        let updated = call(
            &router,
            "PUT",
            &format!("{FUNCTIONS_URI}/{name}/configuration"),
            &json!({ "SnapStart": { "ApplyOn": "PublishedVersions" } }),
            &[],
        )
        .await;
        let expected = if *isolated { 400 } else { 200 };
        assert_eq!(
            updated.status,
            expected,
            "case {case:?} with SnapStart: expected {expected}, got {} {}",
            updated.status,
            updated.text()
        );
        if *isolated {
            assert_eq!(
                updated.error_code(),
                INVALID_PARAMETER,
                "case {case:?} with SnapStart: expected {INVALID_PARAMETER}, got {}",
                updated.text()
            );
            let read_back = call(
                &router,
                "GET",
                &format!("{FUNCTIONS_URI}/{name}/configuration"),
                &Value::Null,
                &[],
            )
            .await;
            let configured: Value = serde_json::from_slice(&read_back.body).unwrap_or(Value::Null);
            assert!(
                configured.pointer("/SnapStart/ApplyOn")
                    != Some(&Value::String("PublishedVersions".to_string())),
                "case {case:?}: a refused update applies no SnapStart, got {}",
                read_back.text()
            );
        }
    }

    // SNAPSTART and tenant isolation asked for by ONE create: refused, and no function made.
    let both = create_function(&router, "isolated-snapstart", true, true, CONTEXT_HANDLER_SOURCE)
        .await;
    assert_eq!(
        (both.status, both.error_code().as_str()),
        (400, INVALID_PARAMETER),
        "case \"a create asking for SnapStart and tenant isolation\": expected 400 \
         {INVALID_PARAMETER}, got {} {}",
        both.status,
        both.text()
    );
    let absent = call(
        &router,
        "GET",
        &format!("{FUNCTIONS_URI}/isolated-snapstart"),
        &Value::Null,
        &[],
    )
    .await;
    assert_eq!(
        absent.status,
        404,
        "case \"a create asking for SnapStart and tenant isolation\": a refused create makes no \
         function, got {} {}",
        absent.status,
        absent.text()
    );

    // The CONTROL for that create: SnapStart alone, on a runtime that supports it, is created.
    let snap_only =
        create_function(&router, "snapstart-only", false, true, CONTEXT_HANDLER_SOURCE).await;
    assert_eq!(
        snap_only.status,
        201,
        "case \"a create asking for SnapStart alone\": expected 201, got {} {}",
        snap_only.status,
        snap_only.text()
    );
}

/// One row of the tenant table: which function is invoked, how, with which tenant, and what
/// the call must be answered.
struct TenantRow {
    case: &'static str,
    function: &'static str,
    /// What the call named as its `InvocationType`, and `None` for the modelled default.
    invocation_type: Option<&'static str>,
    tenant: Option<&'static str>,
    status: u16,
    /// The wire error code a refused row carries, and `""` for a served one.
    code: &'static str,
}

/// RULE 2: the tenant a call names is held to the configuration of the function it addressed,
/// in both directions, and only where the call enters an execution environment.
#[tokio::test]async fn an_invocations_tenant_is_held_to_the_functions_tenancy_configuration() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    for (name, isolated) in [("isolated-tenant", true), ("plain-tenant", false)] {
        let created = create_function(&router, name, isolated, false, CONTEXT_HANDLER_SOURCE).await;
        assert_eq!(
            created.status,
            201,
            "CreateFunction for {name:?} must succeed, got {} {}",
            created.status,
            created.text()
        );
    }
    make_functions_active(&engine);

    let rows: &[TenantRow] = &[
        TenantRow {
            case: "an isolated function, run with no tenant",
            function: "isolated-tenant",
            invocation_type: None,
            tenant: None,
            status: 400,
            code: INVALID_PARAMETER,
        },
        TenantRow {
            case: "an isolated function, dry-run with no tenant",
            function: "isolated-tenant",
            invocation_type: Some("DryRun"),
            tenant: None,
            status: 204,
            code: "",
        },
        TenantRow {
            case: "an isolated function, dry-run with its tenant",
            function: "isolated-tenant",
            invocation_type: Some("DryRun"),
            tenant: Some(TENANT),
            status: 204,
            code: "",
        },
        TenantRow {
            case: "a function with no tenancy, run with a tenant",
            function: "plain-tenant",
            invocation_type: None,
            tenant: Some(TENANT),
            status: 400,
            code: INVALID_PARAMETER,
        },
        TenantRow {
            case: "a function with no tenancy, dry-run with a tenant",
            function: "plain-tenant",
            invocation_type: Some("DryRun"),
            tenant: Some(TENANT),
            status: 400,
            code: INVALID_PARAMETER,
        },
        TenantRow {
            case: "a function with no tenancy, queued with a tenant",
            function: "plain-tenant",
            invocation_type: Some("Event"),
            tenant: Some(TENANT),
            status: 400,
            code: INVALID_PARAMETER,
        },
        TenantRow {
            case: "a function with no tenancy, dry-run with no tenant",
            function: "plain-tenant",
            invocation_type: Some("DryRun"),
            tenant: None,
            status: 204,
            code: "",
        },
    ];
    for row in rows {
        let case = row.case;
        let mut headers: Vec<(&str, &str)> = Vec::new();
        if let Some(invocation_type) = row.invocation_type {
            headers.push((INVOCATION_TYPE_HEADER, invocation_type));
        }
        if let Some(tenant) = row.tenant {
            headers.push((TENANT_HEADER, tenant));
        }
        let answered = call(
            &router,
            "POST",
            &format!("{FUNCTIONS_URI}/{}/invocations", row.function),
            &json!({ "mark": case }),
            &headers,
        )
        .await;
        assert_eq!(
            answered.status, row.status,
            "case {case:?}: expected HTTP {}, got {} {}",
            row.status,
            answered.status,
            answered.text()
        );
        if !row.code.is_empty() {
            assert_eq!(
                answered.error_code(),
                row.code,
                "case {case:?}: expected {}, got {}",
                row.code,
                answered.text()
            );
        }
    }

    // The same two directions on the RESPONSE-STREAMING entry point, which runs the function
    // whichever invocation type names it.
    let streamed = call(
        &router,
        "POST",
        "/2021-11-15/functions/plain-tenant/response-streaming-invocations",
        &json!({ "mark": "stream" }),
        &[(TENANT_HEADER, TENANT)],
    )
    .await;
    assert_eq!(
        (streamed.status, streamed.error_code().as_str()),
        (400, INVALID_PARAMETER),
        "case \"a stream of a function with no tenancy, with a tenant\": expected 400 \
         {INVALID_PARAMETER}, got {} {}",
        streamed.status,
        streamed.text()
    );
    let isolated_stream = call(
        &router,
        "POST",
        "/2021-11-15/functions/isolated-tenant/response-streaming-invocations",
        &json!({ "mark": "stream" }),
        &[],
    )
    .await;
    assert_eq!(
        (isolated_stream.status, isolated_stream.error_code().as_str()),
        (400, INVALID_PARAMETER),
        "case \"a stream of an isolated function, with no tenant\": expected 400 \
         {INVALID_PARAMETER}, got {} {}",
        isolated_stream.status,
        isolated_stream.text()
    );
}

/// RULE 3: the client context is capped exactly where it is delivered, and the asynchronous
/// invocation that delivers none accepts any size.
#[tokio::test]
async fn a_client_context_is_capped_where_it_is_delivered_and_dropped_where_it_is_not() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let created = create_function(&router, "client-context", false, false, CONTEXT_HANDLER_SOURCE)
        .await;
    assert_eq!(
        created.status,
        201,
        "CreateFunction must succeed, got {} {}",
        created.status,
        created.text()
    );
    make_functions_active(&engine);

    // The published quota is "up to 3,583 bytes" of client-context DATA, so the cases sit at
    // the quota and either side of it, measured on the document the value carries.
    const QUOTA: usize = 3_583;
    let under = client_context_of(64);
    let at_quota = client_context_of(QUOTA);
    let over = client_context_of(QUOTA + 1);
    let far_over = client_context_of(QUOTA * 4);
    // (case, the invocation type, the context, the status, the code)
    let rows: &[(&str, Option<&str>, &String, u16, &str)] = &[
        (
            "a short context, delivered",
            None,
            &under,
            200,
            "",
        ),
        (
            "the largest document the quota admits, delivered",
            None,
            &at_quota,
            200,
            "",
        ),
        (
            "the first document past the quota, delivered",
            None,
            &over,
            400,
            INVALID_REQUEST_CONTENT,
        ),
        (
            "far past the quota, delivered",
            None,
            &far_over,
            400,
            INVALID_REQUEST_CONTENT,
        ),
        (
            "the first document past the quota, on the streaming entry point",
            Some("stream"),
            &over,
            400,
            INVALID_REQUEST_CONTENT,
        ),
        (
            "far past the quota, queued",
            Some("Event"),
            &far_over,
            202,
            "",
        ),
    ];
    for (case, kind, context, status, code) in rows {
        let (uri, headers): (String, Vec<(&str, &str)>) = match kind {
            Some("stream") => (
                "/2021-11-15/functions/client-context/response-streaming-invocations".to_string(),
                vec![(CLIENT_CONTEXT_HEADER, context.as_str())],
            ),
            Some(invocation_type) => (
                format!("{FUNCTIONS_URI}/client-context/invocations"),
                vec![
                    (CLIENT_CONTEXT_HEADER, context.as_str()),
                    (INVOCATION_TYPE_HEADER, invocation_type),
                ],
            ),
            None => (
                format!("{FUNCTIONS_URI}/client-context/invocations"),
                vec![(CLIENT_CONTEXT_HEADER, context.as_str())],
            ),
        };
        let answered = call(&router, "POST", &uri, &json!({ "mark": case }), &headers).await;
        assert_eq!(
            answered.status, *status,
            "case {case:?}: expected HTTP {status}, got {} {}",
            answered.status,
            answered.text()
        );
        if !code.is_empty() {
            assert_eq!(
                answered.error_code(),
                *code,
                "case {case:?}: expected {code}, got {}",
                answered.text()
            );
            assert_eq!(
                answered.error_message(),
                format!(
                    "Size of client context ({}) exceeds maximum client context size of 3584",
                    context_document_bytes(context)
                ),
                "case {case:?}: expected the size and the limit in the sentence, got {}",
                answered.text()
            );
        }
    }

    // A SYNCHRONOUS invocation DELIVERS the context, which this handler raises on, so its
    // answer reports the function's own error.
    let delivered = call(
        &router,
        "POST",
        &format!("{FUNCTIONS_URI}/client-context/invocations"),
        &json!({ "mark": "delivered" }),
        &[(CLIENT_CONTEXT_HEADER, under.as_str())],
    )
    .await;
    assert!(
        delivered.text().contains("client context reached the handler"),
        "case \"a synchronous invocation\": expected the handler to have been given the client \
         context, got {}",
        delivered.text()
    );

    // The ASYNCHRONOUS one delivers none, so the same handler returns for the same context.
    let queued = call(
        &router,
        "POST",
        &format!("{FUNCTIONS_URI}/client-context/invocations"),
        &json!({ "mark": "queued" }),
        &[
            (CLIENT_CONTEXT_HEADER, under.as_str()),
            (INVOCATION_TYPE_HEADER, "Event"),
        ],
    )
    .await;
    assert_eq!(
        queued.status,
        202,
        "case \"an asynchronous invocation\": expected 202, got {} {}",
        queued.status,
        queued.text()
    );
    let deadline = Instant::now() + BUDGET;
    loop {
        let outcomes = delivered_outcomes(&engine, "client-context");
        if let Some(function_error) = outcomes.first() {
            assert_eq!(
                function_error.as_deref(),
                None,
                "case \"an asynchronous invocation\": expected the delivery's handler to have \
                 been given no client context, got {function_error:?}"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case \"an asynchronous invocation\": the accepted event must be delivered within \
             {BUDGET:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The `FunctionError` of every DELIVERED queue entry of `name`, read out of the service's own
/// state because no modelled operation reports a delivery's outcome.
fn delivered_outcomes(
    engine: &Arc<engine::InMemoryEngine>,
    name: &str,
) -> Vec<Option<String>> {
    let state = engine.state::<ComAmazonawsLambdaAwsgirapiserviceState>();
    let store = state.lock();
    store
        .functions
        .get(name)
        .map(|function| {
            function
                .async_invocations
                .iter()
                .filter_map(|entry| match &entry.outcome {
                    AsyncInvocationOutcome::Delivered { function_error } => {
                        Some(function_error.clone())
                    }
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// RULE 4: the response-streaming invocation's request is held to the synchronous payload
/// quota, and the refusal states the measured size, the invocation type and the quota.
#[tokio::test]
async fn a_streamed_invocations_payload_is_held_to_the_synchronous_quota() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let created = create_function(&router, "streamed-payload", false, false, CONTEXT_HANDLER_SOURCE)
        .await;
    assert_eq!(
        created.status,
        201,
        "CreateFunction must succeed, got {} {}",
        created.status,
        created.text()
    );
    make_functions_active(&engine);

    // (case, the invocation type the request names, the payload size, refused)
    let rows: &[(&str, Option<&str>, usize, bool)] = &[
        (
            "one byte over the quota, no type named",
            None,
            MAX_SYNCHRONOUS_PAYLOAD_BYTES + 1,
            true,
        ),
        (
            "far over the quota, RequestResponse",
            Some("RequestResponse"),
            MAX_SYNCHRONOUS_PAYLOAD_BYTES + 4_096,
            true,
        ),
        (
            "one byte over the quota, DryRun",
            Some("DryRun"),
            MAX_SYNCHRONOUS_PAYLOAD_BYTES + 1,
            true,
        ),
    ];
    for (case, invocation_type, size, refused) in rows {
        // A JSON document of exactly `size` bytes: a quoted string of fillers.
        let payload = {
            let mut body = Vec::with_capacity(*size);
            body.push(b'"');
            body.extend(std::iter::repeat_n(b'x', size - 2));
            body.push(b'"');
            body
        };
        let mut headers: Vec<(&str, &str)> = Vec::new();
        if let Some(invocation_type) = invocation_type {
            headers.push((INVOCATION_TYPE_HEADER, invocation_type));
        }
        let answered = bytes_call(
            &router,
            "POST",
            "/2021-11-15/functions/streamed-payload/response-streaming-invocations",
            payload,
            &headers,
        )
        .await;
        assert_eq!(
            answered.status == TOO_LARGE_STATUS,
            *refused,
            "case {case:?}: expected refused {refused}, got {} {}",
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.error_code(),
            REQUEST_ENTITY_TOO_LARGE,
            "case {case:?}: expected {REQUEST_ENTITY_TOO_LARGE}, got {}",
            answered.text()
        );
        let named_type = invocation_type.unwrap_or("RequestResponse");
        assert_eq!(
            answered.error_message(),
            format!(
                "{size} byte payload is too large for the {named_type} invocation type (limit \
                 {MAX_SYNCHRONOUS_PAYLOAD_BYTES} bytes)"
            ),
            "case {case:?}: expected the measured size, the type and the quota, got {}",
            answered.text()
        );
    }

    // The CONTROL: a payload inside the quota is served, which is what makes the refusals
    // above a statement about the size rather than about this route.
    let served = bytes_call(
        &router,
        "POST",
        "/2021-11-15/functions/streamed-payload/response-streaming-invocations",
        br#"{"mark":"inside the quota"}"#.to_vec(),
        &[],
    )
    .await;
    assert_eq!(
        served.status,
        200,
        "case \"a payload inside the quota\": expected 200, got {} {}",
        served.status,
        served.text()
    );
}
