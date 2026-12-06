// SPDX-License-Identifier: CC0-1.0

//! The gateway's OWN answers at the address an HTTP api publishes, addressed the way a client
//! that read `Api$ApiEndpoint` builds an invoke URL: with the stage name appended, spelled as
//! it stands and percent-encoded.
//!
//! RULE: **`Api$ApiEndpoint` is "the URI of the API … the stage name is typically appended to
//! this URI to form a complete path to a deployed API stage", and a request target is
//! percent-decoded before anything of the api is matched against it — so the reserved stage
//! that serves the api's root is reached by the published value alone, by the stage name
//! appended to it, and by that name percent-encoded, and all three reach the SAME records:**
//!
//! * **an api whose `DisableExecuteApiEndpoint` is set serves nothing on that endpoint — `404`
//!   `{"message":"Not Found"}`, decided before the route's integration is reached — while a
//!   twin api over the same backend keeps being served in the same instant, and clearing the
//!   member puts the address back to serving ("clients can invoke your API with the default
//!   https://{api_id}.execute-api.{region}.amazonaws.com endpoint. To require that clients use
//!   a custom domain name to invoke your API, disable the default endpoint",
//!   `Api$DisableExecuteApiEndpoint`);**
//! * **a route the serving stage's `RouteSettings` meter (`ThrottlingRateLimit`,
//!   `ThrottlingBurstLimit`) sheds what its bucket has no capacity for with `429`
//!   `{"message":"Too Many Requests"}`, again before the integration is reached, while the twin
//!   route of the same stage under its `DefaultRouteSettings` sheds nothing.**
//!
//! Why the addressing is the axis: a client that was HANDED the published value holds a string,
//! and the invoke URL it builds from it is the published value with `/{stage}/{route-path}`
//! appended — where the reserved stage's name carries a `$`, which a URL builder may leave as
//! it stands or percent-encode. Both spellings name the same stage, so neither may turn a
//! gateway answer into another one. The suites beside this one drive one spelling each: the
//! started-emulator suite `apigatewayv2_published_endpoint_enforcements_on_a_started_emulator`
//! in the router crate drives these two rules over a real socket with the published value
//! alone, and `published_endpoint_persistent_connection` adds the name spelled as it stands.
//!
//! The rows span what the rules generalise over: the spelling of the stage segment, which api
//! of two over one backend is addressed, both directions of the `DisableExecuteApiEndpoint`
//! transition, and the metered route against its twin on the stage's own defaults.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call, emulator};

/// The status the matched route's integration earns here: an `HTTP_PROXY` upstream is the
/// CALLER's to reach, so the gateway answers the redirect that names it. An answer carrying it
/// is the route's own rather than one the gateway decided for the request.
const SERVED: u16 = 307;

/// The gateway's own refusals: the address an api serves nothing at, and a request the serving
/// stage's route settings shed.
const NOT_FOUND: u16 = 404;
const NOT_FOUND_MESSAGE: &str = "Not Found";
const TOO_MANY_REQUESTS: u16 = 429;
const TOO_MANY_REQUESTS_MESSAGE: &str = "Too Many Requests";

/// The reserved stage that serves an api's root, and the two spellings of its name a client's
/// own URL builder produces.
const ROOT_STAGE: &str = "$default";
const STAGE_SEGMENTS: [(&str, &str); 3] = [
    ("the published endpoint on its own", ""),
    ("the stage name appended as it stands", "/$default"),
    ("the stage name appended percent-encoded", "/%24default"),
];

/// The rate and burst the stage states for the metered route, and for every other route of it.
/// `RouteSettings$ThrottlingRateLimit` is "the throttling rate limit" and
/// `ThrottlingBurstLimit` "the throttling burst limit"
/// (`smithy_query(query="shape", shape="RouteSettings")`).
const METERED_RATE: f64 = 1.0;
const METERED_BURST: i64 = 1;
const DEFAULT_RATE: f64 = 500.0;
const DEFAULT_BURST: i64 = 200;

/// How many requests each burst below sends at one route: more than the metered route's own
/// capacity admits — the burst it states, or what its rate refills over the span the rate is
/// held over ([`::service_common::token_bucket::RATE_HELD_OVER`]), whichever is wider — and
/// well inside the stage's own defaults.
const BURST_REQUESTS: usize = 24;

