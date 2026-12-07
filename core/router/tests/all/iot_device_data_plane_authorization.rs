// SPDX-License-Identifier: CC0-1.0

//! WHO the IoT data plane's REST routes are served to, and what a DEVICE call to them is
//! answered.
//!
//! AWS publishes ONE host for an account's data endpoint and serves these routes on it to two
//! callers. An API caller signs its request with a credential of the account, so the request
//! names this service in its SigV4 credential scope and is governed by that identity's IAM
//! policies. A DEVICE presents no credential at all — the X.509 client certificate of its
//! mutual-TLS connection is the principal — so its request names no service in ANY of the
//! three signals the front door resolves one from, and it is governed by the IoT POLICIES
//! attached to that principal.
//!
//! The rules these cases assert:
//!
//! * a request that names no service and addresses a route this plane's own model binds is
//!   CLAIMED by this plane, as AWS dispatches a REST request that carries nothing naming a
//!   service, and answered in this plane's own envelope — never as a request that addresses no
//!   service at all, which says nothing about the call and cannot be told from a wrong URL;
//! * such a call is authorized against the IoT policies IN EFFECT for the principal its
//!   connection presents, and a call no policy in effect allows is refused HTTP 403 —
//!   `ForbiddenException`, `message` null beside the per-request `traceId` — and performs
//!   nothing: no message is published, no retained message is stored and no shadow moves;
//! * a policy of the account that WOULD allow the call but is attached to another principal is
//!   not in effect for it, so it grants it nothing;
//! * presenting a credential is what makes a call an API call: the same request lines, signed,
//!   are served exactly as before;
//! * a method and URI this model binds no route for is still claimed by nobody.
//!
//! It needs both IoT services on one engine: the policies and the certificate the account
//! holds are the IoT control plane's records, and the routes are the data plane's.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call of this suite is addressed in.
const REGION: &str = "us-east-1";

/// The access key id the account's own calls present.
const ACCOUNT_KEY_ID: &str = "AKIDACCOUNT000000000";

/// The host a DEVICE addresses the account's data endpoint by: the `host:port` this emulator
/// publishes for it. Its first label is numeric, so it names no service — which is why a
/// device call reaches the front door with nothing naming one.
const DEVICE_HOST: &str = "127.0.0.1:9297";

/// The status and error shape this plane refuses a call it is not authorized to perform with,
/// and the two members of the envelope that refusal is written in.
const FORBIDDEN_STATUS: u16 = 403;
const FORBIDDEN_EXCEPTION: &str = "ForbiddenException";
const MESSAGE_MEMBER: &str = "message";
const TRACE_ID_MEMBER: &str = "traceId";

/// What the front door answers a request that addresses no service at all: the answer a device
/// call must NOT get any more.
const UNKNOWN_SERVICE: &str = "UnknownService";

/// The thing, topic and shadow the rows address.
const THING_NAME: &str = "vpce-restricted-thing";
const TOPIC: &str = "fleet/telemetry";
const CLIENT_ID: &str = "vpce-restricted-client";

/// The emulator these rows run against: the IoT control plane and the IoT data plane on ONE
/// engine — the shape `core/router/src/lib.rs` mounts them in.
struct Emulator {
    router: MultiServiceRouter,
}

fn emulator() -> Emulator {
    built(false)
}

/// The same emulator with the front door's REQUEST AUTHENTICATION on, as a served emulator
/// runs it: the layer that verifies every signature then reaches a device call — which
/// presents none — before this plane's own authorization gate does.
fn emulator_verifying_signatures() -> Emulator {
    built(true)
}

fn built(authenticating: bool) -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(authenticating);
    router.register_service(
        service_com_amazonaws_iot_awsiotservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_iotdataplane_iotmoonrakerservice::EmulatedService::new(engine),
    );
    Emulator { router }
}

