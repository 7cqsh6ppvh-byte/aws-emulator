// SPDX-License-Identifier: CC0-1.0

//! What an invocation of a function that runs on a CAPACITY PROVIDER is held to.
//!
//! RULE: a Lambda Managed Instances function — one whose configuration names a capacity
//! provider — runs on that provider's compute, and what the provider runs is a PUBLISHED
//! version registered with it: the unpublished configuration of such a function is reported
//! `ActiveNonInvocable` (`tests/all/capacity_provider_managed_function_state.rs` pins that
//! projection), so an invocation that RESOLVES to the unpublished version is refused rather
//! than served. AWS answers each of the two conditions that reach that point in its own
//! modelled error: `NoPublishedVersionException` (HTTP 400) where the function has no
//! published version to invoke at all, and `InvalidParameterValueException` (HTTP 400) where
//! the call named the unpublished version of a function that has published ones. Nothing is
//! reported as having executed for either, and an invocation that resolves to a published
//! version — directly or through an alias — is served exactly as any other.
//!
//! The rows differ along what the rule generalises over: whether the function names a
//! capacity provider, whether it has a published version, WHICH qualifier the call named (none,
//! `$LATEST`, a version number, an alias of a version), and WHICH invoking operation made the
//! call — `Invoke` and `InvokeWithResponseStream` both bind `NoPublishedVersionException`, so
//! both are held to it.
//!
//! The served rows RUN a handler, so the suite takes the one invocation stream the suites that
//! run handlers share ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::io::Write as _;
use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    create_function, json_call, make_activation_due, router_on, send, Answer, ACCOUNT, REGION, ROLE,
};

/// Where `CreateFunction`, the invocations and the version/alias writes are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// Where the response-streaming invocation is bound.
const STREAMING_URI: &str = "/2021-11-15/functions";

/// Where the capacity-provider operations are bound.
const CAPACITY_PROVIDERS_URI: &str = "/2025-11-30/capacity-providers";

/// A well-formed capacity-provider operator role ARN.
const OPERATOR_ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-capacity";

/// The provider the managed functions here run on.
const PROVIDER: &str = "invoke-fleet";

/// The modelled errors the two conditions are answered in
/// (`smithy_query(query="operation",operation="Invoke")`: both `httpError` 400).
const NO_PUBLISHED_VERSION: &str = "NoPublishedVersionException";
/// See [`NO_PUBLISHED_VERSION`].
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// The handler every function here runs, so a SERVED row is told from a refused one by what
/// the function itself returned.
const SOURCE: &str = "def handler(event, context):\n    return {'ran': True}\n";

/// The ARN a capacity provider of `name` carries.
fn provider_arn(name: &str) -> String {
    format!("arn:aws:lambda:{REGION}:{ACCOUNT}:capacity-provider:{name}")
}

/// A .zip deployment package holding [`SOURCE`] as `index.py`.
fn package() -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("index.py", options)
            .expect("the entry starts");
        writer
            .write_all(SOURCE.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    buffer.into_inner()
}