/// RULE (the disabled endpoint): at every spelling of the stage segment, an api whose
/// `DisableExecuteApiEndpoint` is set answers `404` `{"message":"Not Found"}` without reaching
/// the route's integration, the twin api over the same backend keeps being served in the same
/// instant, and clearing the member puts the same address back to serving.
#[tokio::test]
async fn a_disabled_default_endpoint_refuses_at_every_spelling_of_the_stage() {
    let emulator = emulator();
    let case = "the disabled default endpoint";
    let target = deployed(&emulator, case, &["GET /hit"], None).await;
    let twin = deployed(&emulator, case, &["GET /hit"], None).await;

    for (spelling, segment) in STAGE_SEGMENTS {
        let case = format!("{case}, addressed by {spelling}");
        let path = format!("{segment}/hit");
        set_disabled(&emulator, &case, &target.api_id, false).await;
        let answered = invoke(&emulator, &target.endpoint, "GET", &path).await;
        assert_eq!(
            answered.status, SERVED,
            "case {case:?}: the endpoint must serve the route while the member is clear, got \
             {answered:?}"
        );

        set_disabled(&emulator, &case, &target.api_id, true).await;
        let refused = invoke(&emulator, &target.endpoint, "GET", &path).await;
        assert_eq!(
            (refused.status, refused.message().as_str()),
            (NOT_FOUND, NOT_FOUND_MESSAGE),
            "case {case:?}: a disabled default endpoint must answer {NOT_FOUND} \
             {NOT_FOUND_MESSAGE:?}, got {refused:?}"
        );
        // The refusal is the one api's: the twin over the same backend is served in the same
        // instant, at the same spelling.
        let served_twin = invoke(&emulator, &twin.endpoint, "GET", &path).await;
        assert_eq!(
            served_twin.status, SERVED,
            "case {case:?}: the twin api must keep being served, got {served_twin:?}"
        );

        set_disabled(&emulator, &case, &target.api_id, false).await;
        let restored = invoke(&emulator, &target.endpoint, "GET", &path).await;
        assert_eq!(
            restored.status, SERVED,
            "case {case:?}: clearing the member must put the address back to serving, got \
             {restored:?}"
        );
    }
}

/// RULE (the throttled route): at every spelling of the stage segment, the route the stage's
/// `RouteSettings` meter sheds what its bucket has no capacity for with `429`
/// `{"message":"Too Many Requests"}` and without reaching the integration, while the twin route
/// under the stage's `DefaultRouteSettings` sheds nothing.
#[tokio::test]
async fn a_metered_route_sheds_at_every_spelling_of_the_stage_while_its_twin_serves() {
    let metered_key = "GET /limited";
    for (spelling, segment) in STAGE_SEGMENTS {
        let case = format!("the metered route, addressed by {spelling}");
        // One api per row, so every row meets a route whose bucket is full rather than one the
        // row before it drew on: what a row shows is the setting, not the order of the table.
        let emulator = emulator();
        let api = deployed(
            &emulator,
            &case,
            &[metered_key, "GET /twin"],
            Some(json!({
                "defaultRouteSettings": {
                    "throttlingRateLimit": DEFAULT_RATE,
                    "throttlingBurstLimit": DEFAULT_BURST
                },
                "routeSettings": {
                    metered_key: {
                        "throttlingRateLimit": METERED_RATE,
                        "throttlingBurstLimit": METERED_BURST
                    }
                }
            })),
        )
        .await;

        let shed: Vec<Answered> =
            burst(&emulator, &api.endpoint, &format!("{segment}/limited")).await;
        let shed_count = shed
            .iter()
            .filter(|answered| answered.status == TOO_MANY_REQUESTS)
            .count();
        assert!(
            shed_count >= 1,
            "case {case:?}: expected the metered route to shed some of {BURST_REQUESTS} \
             requests, got {shed:?}"
        );
        for answered in &shed {
            match answered.status {
                TOO_MANY_REQUESTS => assert_eq!(
                    answered.message(),
                    TOO_MANY_REQUESTS_MESSAGE,
                    "case {case:?}: a shed request must carry {TOO_MANY_REQUESTS_MESSAGE:?}, got \
                     {answered:?}"
                ),
                SERVED => {}
                _ => panic!(
                    "case {case:?}: expected the metered route either served or shed, got \
                     {answered:?}"
                ),
            }
        }

        // The limit is the one route's: the twin on the same stage, under its own defaults,
        // sheds nothing in the same instant.
        let twin = burst(&emulator, &api.endpoint, &format!("{segment}/twin")).await;
        for answered in &twin {
            assert_eq!(
                answered.status, SERVED,
                "case {case:?}: the twin route must shed nothing, got {twin:?}"
            );
        }
    }
}

