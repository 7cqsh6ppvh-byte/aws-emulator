// SPDX-License-Identifier: CC0-1.0

//! AWS Cloud Extensions shares the `appconfig` SigV4 signing name with the AppConfig
//! control plane and the AppConfigData data plane — each must still be claimed by exactly
//! one service in the assembled router, and the Extension must serve its own reads there.
//!
//! All three sign as `appconfig`, and the router resolves a request's routing key from the
//! SigV4 credential scope first, so all three see the same key. A service that claimed on
//! the signing name alone would claim its peers' traffic too, the router would find more
//! than one claimant and answer `500 AmbiguousService` — a code that exists in no AWS
//! model — making every AppConfig call a retryable server fault. The three path spaces are
//! disjoint: the Extension is `awsJson1_1`, so every one of its operations is `POST` with
//! the operation in `X-Amz-Target`, at the root path or the path the model's own endpoint
//! rules publish for it (`…/appconfig`), while its peers bind their own modelled paths
//! (`/applications`, `/deploymentstrategies`, … and `/configuration`,
//! `/configurationsessions`). Each crate's `can_handle` adds the framework's path-segment
//! conjunct (the rule `emulator_server::can_handle_based_on_route_key_and_path`
//! implements) over the segments it publishes.
//!
//! Beyond the split, this suite pins that the Extension's reads WORK in the production
//! router: its cache is filled through its own state API — which is what its background
//! poll of AWS AppConfig writes through, since the service models no operation that
//! writes — and the read serves what the cache holds, while a triple the cache holds
//! nothing for is refused with the modelled `ValidationException`.
//!
//! Assembling the router costs stack, so it runs on an explicitly sized thread for the
//! same reason `boot_serve.rs` does.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_appconfigcloudextension_appconfig::state::{
    service_state, CacheKey, CachedConfiguration, CachedFlag,
};

/// Keep this at or above the size `boot_serve.rs` uses.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// A SigV4 credential scope naming the `appconfig` signing name, which is what all three
/// services' requests carry.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/appconfig/aws4_request, \
     SignedHeaders=host, Signature=0123456789abcdef";

/// The media type and content the seeded freeform configuration carries.
const SEEDED_CONTENT: &[u8] = br#"{"limit":7}"#;

/// Send one request through the assembled router and answer its status and body.
async fn send(
    router: &MultiServiceRouter,
    host: &str,
    method: &str,
    path_and_query: &str,
    target: Option<&str>,
    body: &str,
) -> (u16, String) {
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path_and_query}"))
        .header("host", host)
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/x-amz-json-1.1");
    if let Some(target) = target {
        request = request.header("x-amz-target", target);
    }
    let request = request
        .body(bytes::Bytes::copy_from_slice(body.as_bytes()))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = String::from_utf8_lossy(response.body().as_ref()).to_string();
    (status, body)
}

/// Assert no request was claimed by two services, and none by none.
fn assert_claimed_by_exactly_one(case: &str, status: u16, body: &str) {
    assert!(
        !body.contains("AmbiguousService"),
        "case {case}: more than one service claimed one request: {status} {body}"
    );
    assert!(
        !body.contains("UnknownService"),
        "case {case}: no service claimed the request: {status} {body}"
    );
}

/// The parsed body of a response that must be JSON.
fn document(case: &str, body: &str) -> Value {
    serde_json::from_str(body)
        .unwrap_or_else(|error| panic!("case {case}: expected JSON, got {body} ({error})"))
}