/// `CreateCapacityProvider`, stating the required configuration alone.
async fn create_provider(router: &MultiServiceRouter, name: &str) {
    let created = json_call(
        router,
        "POST",
        CAPACITY_PROVIDERS_URI,
        &json!({
            "CapacityProviderName": name,
            "VpcConfig": { "SubnetIds": ["subnet-10000000"], "SecurityGroupIds": [] },
            "PermissionsConfig": { "CapacityProviderOperatorRoleArn": OPERATOR_ROLE },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        202,
        "CreateCapacityProvider {name:?} must succeed, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
}

/// Create the function `name`, naming `provider` when it runs on one, and bring it to its
/// settled state — so a refusal below is about the capacity provider and not about the
/// provisioning window.
async fn create_managed_function(
    engine: &Arc<engine::InMemoryEngine>,
    router: &MultiServiceRouter,
    name: &str,
    provider: Option<&str>,
) {
    let mut body = json!({
        "FunctionName": name,
        "Role": ROLE,
        "Runtime": "python3.12",
        "Handler": "index.handler",
        "Timeout": 30,
        "Code": {
            "ZipFile": base64::engine::general_purpose::STANDARD.encode(package()),
        },
    });
    if let Some(provider) = provider {
        body["CapacityProviderConfig"] = json!({
            "LambdaManagedInstancesCapacityProviderConfig": {
                "CapacityProviderArn": provider_arn(provider),
            },
        });
    }
    let created = create_function(router, &body).await;
    assert_eq!(
        created.status,
        201,
        "CreateFunction {name:?} must succeed, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    make_activation_due(engine);
}

/// `PublishVersion` on `function`, answering the version number it minted.
async fn publish_version(router: &MultiServiceRouter, function: &str) -> String {
    let published = json_call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/versions"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        published.status,
        201,
        "PublishVersion on {function:?} must succeed, got {} {}",
        published.status,
        String::from_utf8_lossy(&published.body)
    );
    published
        .string("Version")
        .unwrap_or_else(|| panic!("PublishVersion on {function:?} answered no Version"))
}

/// `CreateAlias` pointing `alias` at `version` of `function`.
async fn create_alias(router: &MultiServiceRouter, function: &str, alias: &str, version: &str) {
    let created = json_call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/aliases"),
        &json!({ "Name": alias, "FunctionVersion": version }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "CreateAlias {alias:?} must succeed, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
}

/// One `Invoke` of `function`, at `qualifier` when the call names one.
async fn invoke(router: &MultiServiceRouter, function: &str, qualifier: Option<&str>) -> Answer {
    let query = qualifier.map_or_else(String::new, |qualifier| format!("?Qualifier={qualifier}"));
    send(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/invocations{query}"),
        "application/json",
        b"{}".to_vec(),
        &[],
    )
    .await
}

/// One `InvokeWithResponseStream` of `function`, at `qualifier` when the call names one.
async fn invoke_streamed(
    router: &MultiServiceRouter,
    function: &str,
    qualifier: Option<&str>,
) -> Answer {
    let query = qualifier.map_or_else(String::new, |qualifier| format!("?Qualifier={qualifier}"));
    send(
        router,
        "POST",
        &format!("{STREAMING_URI}/{function}/response-streaming-invocations{query}"),
        "application/json",
        b"{}".to_vec(),
        &[],
    )
    .await
}

/// One row: which function is invoked, at which qualifier, and what the call must be
/// answered — the error code of a refused row, and `None` for one that must be served.
struct Row {
    case: &'static str,
    function: &'static str,
    qualifier: Option<&'static str>,
    refused_as: Option<&'static str>,
}

/// The `message` of a wire error, under either casing the JSON envelopes use.
fn message(answer: &Answer) -> String {
    answer
        .string("message")
        .or_else(|| answer.string("Message"))
        .unwrap_or_default()
}

/// Assert `answer` is the refusal `code` names, carrying a sentence and reporting that
/// nothing executed.
fn assert_refused(case: &str, code: &str, answer: &Answer) {
    assert_eq!(
        (answer.status, answer.error_code().as_str()),
        (400, code),
        "case {case:?}: expected 400 {code}, got {} {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    assert!(
        !message(answer).is_empty(),
        "case {case:?}: expected a sentence with the refusal, got {}",
        String::from_utf8_lossy(&answer.body)
    );
    // Nothing ran: a refused invocation reports no version as having executed.
    assert_eq!(
        answer.header("x-amz-executed-version"),
        None,
        "case {case:?}: a refused invocation must report no executed version, got {:?}",
        answer.header("x-amz-executed-version")
    );
}

/// RULE (above): an invocation of a capacity-provider function that resolves to the
/// unpublished version is refused — in the error the condition it met names — and one that
/// resolves to a published version is served.
#[tokio::test]
async fn an_invocation_of_a_capacity_provider_function_needs_a_published_version() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    create_provider(&router, PROVIDER).await;

    // A provider-managed function with NO published version, one with a published version and
    // an alias onto it, and a function that runs on no provider at all.
    create_managed_function(&engine, &router, "cp-unpublished", Some(PROVIDER)).await;
    create_managed_function(&engine, &router, "cp-published", Some(PROVIDER)).await;
    create_managed_function(&engine, &router, "cp-free", None).await;
    let version = publish_version(&router, "cp-published").await;
    create_alias(&router, "cp-published", "live", &version).await;
    make_activation_due(&engine);

    let rows: &[Row] = &[
        Row {
            case: "a provider-managed function with no published version, no qualifier",
            function: "cp-unpublished",
            qualifier: None,
            refused_as: Some(NO_PUBLISHED_VERSION),
        },
        Row {
            case: "a provider-managed function with no published version, at $LATEST",
            function: "cp-unpublished",
            qualifier: Some("$LATEST"),
            refused_as: Some(INVALID_PARAMETER),
        },
        Row {
            case: "a provider-managed function with a published version, at $LATEST",
            function: "cp-published",
            qualifier: Some("$LATEST"),
            refused_as: Some(INVALID_PARAMETER),
        },
        Row {
            case: "a provider-managed function with a published version, no qualifier",
            function: "cp-published",
            qualifier: None,
            refused_as: Some(INVALID_PARAMETER),
        },
        Row {
            case: "a provider-managed function at its published version",
            function: "cp-published",
            qualifier: Some("1"),
            refused_as: None,
        },
        Row {
            case: "a provider-managed function through an alias of that version",
            function: "cp-published",
            qualifier: Some("live"),
            refused_as: None,
        },
        Row {
            case: "a function that runs on no capacity provider, no qualifier",
            function: "cp-free",
            qualifier: None,
            refused_as: None,
        },
        Row {
            case: "a function that runs on no capacity provider, at $LATEST",
            function: "cp-free",
            qualifier: Some("$LATEST"),
            refused_as: None,
        },
    ];

    for row in rows {
        let case = row.case;
        let answered = invoke(&router, row.function, row.qualifier).await;
        match row.refused_as {
            Some(code) => assert_refused(case, code, &answered),
            None => {
                assert_eq!(
                    answered.status,
                    200,
                    "case {case:?}: expected the invocation served, got {} {}",
                    answered.status,
                    String::from_utf8_lossy(&answered.body)
                );
                let body = String::from_utf8_lossy(&answered.body).to_string();
                assert!(
                    body.contains("\"ran\""),
                    "case {case:?}: expected the handler's own answer, got {body:?}"
                );
            }
        }
    }

    // The RESPONSE-STREAMING entry point binds the same errors and is held to the same rule:
    // each condition is refused there too, and a published version is streamed.
    let unpublished = invoke_streamed(&router, "cp-unpublished", None).await;
    assert_refused(
        "a streamed invocation of a provider-managed function with no published version",
        NO_PUBLISHED_VERSION,
        &unpublished,
    );
    let latest = invoke_streamed(&router, "cp-published", Some("$LATEST")).await;
    assert_refused(
        "a streamed invocation of a provider-managed function at $LATEST",
        INVALID_PARAMETER,
        &latest,
    );
    let served = invoke_streamed(&router, "cp-published", Some("1")).await;
    assert_eq!(
        served.status,
        200,
        "case \"a streamed invocation at the published version\": expected 200, got {} {}",
        served.status,
        String::from_utf8_lossy(&served.body)
    );
}