/// One burst of [`BURST_REQUESTS`] requests at `path`, each sent once the one before it was
/// answered — the caller a 1-request-a-second route meets when it asks again at once.
async fn burst(emulator: &MultiServiceRouter, endpoint: &str, path: &str) -> Vec<Answered> {
    let mut answered = Vec::with_capacity(BURST_REQUESTS);
    for _ in 0..BURST_REQUESTS {
        answered.push(invoke(emulator, endpoint, "GET", path).await);
    }
    answered
}

/// What one answer of the data plane carries: its status, and the gateway's own `{"message": …}`
/// envelope where it is one.
#[derive(Debug)]
struct Answered {
    status: u16,
    body: Value,
}

impl Answered {
    /// The sentence the gateway's own refusals word, or the empty string for an answer that is
    /// not one of them.
    fn message(&self) -> String {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// One unsigned request at the api's own published endpoint — the position a client handed that
/// value is in: it holds the address and no credential at all.
async fn invoke(
    emulator: &MultiServiceRouter,
    endpoint: &str,
    method: &str,
    path: &str,
) -> Answered {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{endpoint}{path}"))
        .header("host", endpoint)
        .body(bytes::Bytes::new())
        .expect("build the invoke request");
    let response = emulator.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    Answered { status, body }
}

/// An api published on the data plane: its id, and the address its own `ApiEndpoint` names with
/// the scheme removed — the authority and base path a client dials.
struct Published {
    api_id: String,
    endpoint: String,
}

/// Create an HTTP api with one `HTTP_PROXY` integration, a route per `route_keys` over it and a
/// root stage that auto-deploys, carrying `stage_settings` where a case states any.
async fn deployed(
    emulator: &MultiServiceRouter,
    case: &str,
    route_keys: &[&str],
    stage_settings: Option<Value>,
) -> Published {
    let (status, api) = call(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({ "name": "published-addressing", "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi must answer 201, got {status} {api}"
    );
    let api_id = as_str(&api, "apiId");
    let endpoint = as_str(&api, "apiEndpoint");
    let endpoint = endpoint
        .split_once("://")
        .map_or(endpoint.as_str(), |(_scheme, rest)| rest)
        .to_string();

    // An `HTTP_PROXY` upstream: its answer is the redirect that names the endpoint the caller is
    // to reach, so a route's own answer needs no backend of this emulator's.
    let (status, integration) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(json!({
            "integrationType": "HTTP_PROXY",
            "integrationUri": "https://upstream.example.test/forward",
            "integrationMethod": "ANY",
            "payloadFormatVersion": "1.0"
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateIntegration must answer 201, got {status} {integration}"
    );
    let integration_id = as_str(&integration, "integrationId");

    for route_key in route_keys {
        let (status, route) = call(
            emulator,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(json!({
                "routeKey": route_key,
                "target": format!("integrations/{integration_id}")
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateRoute {route_key:?} must answer 201, got {status} {route}"
        );
    }

    let mut stage = json!({ "stageName": ROOT_STAGE, "autoDeploy": true });
    if let Some(settings) = stage_settings {
        for (member, value) in settings.as_object().cloned().unwrap_or_default() {
            stage[member] = value;
        }
    }
    let (status, created) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(stage),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage must answer 201, got {status} {created}"
    );
    Published { api_id, endpoint }
}

/// Set `DisableExecuteApiEndpoint` on `api_id` and read the member back, so each leg starts from
/// a value a client can read.
async fn set_disabled(emulator: &MultiServiceRouter, case: &str, api_id: &str, disabled: bool) {
    let (status, updated) = call(
        emulator,
        "PATCH",
        &format!("/v2/apis/{api_id}"),
        Some(json!({ "disableExecuteApiEndpoint": disabled })),
    )
    .await;
    // WHICH success status this PATCH answers is `mutating_success_status`'s subject, not this
    // suite's: what matters here is that the update succeeded and the member is readable.
    assert!(
        (200..300).contains(&status),
        "case {case:?}: UpdateApi must succeed, got {status} {updated}"
    );
    assert_eq!(
        updated.get("disableExecuteApiEndpoint"),
        Some(&json!(disabled)),
        "case {case:?}: UpdateApi must echo disableExecuteApiEndpoint={disabled}, got {updated}"
    );
    let (status, fetched) = call(emulator, "GET", &format!("/v2/apis/{api_id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetApi must answer 200, got {status} {fetched}"
    );

    assert_eq!(
        fetched.get("disableExecuteApiEndpoint"),
        Some(&json!(disabled)),
        "case {case:?}: GetApi must report disableExecuteApiEndpoint={disabled}, got {fetched}"
    );
}
