// SPDX-License-Identifier: CC0-1.0

//! The ANSWER a client's "was V2 logging ever configured?" probe gets, end to end over HTTP.
//!
//! A client cannot ask the account whether `SetV2LoggingOptions` was ever called: it reads
//! the options and branches on the refusal it gets back. So the refusal of an account that
//! holds no options is a wire CONTRACT — the status, the `x-amzn-errortype` a client resolves
//! the error shape from, and the `message` it compares — and the rules under test are the ones
//! that make such a probe work:
//!
//! * a read of the account's V2 logging options it never set is refused with the modelled
//!   `NotConfiguredException` ("The resource is not configured", HTTP 404), never served;
//! * the sentence that refusal carries is FIXED: it names `SetV2LoggingOptions` as the call
//!   that configures logging and then the ARTIFACT the refusing operation addresses — the
//!   account's logging OPTIONS for the options document, its logging LEVELS for the per-target
//!   levels — and interpolates nothing from the request, so neither the region a request is
//!   signed for, nor the `verbose` flag it carries, nor how many times it has been asked
//!   changes a byte of it;
//! * the probe is a READ: a refused read leaves the account exactly as unconfigured as it
//!   found it, so the next caller gets the same answer, and the refusal stops only once the
//!   options are actually set.
//!
//! The table spans what the rule generalises over — the request form (`verbose` absent, off
//! and on), the region the request is signed for, the repeat, and the operation together with
//! the artifact it addresses — rather than one recorded request.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::state::service_state;
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The wire error shape of a read of logging that was never configured
/// (`smithy_query(query="operation",operation="GetV2LoggingOptions")`: `NotConfiguredException`,
/// HTTP 404).
const NOT_CONFIGURED: &str = "NotConfiguredException";

/// AWS's sentence for a read of the account's V2 logging OPTIONS it never set, written out here
/// so the wording is pinned by this suite and not only by the constant the handlers share.
const NOT_CONFIGURED_OPTIONS_MESSAGE: &str =
    "SetV2LoggingOptions was not previously called. No logging options have been set.";

/// AWS's sentence for a request addressing the account's per-target V2 logging LEVELS while it
/// has no logging options set: the same opening, worded after the levels that operation
/// addresses rather than the options document ([`NOT_CONFIGURED_OPTIONS_MESSAGE`]).
const NOT_CONFIGURED_LEVELS_MESSAGE: &str =
    "SetV2LoggingOptions was not previously called. No logging levels have been set.";

/// A role ARN the account's V2 logging options may name. Nothing asserts on the text — the
/// member is an opaque `AwsArn` in the model — it is here only so the account HAS options.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/service-role/iot-logs";

/// The account id this emulator serves, which the fixed sentence must NOT carry.
const ACCOUNT_ID: &str = "000000000000";

/// One response, reduced to what a probing client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_type: Option<String>,
    body: Value,
}

impl Reply {
    /// The `message` member a modelled error carries.
    fn message(&self) -> Option<String> {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
    }
}

/// The emulator under test: ONE shared engine with the IoT service mounted on it, reached the
/// way the production router reaches it.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// Dispatch one restJson1 request signed for the `iot` signing name in `region` — the
    /// credential scope is how the router picks the claiming service.
    async fn call(&self, region: &str, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDTESTIOT/20260101/{region}/iot/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=0000"
        );
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://iot.{region}.amazonaws.com{path}"))
            .header("authorization", authorization)
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_type,
            body,
        }
    }

    /// Whether the store holds V2 logging options at all, as the handlers see it.
    fn holds_options(&self) -> bool {
        let state = service_state(&*self.engine).expect("the IoT service store");
        let store = state.lock();
        store.v2_logging_options.is_some()
    }
}

/// Assert one refusal is the family's not-configured answer worded after `expected`.
fn assert_not_configured(case: &str, refused: &Reply, expected: &str) {
    assert_eq!(
        refused.status, 404,
        "case {case:?}: an account with no logging options is refused 404, got {refused:?}"
    );
    assert_eq!(
        refused.error_type.as_deref(),
        Some(NOT_CONFIGURED),
        "case {case:?}: expected {NOT_CONFIGURED}, got {refused:?}"
    );
    assert_eq!(
        refused.message(),
        Some(expected.to_string()),
        "case {case:?}: expected {expected:?}, got {refused:?}"
    );
}