/// One HTTP answer, reduced to what these rows assert on.
struct Answer {
    status: u16,
    /// The `x-amzn-errortype` header, where a restJson1 client resolves the error shape of a
    /// refusal from.
    error_type: Option<String>,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

impl Emulator {
    /// One call signed for `signing_name`, as the account's own credential: an API call, whose
    /// credential scope is what names the service.
    async fn signed(&self, method: &str, uri: &str, signing_name: &str, body: Vec<u8>) -> Answer {
        let authorization = format!(
            "AWS4-HMAC-SHA256 \
             Credential={ACCOUNT_KEY_ID}/20260101/{REGION}/{signing_name}/aws4_request, \
             SignedHeaders=host, Signature=0000"
        );
        self.dispatch(
            method,
            uri,
            &format!("{signing_name}.{REGION}.amazonaws.com"),
            Some(&authorization),
            body,
        )
        .await
    }

    /// One call as a DEVICE makes it: addressed at the account's data endpoint, presenting no
    /// SigV4 credential in either of SigV4's two presentations.
    async fn as_a_device(&self, method: &str, uri: &str, body: Vec<u8>) -> Answer {
        self.dispatch(method, uri, DEVICE_HOST, None, body).await
    }

    async fn dispatch(
        &self,
        method: &str,
        uri: &str,
        host: &str,
        authorization: Option<&str>,
        body: Vec<u8>,
    ) -> Answer {
        let mut request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", host)
            .header("content-type", "application/json");
        if let Some(authorization) = authorization {
            request = request.header("authorization", authorization);
        }
        let response = self
            .router
            .dispatch(
                request
                    .body(bytes::Bytes::from(body))
                    .expect("the test request is well formed"),
            )
            .await;
        Answer {
            status: response.status().as_u16(),
            error_type: response
                .headers()
                .get("x-amzn-errortype")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string),
            body: response.into_body().to_vec(),
        }
    }

    /// One control-plane call that must be served, answered with its JSON body.
    async fn control(&self, case: &str, method: &str, uri: &str, body: Option<Value>) -> Value {
        let body = match body {
            Some(body) => serde_json::to_vec(&body).expect("the request body serializes"),
            None => Vec::new(),
        };
        let answer = self.signed(method, uri, "iot", body).await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: the IoT control plane answered {} for {method} {uri}: {}",
            answer.status,
            answer.text()
        );
        answer.json()
    }
}

/// Every route this plane's model binds, as a DEVICE addresses it: the method and the request
/// target.
///
/// Source: `smithy_query(query="digest",
/// model_path="services/service-com-amazonaws-iotdataplane-iotmoonrakerservice/smithy-model/com-amazonaws-iotdataplane-iotmoonrakerservice.json")`
/// — all 11 operations, each with the `@http` method and URI it binds. The publish route
/// appears twice, because an MQTT topic name is HIERARCHICAL and a device writes its levels
/// either way: escaped, as an SDK writes a label the model does not spell greedy, and literal,
/// as every other client writes a topic into a URL.
fn device_routes() -> Vec<(&'static str, &'static str, String)> {
    vec![
        (
            "a publish to a single-level topic",
            "POST",
            "/topics/telemetry?qos=1".to_string(),
        ),
        (
            "a publish to a hierarchical topic, its levels escaped",
            "POST",
            format!("/topics/{}?qos=1&retain=true", TOPIC.replace('/', "%2F")),
        ),
        (
            "a publish to a hierarchical topic, its levels written literally",
            "POST",
            format!("/topics/{TOPIC}?qos=1&retain=true"),
        ),
        (
            "the read of one retained message",
            "GET",
            format!("/retainedMessage/{}", TOPIC.replace('/', "%2F")),
        ),
        (
            "the account-wide retained-message listing",
            "GET",
            "/retainedMessage".to_string(),
        ),
        (
            "a shadow read",
            "GET",
            format!("/things/{THING_NAME}/shadow"),
        ),
        (
            "a shadow write",
            "POST",
            format!("/things/{THING_NAME}/shadow"),
        ),
        (
            "a shadow delete",
            "DELETE",
            format!("/things/{THING_NAME}/shadow"),
        ),
        (
            "the named-shadow listing",
            "GET",
            format!("/api/things/shadow/ListNamedShadowsForThing/{THING_NAME}"),
        ),
        (
            "a connection read",
            "GET",
            format!("/connections/{CLIENT_ID}"),
        ),
        (
            "a connection's subscriptions",
            "GET",
            format!("/connections/{CLIENT_ID}/subscriptions"),
        ),
        (
            "a connection disconnect",
            "DELETE",
            format!("/connections/{CLIENT_ID}"),
        ),
        (
            // `topic` is a `@required` `@httpQuery` binding of this route
            // (`smithy_query(query="operation",operation="SendDirectMessage")`), so a request
            // that carries none addresses this route at all — which is what keeps the claim
            // exactly as narrow as the model.
            "a direct message to a connection",
            "POST",
            format!("/connections/{CLIENT_ID}/messages?topic=telemetry"),
        ),
    ]
}

