// SPDX-License-Identifier: CC0-1.0

//! WHICH fixed text a `NotFoundException` carries, decided by the resource the request
//! was addressed at, end to end over HTTP.
//!
//! Every case drives the real restJson1 wire through the `MultiServiceRouter` the
//! production front door uses, so routing, deserialization, the handler, serialization
//! and the HTTP status are all exercised.
//!
//! The rule under test, asserted over a SET of inputs rather than one request: the
//! application-level text is reserved for an operation whose target resource IS the
//! application (the ones bound to `/v1/apps/{ApplicationId}` with no further segment —
//! `smithy_query(query="operation",operation="GetApp,DeleteApp")`), while every
//! operation addressed at a resource NESTED under an application (a path below
//! `/v1/apps/{ApplicationId}`: its one-time passcodes, its message sends, its endpoints,
//! its channels) answers the service's generic resource text, because the path it is
//! reached through is what has to resolve — the application being the missing part of
//! that path changes nothing. Neither text carries a value out of the request.
//!
//! The rows differ along the operation asked, the resource its path targets, the HTTP
//! method, and the form of the identifier the caller names (never minted, minted and
//! then deleted, shorter and longer than a minted id, outside its alphabet).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every case in this suite signs for; the suite asserts refusal text, not
/// ARNs.
const REGION: &str = "us-east-1";

/// The service's text for a request addressed at the application resource itself when it
/// holds no such application, written out here independently of the code under test.
const APPLICATION_NOT_FOUND: &str = "Application not found";

/// The service's generic text for a resource it does not hold, written out here
/// independently of the code under test.
const RESOURCE_NOT_FOUND: &str = "Resource not found";

/// A mounted emulator holding one shared engine, exactly as the router builds it.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The suite signs nothing: it asserts service behaviour, not SigV4.
        router.set_request_authentication(false);
        router.register_service(service_com_amazonaws_pinpoint_pinpoint::EmulatedService::new(
            engine,
        ));
        Self { router }
    }

    /// Dispatch one request and return the status plus the parsed JSON body
    /// (`Value::Null` for an empty body).
    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
        let payload = body.map_or_else(bytes::Bytes::new, |v| {
            bytes::Bytes::from(serde_json::to_vec(&v).expect("a test body always serializes"))
        });
        let request = ::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            // The routing key: Pinpoint's sigv4 signing name is `mobiletargeting`.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{REGION}/mobiletargeting/aws4_request, SignedHeaders=host, Signature=0000"
                ),
            )
            .body(payload)
            .expect("a well-formed test request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let parsed = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Create one application and return its minted id.
    async fn create_app(&self, name: &str) -> String {
        let (status, body) = self
            .call("POST", "/v1/apps", Some(json!({"Name": name})))
            .await;
        assert_eq!(status, 201, "CreateApp must answer 201, got {body:?}");
        body["Id"]
            .as_str()
            .expect("CreateApp answers with the minted Id")
            .to_string()
    }

    /// Every answer this suite collects for one application id: the operation asked, the
    /// class of resource its path targets, and what the emulator answered.
    ///
    /// One row per operation of this service that resolves the path's application and can
    /// refuse it, so the table spans both classes in one pass.
    async fn answers_for(&self, app: &str) -> Vec<(&'static str, &'static str, (u16, Value))> {
        vec![
            // The application resource itself: `/v1/apps/{ApplicationId}`.
            (
                "GetApp",
                APPLICATION_NOT_FOUND,
                self.call("GET", &format!("/v1/apps/{app}"), None).await,
            ),
            (
                "DeleteApp",
                APPLICATION_NOT_FOUND,
                self.call("DELETE", &format!("/v1/apps/{app}"), None).await,
            ),
            // Resources nested under the application.
            (
                "SendOTPMessage",
                RESOURCE_NOT_FOUND,
                self.call(
                    "POST",
                    &format!("/v1/apps/{app}/otp"),
                    Some(json!({
                        "BrandName": "Example Corp",
                        "Channel": "SMS",
                        "DestinationIdentity": "+15556667777",
                        "OriginationIdentity": "+15550000000",
                        "ReferenceId": "reference",
                    })),
                )
                .await,
            ),
            (
                "VerifyOTPMessage",
                RESOURCE_NOT_FOUND,
                self.call(
                    "POST",
                    &format!("/v1/apps/{app}/verify-otp"),
                    Some(json!({
                        "DestinationIdentity": "+15556667777",
                        "Otp": "123456",
                        "ReferenceId": "reference",
                    })),
                )
                .await,
            ),
            (
                "SendMessages",
                RESOURCE_NOT_FOUND,
                self.call(
                    "POST",
                    &format!("/v1/apps/{app}/messages"),
                    Some(json!({
                        "Addresses": {"some-token": {"ChannelType": "BAIDU"}},
                        "MessageConfiguration": {"BaiduMessage": {"Body": "baidu body"}},
                    })),
                )
                .await,
            ),
            (
                "GetEndpoint",
                RESOURCE_NOT_FOUND,
                self.call("GET", &format!("/v1/apps/{app}/endpoints/known"), None)
                    .await,
            ),
            (
                "UpdateEndpoint",
                RESOURCE_NOT_FOUND,
                self.call(
                    "PUT",
                    &format!("/v1/apps/{app}/endpoints/known"),
                    Some(json!({"Address": "known@example.com", "ChannelType": "EMAIL"})),
                )
                .await,
            ),
            (
                "GetBaiduChannel",
                RESOURCE_NOT_FOUND,
                self.call("GET", &format!("/v1/apps/{app}/channels/baidu"), None)
                    .await,
            ),
            (
                "UpdateBaiduChannel",
                RESOURCE_NOT_FOUND,
                self.call(
                    "PUT",
                    &format!("/v1/apps/{app}/channels/baidu"),
                    Some(json!({"ApiKey": "key", "SecretKey": "secret", "Enabled": true})),
                )
                .await,
            ),
            (
                "DeleteBaiduChannel",
                RESOURCE_NOT_FOUND,
                self.call("DELETE", &format!("/v1/apps/{app}/channels/baidu"), None)
                    .await,
            ),
        ]
    }
}

