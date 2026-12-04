// SPDX-License-Identifier: CC0-1.0

//! How this service answers a request whose path names a resource that does not exist.
//!
//! RULE: every operation of this API that addresses a stored resource resolves the name(s)
//! its path carries against the store, and a name that resolves to nothing is the modelled
//! `NotFoundException` (HTTP 404) worded for the STEP of the address that could not be
//! taken — so all five operations that resolve a configuration set answer one sentence, and
//! both operations that then resolve a destination inside it answer one other, whichever of
//! them the caller asked.
//!
//! The suite drives the real `restJson1` router, so the requests here are the bytes an AWS
//! SDK `pinpoint-sms-voice` client sends. The account holds the entitlement this API's
//! resource-scoped actions need, which `legacy_surface_authorization.rs` owns.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pinpointsmsvoice_pinpointsmsvoice::{
    ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState, EmulatedService,
};

/// The configuration set that DOES exist in every test here.
const SET: &str = "resolution-set";

/// The event destination that DOES exist inside [`SET`].
const DESTINATION: &str = "events";

/// The emulator under test, over the one shared engine.
struct Harness {
    router: MultiServiceRouter,
}

/// One HTTP answer: the status and the parsed JSON body (`Value::Null` when empty).
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The `__type` discriminator of a `restJson1` error envelope, or `""` on a success.
    fn error_code(&self) -> &str {
        self.body
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// The detail text of an error envelope, or `""` when it carries none.
    fn message(&self) -> &str {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The suite drives unsigned requests; signature verification is the framework's
        // own concern and is covered where it lives.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        // The account holds the entitlement this API's resource-scoped actions need, so
        // these rows reach resource resolution at all; the entitlement itself is pinned in
        // `legacy_surface_authorization.rs`.
        engine
            .state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>()
            .lock()
            .legacy_surface_entitled = true;
        Self { router }
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Answer {
        let payload = body.map_or_else(bytes::Bytes::new, |value| {
            bytes::Bytes::from(value.to_string())
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!(
                "https://sms-voice.pinpoint.us-east-1.amazonaws.com{path}"
            ))
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/sms-voice/aws4_request, \
                 SignedHeaders=host, Signature=00",
            )
            .header("content-type", "application/json")
            .body(payload)
            .expect("the test request must build");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let raw = response.into_body();
        let body = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or(Value::Null)
        };
        Answer { status, body }
    }

    /// A harness holding [`SET`], which holds [`DESTINATION`].
    async fn with_fixture() -> Self {
        let harness = Self::new();
        let created = harness
            .call(
                "POST",
                "/v1/sms-voice/configuration-sets",
                Some(json!({ "ConfigurationSetName": SET })),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "the fixture configuration set must be created, got {} {}",
            created.status, created.body
        );
        let attached = harness
            .call(
                "POST",
                &format!("/v1/sms-voice/configuration-sets/{SET}/event-destinations"),
                Some(json!({
                    "EventDestinationName": DESTINATION,
                    "EventDestination": { "Enabled": true },
                })),
            )
            .await;
        assert_eq!(
            attached.status, 200,
            "the fixture event destination must be created, got {} {}",
            attached.status, attached.body
        );
        harness
    }
}

/// Every operation that resolves a configuration set, as `(case, method, path, body)` built
/// from the set name the request addresses — one per handler that used to carry its own copy
/// of the lookup-and-refuse step.
fn set_addressing_calls(set: &str) -> Vec<(&'static str, &'static str, String, Option<Value>)> {
    vec![
        (
            "CreateConfigurationSetEventDestination",
            "POST",
            format!("/v1/sms-voice/configuration-sets/{set}/event-destinations"),
            Some(json!({
                "EventDestinationName": "added",
                "EventDestination": { "Enabled": true },
            })),
        ),
        (
            "GetConfigurationSetEventDestinations",
            "GET",
            format!("/v1/sms-voice/configuration-sets/{set}/event-destinations"),
            None,
        ),
        (
            "UpdateConfigurationSetEventDestination",
            "PUT",
            format!("/v1/sms-voice/configuration-sets/{set}/event-destinations/{DESTINATION}"),
            Some(json!({ "EventDestination": { "Enabled": false } })),
        ),
        (
            "DeleteConfigurationSetEventDestination",
            "DELETE",
            format!("/v1/sms-voice/configuration-sets/{set}/event-destinations/{DESTINATION}"),
            None,
        ),
        (
            "DeleteConfigurationSet",
            "DELETE",
            format!("/v1/sms-voice/configuration-sets/{set}"),
            None,
        ),
    ]
}