/// The body a row sends: a shadow document for a shadow write, a direct message for the
/// connection route, a payload for a publish, and nothing for a read.
fn body_for(method: &str, target: &str) -> Vec<u8> {
    if method != "POST" {
        return Vec::new();
    }
    if target.contains("/shadow") {
        return serde_json::to_vec(&json!({ "state": { "desired": { "interval": 30 } } }))
            .expect("the shadow document serializes");
    }
    br#"{"temperature":21}"#.to_vec()
}

/// The IoT policy document the account writes to pin publishing to ONE interface VPC endpoint:
/// an `iot:Publish` grant whose `Condition` names the endpoint a request must have arrived
/// through.
fn publish_pinned_to_an_endpoint(endpoint: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["iot:Connect", "iot:Publish"],
            "Resource": "*",
            "Condition": { "StringEquals": { "aws:SourceVpce": endpoint } },
        }],
    })
}

/// An IoT policy the account holds that allows every one of this plane's actions
/// unconditionally — the grant a device call would need, written so that what the rows observe
/// is WHO it is in effect for and not what it says.
fn every_action_allowed() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": "iot:*", "Resource": "*" }],
    })
}

/// What a device call this plane is not authorized to perform is answered with: HTTP 403
/// naming `ForbiddenException`, in the two-member envelope this plane writes every refusal in
/// — and never the front door's answer about a request that addresses no service.
fn refused_as_this_plane(case: &str, answer: &Answer) {
    let rendered = answer.text();
    assert_eq!(
        answer.status, FORBIDDEN_STATUS,
        "case {case:?}: a device call no IoT policy in effect allows must be \
         {FORBIDDEN_STATUS}, got {} with {rendered:?}",
        answer.status
    );
    assert_eq!(
        answer.error_type.as_deref(),
        Some(FORBIDDEN_EXCEPTION),
        "case {case:?}: expected the refusal to name {FORBIDDEN_EXCEPTION}, got {:?}",
        answer.error_type
    );
    assert!(
        !rendered.contains(UNKNOWN_SERVICE),
        "case {case:?}: a device call must be answered by this plane, not as a request \
         addressing no service, got {rendered:?}"
    );
    let refusal = answer.json();
    let members = refusal
        .as_object()
        .map(serde_json::Map::len)
        .unwrap_or_default();
    assert_eq!(
        members, 2,
        "case {case:?}: expected the two-member refusal envelope, got {rendered:?}"
    );
    assert!(
        refusal.get(MESSAGE_MEMBER).is_some_and(Value::is_null),
        "case {case:?}: expected a null {MESSAGE_MEMBER}, got {rendered:?}"
    );
    assert!(
        refusal
            .get(TRACE_ID_MEMBER)
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty()),
        "case {case:?}: expected the envelope's {TRACE_ID_MEMBER}, got {rendered:?}"
    );
}

