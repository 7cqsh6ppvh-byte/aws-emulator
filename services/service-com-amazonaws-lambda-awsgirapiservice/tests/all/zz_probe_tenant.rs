// SPDX-License-Identifier: CC0-1.0

//! What a constraint refusal of the RESPONSE-STREAMING entry quotes back: the value the
//! request submitted, whole.
//!
//! RULE: a validation refusal of this service quotes the refused value between its quotes as
//! the request SUBMITTED it — "1 validation error detected: Value '<value>' at '<member>'
//! failed to satisfy constraint: <requirement>" — whichever seam of the service read the
//! request. The hand-written entry that serves `InvokeWithResponseStream` is one of those
//! seams, so a value past a bound is quoted in full there exactly as it is on every operation
//! the generated routing table serves, rather than shortened by the framework's own echo
//! ceiling.
//!
//! The rows differ along what the rule generalises over: WHICH member of this operation's
//! input is refused (the tenant, the qualifier), how far past its bound the value reaches
//! (one character, and several times the bound), and the admitted side — a value inside the
//! bound, which is not refused at all.

use std::sync::Arc;

use base64::Engine as _;
use serde_json::json;

use crate::function_lifecycle::{
    create_function, json_call, make_activation_due, router_on, send, Answer, ROLE,
};

/// The route `InvokeWithResponseStream` is bound to.
const STREAMING_URI: &str = "/2021-11-15/functions";

/// The `@length` maximum the model puts on `TenantId`
/// (`smithy_query(query="shape", shape="TenantId")`: `@length(min: 1, max: 256)`).
const TENANT_ID_MAX: usize = 256;

/// The `@length` maximum the model puts on the qualifier
/// (`smithy_query(query="shape", shape="NumericLatestPublishedOrAliasQualifier")`:
/// `@length(min: 1, max: 128)`).
const QUALIFIER_MAX: usize = 128;

/// The header `TenantId` is bound to (`@httpHeader X-Amz-Tenant-Id`).
const TENANT_HEADER: &str = "x-amz-tenant-id";

/// The function every row addresses.
const FUNCTION: &str = "stream-quoted-value";

/// Create that function and bring it to `Active`, so a refusal below is about the value and
/// not about the function's state.
///
/// It is configured for TENANT ISOLATION, because a tenant is a value only an invocation of
/// such a function names: the corpus fixture this rule is recorded on
/// (`invoke-stream-tenant-id-length-bounds-on-isolated-function`) names one too.
async fn given_function(
    router: &smithy_server_runtime::MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
) {
    let created = create_function(
        router,
        &json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "lambda_function.lambda_handler",
            "TenancyConfig": { "TenantIsolationMode": "PER_TENANT" },
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD.encode(
                    crate::synchronous_invoke_run::package(
                        "def lambda_handler(event, context):\n    return {'ran': True}\n",
                    ),
                ),
            },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "expected 201 from CreateFunction, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    make_activation_due(engine);
    let read = json_call(
        router,
        "GET",
        &format!("/2015-03-31/functions/{FUNCTION}/configuration"),
        &serde_json::Value::Null,
    )
    .await;
    assert_eq!(
        read.string("State").as_deref(),
        Some("Active"),
        "expected the function to be Active, got {}",
        String::from_utf8_lossy(&read.body)
    );
}

/// A response-streaming invocation carrying `tenant` and `qualifier`.
async fn invoke(
    router: &smithy_server_runtime::MultiServiceRouter,
    tenant: Option<&str>,
    qualifier: Option<&str>,
) -> Answer {
    let query = qualifier.map_or_else(String::new, |value| format!("?Qualifier={value}"));
    let headers: Vec<(&str, String)> = tenant
        .map(|value| vec![(TENANT_HEADER, value.to_string())])
        .unwrap_or_default();
    send(
        router,
        "POST",
        &format!("{STREAMING_URI}/{FUNCTION}/response-streaming-invocations{query}"),
        "application/json",
        b"{}".to_vec(),
        &headers,
    )
    .await
}

/// The `message` of a wire error, under either casing the JSON envelopes use.
fn message(answer: &Answer) -> String {
    answer
        .string("message")
        .or_else(|| answer.string("Message"))
        .unwrap_or_default()
}

#[tokio::test]
async fn a_refused_value_is_quoted_as_the_request_submitted_it() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    given_function(&router, &engine).await;

    // Each row is a value past the bound its member declares, long enough that a shortened
    // echo would be visible: one character over, and several times over.
    let rows: Vec<(String, String, String)> = vec![
        (
            "a tenant one character past its bound".to_string(),
            "tenant".to_string(),
            format!("t{}", "q".repeat(TENANT_ID_MAX)),
        ),
        (
            "a tenant several times its bound".to_string(),
            "tenant".to_string(),
            format!("tenant-{}", "q".repeat(TENANT_ID_MAX * 3)),
        ),
        (
            "a qualifier one character past its bound".to_string(),
            "qualifier".to_string(),
            format!("q{}", "9".repeat(QUALIFIER_MAX)),
        ),
    ];

    for (case, member, value) in rows {
        let refused = match member.as_str() {
            "tenant" => invoke(&router, Some(&value), None).await,
            _ => invoke(&router, None, Some(&value)).await,
        };
        assert_eq!(
            refused.status,
            400,
            "case {case:?}: expected 400 for a value past its bound, got {} {}",
            refused.status,
            String::from_utf8_lossy(&refused.body)
        );
        let said = message(&refused);
        assert!(
            said.contains(&format!("Value '{value}' at ")),
            "case {case:?}: expected the submitted value quoted whole, got {said:?}"
        );
        assert!(
            !said.contains("bytes]"),
            "case {case:?}: expected no shortened echo in the clause, got {said:?}"
        );
    }

    // The admitted side of the same rule: a value INSIDE the bound is not refused at all, so
    // the refusals above are about the bound and not about the member being read.
    let served = invoke(&router, Some(&"t".repeat(TENANT_ID_MAX)), None).await;
    assert_eq!(
        served.status,
        200,
        "case \"a tenant at its bound\": expected the invocation to be served, got {} {}",
        served.status,
        String::from_utf8_lossy(&served.body)
    );
}