/// The modelled error code carried by a restJson1 error body (`__type`).
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', '/'])
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// The `Message` member of a refusal body, or the empty string when it carries none.
fn message_of(body: &Value) -> String {
    body["Message"].as_str().unwrap_or_default().to_string()
}

#[tokio::test]
async fn an_unresolvable_application_is_refused_as_the_resource_the_request_addressed() {
    let emulator = Emulator::new();

    // An id the service itself minted and a delete removed: that id was real, so no row
    // can be answered off the SHAPE of the identifier.
    let minted_then_deleted = emulator.create_app("deleted").await;
    let (status, body) = emulator
        .call("DELETE", &format!("/v1/apps/{minted_then_deleted}"), None)
        .await;
    assert_eq!(
        status, 200,
        "setup: DeleteApp must succeed, got {status} with {body:?}"
    );

    // Rows along the form of the identifier the caller names.
    let identifiers: Vec<(&str, String)> = vec![
        (
            "a well-formed id that was never minted",
            "00000000000000000000000000000000".to_string(),
        ),
        ("an id minted and then deleted", minted_then_deleted),
        ("an id shorter than a minted one", "ab".to_string()),
        (
            "an id outside the minted alphabet",
            "not-a-real-application".to_string(),
        ),
        ("an id longer than a minted one", "d".repeat(80)),
    ];

    for (case, id) in identifiers {
        for (operation, expected, (status, body)) in emulator.answers_for(&id).await {
            assert_eq!(
                (status, error_code(&body).as_str()),
                (404, "NotFoundException"),
                "case {case:?}/{operation}: expected a 404 NotFoundException, got {status} with {body:?}"
            );
            let message = message_of(&body);
            assert_eq!(
                message, expected,
                "case {case:?}/{operation}: expected Message {expected:?}, got {message:?}"
            );
            assert!(
                !message.contains(&id),
                "case {case:?}/{operation}: the refusal carries no identifier out of the request, got {message:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_two_classes_of_refusal_are_distinct_fixed_texts() {
    let emulator = Emulator::new();
    let deleted = emulator.create_app("two-classes").await;
    let (status, body) = emulator
        .call("DELETE", &format!("/v1/apps/{deleted}"), None)
        .await;
    assert_eq!(
        status, 200,
        "setup: DeleteApp must succeed, got {status} with {body:?}"
    );

    let answers = emulator.answers_for(&deleted).await;
    let application_level: Vec<String> = answers
        .iter()
        .filter(|(_, expected, _)| *expected == APPLICATION_NOT_FOUND)
        .map(|(_, _, (_, body))| message_of(body))
        .collect();
    let nested_level: Vec<String> = answers
        .iter()
        .filter(|(_, expected, _)| *expected == RESOURCE_NOT_FOUND)
        .map(|(_, _, (_, body))| message_of(body))
        .collect();

    assert!(
        application_level.len() >= 2 && nested_level.len() >= 2,
        "the table must span both classes, got {application_level:?} / {nested_level:?}"
    );
    assert!(
        application_level
            .iter()
            .all(|message| message == APPLICATION_NOT_FOUND),
        "case \"the application resource itself\": every refusal is one fixed text, got {application_level:?}"
    );
    assert!(
        nested_level.iter().all(|message| message == RESOURCE_NOT_FOUND),
        "case \"a resource nested under the application\": every refusal is one fixed text, got {nested_level:?}"
    );
    assert_ne!(
        APPLICATION_NOT_FOUND, RESOURCE_NOT_FOUND,
        "the two classes must not share one text"
    );
}

#[tokio::test]
async fn an_application_that_resolves_serves_the_same_calls() {
    let emulator = Emulator::new();
    let app = emulator.create_app("live").await;

    // The same paths on an application that IS stored: the refusals above follow from the
    // path resolving to nothing, not from the operation asked.
    let (status, body) = emulator
        .call(
            "PUT",
            &format!("/v1/apps/{app}/endpoints/known"),
            Some(json!({"Address": "known@example.com", "ChannelType": "EMAIL"})),
        )
        .await;
    assert_eq!(
        status, 202,
        "case \"UpdateEndpoint on a live application\": expected 202, got {status} with {body:?}"
    );

    for (operation, method, path, request, expected_status) in [
        (
            "GetEndpoint",
            "GET",
            format!("/v1/apps/{app}/endpoints/known"),
            None,
            200,
        ),
        (
            "SendOTPMessage",
            "POST",
            format!("/v1/apps/{app}/otp"),
            Some(json!({
                "BrandName": "Example Corp",
                "Channel": "SMS",
                "DestinationIdentity": "+15556667777",
                "OriginationIdentity": "+15550000000",
                "ReferenceId": "reference",
            })),
            200,
        ),
        (
            "VerifyOTPMessage",
            "POST",
            format!("/v1/apps/{app}/verify-otp"),
            Some(json!({
                "DestinationIdentity": "+15556667777",
                "Otp": "123456",
                "ReferenceId": "reference",
            })),
            200,
        ),
        (
            "SendMessages",
            "POST",
            format!("/v1/apps/{app}/messages"),
            Some(json!({
                "Addresses": {"some-token": {"ChannelType": "BAIDU"}},
                "MessageConfiguration": {"BaiduMessage": {"Body": "baidu body"}},
            })),
            200,
        ),
    ] {
        let (status, body) = emulator.call(method, &path, request).await;
        assert_eq!(
            status, expected_status,
            "case {operation:?} on a live application: expected {expected_status}, got {status} with {body:?}"
        );
        let message = message_of(&body);
        assert!(
            message != APPLICATION_NOT_FOUND && message != RESOURCE_NOT_FOUND,
            "case {operation:?} on a live application: a served call carries no refusal text, got {message:?}"
        );
    }

    // A channel the live application has not enabled is the one nested resource that
    // reads differently: the application resolved, so the refusal names it and the
    // channel to enable on it instead of either fixed text.
    let (status, body) = emulator
        .call("GET", &format!("/v1/apps/{app}/channels/baidu"), None)
        .await;
    let message = message_of(&body);
    assert_eq!(
        (status, error_code(&body).as_str()),
        (404, "NotFoundException"),
        "case \"a channel a live application has not enabled\": expected a 404 NotFoundException, got {status} with {body:?}"
    );
    assert!(
        message != APPLICATION_NOT_FOUND
            && message != RESOURCE_NOT_FOUND
            && message.contains(app.as_str()),
        "case \"a channel a live application has not enabled\": expected the channel text naming {app:?}, got {message:?}"
    );
}