#[test]
fn the_cloud_extension_is_served_beside_the_appconfig_services_it_shares_a_signing_name_with() {
    std::thread::Builder::new()
        .name("appconfig-cloud-extension-routing".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(async {
                let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
                // Fill the Extension's cache the way its background poll does, before the
                // router is assembled over the same shared engine.
                let key = CacheKey::new("my-app", "prod", "my-limits");
                service_state(&*engine)
                    .expect("the extension cache is reachable from the shared engine")
                    .lock()
                    .put_configuration(
                        key.clone(),
                        CachedConfiguration::freeform("application/json", SEEDED_CONTENT.to_vec())
                            .with_version_label("v1"),
                    );
                let flags = CacheKey::new("my-app", "prod", "my-flags");
                service_state(&*engine)
                    .expect("the extension cache is reachable from the shared engine")
                    .lock()
                    .put_configuration(
                        flags.clone(),
                        CachedConfiguration::feature_flags([CachedFlag::new("enable_checkout")
                            .enabled(true)]),
                    );
                let router = build_router(engine);

                // The Extension's own traffic: `POST` with its target, at the root path
                // and at the path the model's endpoint rules publish, on either host.
                for (host, path) in [
                    ("appconfigcloudextension.us-east-1.amazonaws.com", "/"),
                    ("127.0.0.1:9297", "/"),
                    ("127.0.0.1:9297", "/appconfig"),
                ] {
                    let case = format!("GetConfiguration on {host}{path}");
                    let (status, body) = send(
                        &router,
                        host,
                        "POST",
                        path,
                        Some("AppConfig.GetConfiguration"),
                        r#"{"application":"my-app","environment":"prod","configuration":"my-limits"}"#,
                    )
                    .await;
                    assert_claimed_by_exactly_one(&case, status, &body);
                    assert_eq!(
                        status, 200,
                        "case {case}: the Extension must serve its own read, got {status} {body}"
                    );
                    let answer = document(&case, &body);
                    assert_eq!(
                        answer["content"],
                        Value::String(::aws_smithy_types::base64::encode(SEEDED_CONTENT)),
                        "case {case}: expected the cached content, got {answer}"
                    );
                    assert_eq!(
                        answer["versionLabel"],
                        Value::String("v1".to_string()),
                        "case {case}: expected the cached version label, got {answer}"
                    );
                    assert!(
                        answer["revision"].as_str().is_some_and(|r| !r.is_empty()),
                        "case {case}: revision is @required, got {answer}"
                    );
                }

                // A flag of the cached feature flag profile, through the same endpoint.
                let case = "GetFlag";
                let (status, body) = send(
                    &router,
                    "127.0.0.1:9297",
                    "POST",
                    "/",
                    Some("AppConfig.GetFlag"),
                    r#"{"application":"my-app","environment":"prod","configuration":"my-flags",
                        "flag":"enable_checkout"}"#,
                )
                .await;
                assert_claimed_by_exactly_one(case, status, &body);
                assert_eq!(
                    status, 200,
                    "case {case}: the Extension must serve its own read, got {status} {body}"
                );
                assert_eq!(
                    document(case, &body)["enabled"],
                    Value::Bool(true),
                    "case {case}: expected the cached flag's answer, got {body}"
                );

                // A triple the cache holds nothing for: the Extension's own modelled
                // refusal, which is how this case proves the Extension answered.
                let case = "GetConfiguration for an uncached triple";
                let (status, body) = send(
                    &router,
                    "127.0.0.1:9297",
                    "POST",
                    "/",
                    Some("AppConfig.GetConfiguration"),
                    r#"{"application":"nope","environment":"prod","configuration":"my-limits"}"#,
                )
                .await;
                assert_claimed_by_exactly_one(case, status, &body);
                assert_eq!(
                    status, 400,
                    "case {case}: expected the modelled refusal, got {status} {body}"
                );
                let refusal = document(case, &body);
                assert_eq!(
                    refusal["errors"][0]["semanticError"]["problem"],
                    Value::String("RESOURCE_NOT_FOUND".to_string()),
                    "case {case}: expected a RESOURCE_NOT_FOUND semantic error, got {refusal}"
                );

                // And the peers that share the signing name still answer their own paths:
                // the control plane's create is served, and it is NOT the Extension that
                // answers it (the Extension binds no path at all).
                let case = "the control plane's own path";
                let (status, body) = send(
                    &router,
                    "appconfig.us-east-1.amazonaws.com",
                    "POST",
                    "/applications",
                    None,
                    r#"{"Name":"CloudExtensionNeighbour"}"#,
                )
                .await;
                assert_claimed_by_exactly_one(case, status, &body);
                assert_eq!(
                    status, 201,
                    "case {case}: the control plane must serve its own create, got {status} {body}"
                );

                let case = "the data plane's own path";
                let (status, body) = send(
                    &router,
                    "appconfigdata.us-east-1.amazonaws.com",
                    "POST",
                    "/configurationsessions",
                    None,
                    r#"{"ApplicationIdentifier":"my-app","EnvironmentIdentifier":"prod",
                        "ConfigurationProfileIdentifier":"my-flags"}"#,
                )
                .await;
                assert_claimed_by_exactly_one(case, status, &body);
                assert!(
                    !body.contains("RESOURCE_NOT_FOUND"),
                    "case {case}: the Extension answered a data-plane request: {status} {body}"
                );
            });
        })
        .expect("spawn the routing-check thread")
        .join()
        .expect("the routing check must pass");
}