/// A device call to every route of this plane is claimed by this plane and refused HTTP 403 by
/// the IoT policies in effect for the principal its connection presents — having published
/// nothing — while the same request lines, signed, are served as API calls, and a request line
/// this model binds no route for is still claimed by nobody.
#[tokio::test]
async fn a_device_call_is_claimed_by_this_plane_and_decided_by_the_iot_policies_in_effect() {
    let emulator = emulator();

    // The account's own records, written through the IoT control plane: a certificate to be a
    // device's principal, a policy pinning publishing to one interface VPC endpoint, and a
    // policy that allows everything — both attached to that certificate. So every grant this
    // account holds is in effect for THAT principal and for no other, which is what the device
    // call below is refused on.
    let certificate = emulator
        .control(
            "the account's certificate",
            "POST",
            "/keys-and-certificate?setAsActive=true",
            None,
        )
        .await;
    let certificate_arn = certificate
        .get("certificateArn")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        !certificate_arn.is_empty(),
        "expected the created certificate's ARN, got {certificate}"
    );
    let pinned = publish_pinned_to_an_endpoint("vpce-0a1b2c3d4e5f67890");
    for (policy_name, document) in [
        ("pinned-to-the-endpoint", pinned),
        ("allows-everything", every_action_allowed()),
    ] {
        emulator
            .control(
                policy_name,
                "POST",
                &format!("/policies/{policy_name}"),
                Some(json!({ "policyDocument": document.to_string() })),
            )
            .await;
        emulator
            .control(
                policy_name,
                "PUT",
                &format!("/target-policies/{policy_name}"),
                Some(json!({ "target": certificate_arn })),
            )
            .await;
    }

    // EVERY route, as a device addresses it: claimed by this plane, refused 403 by the
    // policies in effect for the principal the connection presents, performing nothing.
    for (case, method, target) in device_routes() {
        let body = body_for(method, &target);
        let answer = emulator.as_a_device(method, &target, body).await;
        refused_as_this_plane(case, &answer);
    }

    // The refused publishes performed NOTHING: the account's retained-message listing is
    // empty and the one topic a row published to with `retain=true` has no retained message,
    // both read back through the signed API.
    let listed = emulator.signed("GET", "/retainedMessage", "iotdata", Vec::new()).await;
    let retained = listed
        .json()
        .get("retainedTopics")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or_default();
    assert_eq!(
        (listed.status, retained),
        (200, 0),
        "a refused device publish must retain nothing, got {} with {}",
        listed.status,
        listed.text()
    );
    let read = emulator
        .signed(
            "GET",
            &format!("/retainedMessage/{}", TOPIC.replace('/', "%2F")),
            "iotdata",
            Vec::new(),
        )
        .await;
    assert_eq!(
        read.status, 404,
        "a refused device publish must store no retained message, got {} with {}",
        read.status,
        read.text()
    );

    // …and the refused shadow write moved no shadow: the thing has none.
    let shadow = emulator
        .signed(
            "GET",
            &format!("/things/{THING_NAME}/shadow"),
            "iotdata",
            Vec::new(),
        )
        .await;
    assert_eq!(
        shadow.status, 404,
        "a refused device shadow write must leave the thing without a shadow, got {} with {}",
        shadow.status,
        shadow.text()
    );

    // The SAME request lines, SIGNED, are API calls: presenting a credential of the account is
    // what makes a call one, and such a call is decided by that identity's IAM policies — not
    // by any IoT policy — so none of them is refused on authorization grounds.
    for (case, method, target) in device_routes() {
        let served = emulator
            .signed(method, &target, "iotdata", body_for(method, &target))
            .await;
        assert_ne!(
            served.status, FORBIDDEN_STATUS,
            "case {case:?}: the same call presenting a credential of the account is an API call \
             and must not be refused, got {} with {}",
            served.status,
            served.text()
        );
    }

    // A request line this model binds no route for is claimed by nobody, whatever it presents:
    // this claim is as narrow as the model, so the front door still answers such a request
    // itself.
    for (case, method, target) in [
        ("a method the publish URI does not bind", "PUT", "/topics/telemetry"),
        ("a path no route of this plane covers", "GET", "/nothing/here"),
    ] {
        let answer = emulator.as_a_device(method, target, Vec::new()).await;
        let rendered = answer.text();
        assert!(
            answer.status == 404 && rendered.contains(UNKNOWN_SERVICE),
            "case {case:?}: expected the front door's own answer for a request addressing no \
             service, got {} with {rendered:?}",
            answer.status
        );
    }
}

/// With the front door's REQUEST AUTHENTICATION on — as a served emulator runs it — the layer
/// that verifies every signature reaches a device call before this plane's authorization gate
/// does. Its verdict is about a SigV4 credential a device call never presents, so the answer is
/// still this plane's own authorization refusal: the SAME status, shape and envelope, never a
/// SigV4 diagnostic and never an answer about a request that addresses no service.
#[tokio::test]
async fn a_device_call_is_refused_in_this_planes_envelope_when_signatures_are_verified() {
    let emulator = emulator_verifying_signatures();
    for (case, method, target) in device_routes() {
        let answer = emulator
            .as_a_device(method, &target, body_for(method, &target))
            .await;
        refused_as_this_plane(case, &answer);
    }
}