/// RULE: a configuration set name that resolves to nothing is the modelled
/// `NotFoundException` (404) with the one sentence naming that name, whichever operation
/// resolved it — and for the two operations whose path also names a destination, that first
/// step is what the request is answered with.
///
/// The rows differ along what the rule generalises over: the FORM of the unresolvable name
/// (never created, differing only in case, carrying each delimiter, digits, an underscore, a
/// prefix of the existing name, a long one) crossed with every operation that resolves a
/// set. The fixture set exists throughout, so no row can pass on a store that resolves
/// nothing at all.
#[tokio::test]
async fn an_unresolvable_configuration_set_name_is_one_refusal_for_every_operation() {
    let harness = Harness::with_fixture().await;

    for name in [
        "no-such-set",
        "RESOLUTION-SET",
        "Resolution-Set",
        "resolution.set",
        "resolution_set_2026",
        "resolution",
        "0123456789",
        "a-very-long-configuration-set-name-that-was-never-created-here",
    ] {
        let expected = format!("configuration set {name} does not exist");
        for (operation, method, path, body) in set_addressing_calls(name) {
            let answer = harness.call(method, &path, body).await;
            assert_eq!(
                answer.status, 404,
                "case {operation:?} on {name:?}: expected HTTP 404, got {} {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error_code(),
                "NotFoundException",
                "case {operation:?} on {name:?}: expected the modelled NotFoundException, got {}",
                answer.body
            );
            assert_eq!(
                answer.message(),
                expected,
                "case {operation:?} on {name:?}: expected {expected:?}, got {:?}",
                answer.message()
            );
        }
    }

    // The same resolution path SERVES the set that does exist, through every one of those
    // operations, in an order each of them can succeed in: so the rows above are refusals
    // of an unresolvable name and not of the whole path.
    for (operation, method, path, body) in [
        (
            "CreateConfigurationSetEventDestination",
            "POST",
            format!("/v1/sms-voice/configuration-sets/{SET}/event-destinations"),
            Some(json!({
                "EventDestinationName": "added",
                "EventDestination": { "Enabled": true },
            })),
        ),
        (
            "GetConfigurationSetEventDestinations",
            "GET",
            format!("/v1/sms-voice/configuration-sets/{SET}/event-destinations"),
            None,
        ),
        (
            "UpdateConfigurationSetEventDestination",
            "PUT",
            format!("/v1/sms-voice/configuration-sets/{SET}/event-destinations/{DESTINATION}"),
            Some(json!({ "EventDestination": { "Enabled": false } })),
        ),
        (
            "DeleteConfigurationSetEventDestination",
            "DELETE",
            format!("/v1/sms-voice/configuration-sets/{SET}/event-destinations/{DESTINATION}"),
            None,
        ),
        (
            "DeleteConfigurationSet",
            "DELETE",
            format!("/v1/sms-voice/configuration-sets/{SET}"),
            None,
        ),
    ] {
        let answer = harness.call(method, &path, body).await;
        assert_eq!(
            answer.status, 200,
            "case {operation:?} on the set that exists: expected HTTP 200, got {} {}",
            answer.status, answer.body
        );
    }
}

/// RULE: an event destination name that resolves to nothing inside a configuration set that
/// DOES exist is the modelled `NotFoundException` (404) with the one sentence naming both
/// the destination and the set that was resolved, for either operation that addresses a
/// destination.
///
/// The rows differ along what the rule generalises over: the FORM of the unresolvable
/// destination name (never created, differing only in case, carrying each delimiter, digits,
/// an underscore, a prefix of the existing name, a long one) crossed with both operations,
/// including a destination that existed and was already removed.
#[tokio::test]
async fn an_unresolvable_event_destination_name_is_one_refusal_for_both_operations() {
    let harness = Harness::with_fixture().await;

    for name in [
        "no-such-destination",
        "EVENTS",
        "Events",
        "events.all",
        "events_2026",
        "event",
        "0123456789",
        "a-very-long-event-destination-name-that-was-never-created-here",
    ] {
        let expected =
            format!("event destination {name} does not exist in configuration set {SET}");
        for (operation, method, body) in [
            (
                "UpdateConfigurationSetEventDestination",
                "PUT",
                Some(json!({ "EventDestination": { "Enabled": false } })),
            ),
            ("DeleteConfigurationSetEventDestination", "DELETE", None),
        ] {
            let answer = harness
                .call(
                    method,
                    &format!("/v1/sms-voice/configuration-sets/{SET}/event-destinations/{name}"),
                    body,
                )
                .await;
            assert_eq!(
                answer.status, 404,
                "case {operation:?} on {name:?}: expected HTTP 404, got {} {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error_code(),
                "NotFoundException",
                "case {operation:?} on {name:?}: expected the modelled NotFoundException, got {}",
                answer.body
            );
            assert_eq!(
                answer.message(),
                expected,
                "case {operation:?} on {name:?}: expected {expected:?}, got {:?}",
                answer.message()
            );
        }
    }

    // A destination that DID exist resolves for both operations, and once the delete has
    // removed it the next call to either of them gets that same one sentence.
    let updated = harness
        .call(
            "PUT",
            &format!("/v1/sms-voice/configuration-sets/{SET}/event-destinations/{DESTINATION}"),
            Some(json!({ "EventDestination": { "Enabled": false } })),
        )
        .await;
    assert_eq!(
        updated.status, 200,
        "the destination that exists must be updated, got {} {}",
        updated.status, updated.body
    );
    let deleted = harness
        .call(
            "DELETE",
            &format!("/v1/sms-voice/configuration-sets/{SET}/event-destinations/{DESTINATION}"),
            None,
        )
        .await;
    assert_eq!(
        deleted.status, 200,
        "the destination that exists must be deleted, got {} {}",
        deleted.status, deleted.body
    );

    let expected =
        format!("event destination {DESTINATION} does not exist in configuration set {SET}");
    for (operation, method, body) in [
        (
            "UpdateConfigurationSetEventDestination",
            "PUT",
            Some(json!({ "EventDestination": { "Enabled": false } })),
        ),
        ("DeleteConfigurationSetEventDestination", "DELETE", None),
    ] {
        let answer = harness
            .call(
                method,
                &format!("/v1/sms-voice/configuration-sets/{SET}/event-destinations/{DESTINATION}"),
                body,
            )
            .await;
        assert_eq!(
            answer.status, 404,
            "case {operation:?} after the delete: expected HTTP 404, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.message(),
            expected,
            "case {operation:?} after the delete: expected {expected:?}, got {:?}",
            answer.message()
        );
    }
}