/// RULE: the refusal of a read of V2 logging options the account never set is one FIXED answer
/// — 404, `NotConfiguredException`, and the sentence worded after the options document — over
/// every request form and region, and asking again does not change it, because the refused read
/// leaves the account unconfigured.
#[tokio::test]
async fn the_unset_v2_logging_options_probe_is_one_fixed_answer() {
    let emulator = Emulator::new();

    // The rows vary everything a probing client can vary: the modelled `verbose` flag (absent,
    // off, on), the region the request is signed for, and nothing else — the options are
    // account-wide, so none of it may reach the sentence.
    let rows: [(&str, &str, &str); 4] = [
        ("verbose omitted", "ap-south-1", "/v2LoggingOptions"),
        ("verbose off", "ap-south-1", "/v2LoggingOptions?verbose=false"),
        ("verbose on", "us-east-2", "/v2LoggingOptions?verbose=true"),
        (
            "verbose on, another region",
            "eu-west-1",
            "/v2LoggingOptions?verbose=true",
        ),
    ];

    // Two rounds over the same table: the second proves the first round's refusals wrote
    // nothing, so a client that probes twice is told the same thing twice.
    for round in 1..=2 {
        for (form, region, path) in rows {
            let case = format!("{form}, round {round}");
            let refused = emulator.call(region, "GET", path, None).await;
            assert_not_configured(&case, &refused, NOT_CONFIGURED_OPTIONS_MESSAGE);

            let message = refused.message().unwrap_or_default();
            assert!(
                !message.contains(ACCOUNT_ID) && !message.contains(region),
                "case {case:?}: the sentence interpolates nothing from the request, got \
                 {message:?}"
            );
            assert!(
                !emulator.holds_options(),
                "case {case:?}: a refused read leaves the account unconfigured, the store now \
                 holds options"
            );
        }
    }
}

/// RULE: the sentence names the ARTIFACT the refusing operation addresses — the account's
/// logging OPTIONS for the options document, its logging LEVELS for the per-target levels — so
/// the two refusals of one unconfigured account are worded differently and neither carries the
/// other's noun.
#[tokio::test]
async fn each_v2_logging_refusal_names_the_artifact_it_addresses() {
    let emulator = Emulator::new();

    for (case, path, expected) in [
        (
            "GetV2LoggingOptions addresses the options document",
            "/v2LoggingOptions",
            NOT_CONFIGURED_OPTIONS_MESSAGE,
        ),
        (
            "ListV2LoggingLevels addresses the per-target levels",
            "/v2LoggingLevel",
            NOT_CONFIGURED_LEVELS_MESSAGE,
        ),
    ] {
        let refused = emulator.call("ap-south-1", "GET", path, None).await;
        assert_not_configured(case, &refused, expected);
    }

    assert_ne!(
        NOT_CONFIGURED_OPTIONS_MESSAGE, NOT_CONFIGURED_LEVELS_MESSAGE,
        "the two artifacts are worded apart"
    );
}

/// RULE: the refusal is about the account's STATE, not about the operation: once the options are
/// set, every request form the probe takes is served, and what it reports is what was set.
#[tokio::test]
async fn setting_the_options_ends_the_probe() {
    let emulator = Emulator::new();
    let region = "ap-south-1";

    let configured = emulator
        .call(
            region,
            "POST",
            "/v2LoggingOptions",
            Some(&json!({ "roleArn": ROLE_ARN, "defaultLogLevel": "WARN" })),
        )
        .await;
    assert_eq!(
        configured.status, 200,
        "SetV2LoggingOptions must succeed, got {configured:?}"
    );

    for (case, path) in [
        ("verbose omitted", "/v2LoggingOptions"),
        ("verbose off", "/v2LoggingOptions?verbose=false"),
        ("verbose on", "/v2LoggingOptions?verbose=true"),
    ] {
        let served = emulator.call(region, "GET", path, None).await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: a configured account is served, got {served:?}"
        );
        assert_eq!(
            served.body.get("roleArn").and_then(Value::as_str),
            Some(ROLE_ARN),
            "case {case:?}: the read reports the role that was set, got {served:?}"
        );
        assert_eq!(
            served.body.get("defaultLogLevel").and_then(Value::as_str),
            Some("WARN"),
            "case {case:?}: the read reports the level that was set, got {served:?}"
        );
    }
}
