// SPDX-License-Identifier: CC0-1.0

//! The ONE `rpcv2Cbor` client this crate's suites drive the emulator with: it
//! dispatches over the same `MultiServiceRouter` front door the production
//! emulator serves, so a suite asserts what a client on the wire sees rather
//! than what a handler returned.
//!
//! Held here once because every suite in this crate makes the same call — the
//! operation's URI, the `smithy-protocol` header, a SigV4-family credential and
//! a body written by the generated schema serializer — and a second copy of that
//! request builder would let two suites disagree about what a request to this
//! service looks like. What differs between suites is the ASSERTIONS and the
//! domain helpers, which stay in the suite that owns them (each adds its own
//! `impl Emulator` block).

use std::sync::Arc;

use aws_smithy_schema::codec::{Codec, FinishSerializer};
use aws_smithy_schema::serde::{SerializableStruct, ShapeSerializer};
use aws_smithy_schema::Schema;
use aws_smithy_schema_server::{CborCodec, DeserializableStruct};
use service_com_amazonaws_partnercentralrevenuemeasurement_partnercentralrevenuemeasurement as prm;
use smithy_server_runtime::MultiServiceRouter;

use crate::cbor_request::{request_body, Cbor};

/// The Region a request's SigV4 credential scope names unless a suite asks for
/// another, and so the Region segment of every ARN the emulator mints for it.
pub(crate) const REGION: &str = "us-east-1";

/// This service's SigV4 signing name, which is one of the router's route keys.
pub(crate) const SIGNING_NAME: &str = "partnercentral";

/// The Smithy service shape name, which is the `rpcv2Cbor` URI's service
/// segment.
pub(crate) const SERVICE_SHAPE: &str = "PartnerCentralRevenueMeasurement";

/// The canonical emulator account id every ARN carries.
pub(crate) const ACCOUNT_ID: &str = "000000000000";

/// How a request names — or fails to name — a target service in the headers the
/// framework's routing-key resolver reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Routing {
    /// An `AWS4-HMAC-SHA256` credential scope naming this service's signing
    /// name: the signal the resolver reads first.
    SignedScope,
    /// A SigV4A `AWS4-ECDSA-P256-SHA256` header, whose credential scope carries
    /// no Region field, so the resolver reads no service out of it. This
    /// service's model lists `aws.auth#sigv4a` FIRST.
    SigV4a,
    /// A presigned URL carrying its SigV4A scope in `X-Amz-Credential`, which
    /// the resolver reads no service out of for the same reason.
    PresignedSigV4a,
    /// No credential at all, and a loopback host: nothing names a service and
    /// the caller presented nothing.
    Unattributed,
}

/// One emulator holding exactly this service, dispatched over HTTP.
pub(crate) struct Emulator {
    router: MultiServiceRouter,
    /// The Region this emulator's requests are signed for, which is the Region
    /// segment of every ARN it mints. A suite that needs its own ARN namespace
    /// — the audit suite, which reads records emitted by every suite in this
    /// test binary — gets one of its own.
    region: String,
}

/// A dispatched response: the HTTP status, the envelope headers and the raw
/// body.
pub(crate) struct Answer {
    pub(crate) status: u16,
    content_type: String,
    smithy_protocol: String,
    body: Vec<u8>,
}

impl Emulator {
    /// The default: request authentication off, signing for [`REGION`].
    pub(crate) fn new() -> Self {
        Self::in_region(REGION)
    }

    /// One emulator whose requests are signed for `region`.
    pub(crate) fn in_region(region: &str) -> Self {
        Self::build(region, false)
    }

    /// One emulator with request authentication on or off, which is the
    /// `--auth on|off` front door.
    pub(crate) fn with_authentication(enabled: bool) -> Self {
        Self::build(REGION, enabled)
    }

    /// The SINGLE shared engine, exactly as `core/router/src/lib.rs` builds it.
    fn build(region: &str, authenticate: bool) -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(authenticate);
        router.register_service(prm::EmulatedService::new(engine));
        Self {
            router,
            region: region.to_string(),
        }
    }

    /// One call to `operation`, with `input` serialized through the generated
    /// schema serializer — the same path a client built from this project's
    /// types takes.
    pub(crate) async fn call<I: SerializableStruct>(
        &self,
        operation: &str,
        schema: &Schema,
        input: &I,
    ) -> Answer {
        let codec = CborCodec::default();
        let mut serializer = codec.create_serializer();
        serializer
            .write_struct(schema, input)
            .expect("a serializable request body");
        self.call_raw(operation, serializer.finish()).await
    }

    /// One call carrying `payload` as its body.
    pub(crate) async fn call_raw(&self, operation: &str, payload: Vec<u8>) -> Answer {
        self.dispatch_as(SERVICE_SHAPE, operation, payload, Routing::SignedScope)
            .await
    }

    /// One call whose body is built entry by entry — for a member the generated
    /// serializer cannot carry (see [`crate::cbor_request`]).
    pub(crate) async fn call_entries(&self, operation: &str, entries: Vec<(&str, Cbor)>) -> Answer {
        self.call_raw(operation, request_body(entries)).await
    }

    /// One request, addressed to `service`'s `rpcv2Cbor` URI and naming its
    /// target service the way `routing` says.
    pub(crate) async fn dispatch_as(
        &self,
        service: &str,
        operation: &str,
        payload: Vec<u8>,
        routing: Routing,
    ) -> Answer {
        let region = self.region.as_str();
        let mut request = http::Request::builder()
            .method("POST")
            .uri(match routing {
                // A presigned request names its scope in the query string, which
                // is where the framework reads a presigned key from.
                Routing::PresignedSigV4a => format!(
                    "/service/{service}/operation/{operation}\
                     ?X-Amz-Algorithm=AWS4-ECDSA-P256-SHA256\
                     &X-Amz-Credential=AKIDEMULATOR%2F20260101%2F{SIGNING_NAME}%2Faws4_request"
                ),
                _ => format!("/service/{service}/operation/{operation}"),
            })
            .header("content-type", "application/cbor")
            .header("smithy-protocol", "rpc-v2-cbor");
        request = match routing {
            Routing::SignedScope => request.header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEMULATOR/20260101/{region}/{SIGNING_NAME}/\
                     aws4_request, SignedHeaders=host;x-amz-date, Signature=00000000"
                ),
            ),
            // A SigV4A credential scope is `<akid>/<date>/<service>/aws4_request`
            // — no Region field — under an algorithm the resolver does not read.
            Routing::SigV4a => request.header("host", "127.0.0.1:9297").header(
                "authorization",
                format!(
                    "AWS4-ECDSA-P256-SHA256 Credential=AKIDEMULATOR/20260101/{SIGNING_NAME}/\
                     aws4_request, SignedHeaders=host;x-amz-date, Signature=00000000"
                ),
            ),
            // A presigned request carries that same scope in the query string.
            Routing::PresignedSigV4a => request.header("host", "127.0.0.1:9297"),
            // A loopback host names no service, which is where a client pointed
            // at this emulator reaches it, and nothing else names one either.
            Routing::Unattributed => request.header("host", "127.0.0.1:9297"),
        };
        let request = request
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string()
        };
        Answer {
            status: response.status().as_u16(),
            content_type: header("content-type"),
            smithy_protocol: header("smithy-protocol"),
            body: response.body().to_vec(),
        }
    }
}

impl Answer {
    /// The decoded output of a call that must have succeeded.
    pub(crate) fn ok<T: DeserializableStruct>(&self, case: &str) -> T {
        assert_eq!(
            self.status, 200,
            "case {case:?}: expected HTTP 200, got {} with body {}",
            self.status,
            self.render()
        );
        self.decodable_cbor(case);
        self.decode(case)
    }

    /// Assert a modelled failure: the status the model gives the error, and the
    /// error code the `rpcv2Cbor` envelope carries in `__type`.
    pub(crate) fn is_error(&self, case: &str, status: u16, code: &str) {
        assert_eq!(
            self.status, status,
            "case {case:?}: expected HTTP {status} {code}, got {} with body {}",
            self.status,
            self.render()
        );
        assert!(
            self.mentions(code),
            "case {case:?}: expected the error code {code:?} in the body, got {}",
            self.render()
        );
    }

    /// [`Answer::is_error`], and the message the refusal has to carry.
    pub(crate) fn is_error_saying(&self, case: &str, status: u16, code: &str, message: &str) {
        self.is_error(case, status, code);
        assert!(
            self.mentions(message),
            "case {case:?}: expected the message {message:?} in the body, got {}",
            self.render()
        );
        self.decodable_cbor(case);
    }

    /// The body decoded as `T`.
    pub(crate) fn decode<T: DeserializableStruct>(&self, case: &str) -> T {
        let codec = CborCodec::default();
        let mut deserializer = codec.create_deserializer(&self.body);
        T::deserialize(&mut deserializer)
            .unwrap_or_else(|error| panic!("case {case:?}: undecodable response body: {error}"))
    }

    /// Assert the `rpcv2Cbor` envelope: the two response headers the protocol
    /// requires, and a body that is a CBOR map rather than another encoding.
    ///
    /// The first byte of a CBOR map is major type 5 — `0xa0..=0xbb` for a
    /// definite length, `0xbf` for an indefinite one (RFC 8949 section 3). A
    /// JSON body starts `{` (`0x7b`), which a CBOR reader takes for a text
    /// string whose 8-byte length follows, and an XML body starts `<`
    /// (`0x3c`).
    pub(crate) fn decodable_cbor(&self, case: &str) {
        assert_eq!(
            (self.content_type.as_str(), self.smithy_protocol.as_str()),
            ("application/cbor", "rpc-v2-cbor"),
            "case {case:?}: expected the rpcv2Cbor envelope headers, got {:?} and {:?} with body \
             {}",
            self.content_type,
            self.smithy_protocol,
            self.render()
        );
        let first = self.body.first().copied();
        assert!(
            first.is_some_and(|byte| (0xa0..=0xbb).contains(&byte) || byte == 0xbf),
            "case {case:?}: expected a CBOR map body, got first byte {first:?} and body {}",
            self.render()
        );
    }

    /// Whether the body carries `needle` as a text string. CBOR writes a
    /// definite-length text string as its UTF-8 bytes after a header byte, so a
    /// byte-window search finds any string member's value.
    pub(crate) fn mentions(&self, needle: &str) -> bool {
        self.body
            .windows(needle.len())
            .any(|window| window == needle.as_bytes())
    }

    /// The body as lossy text, for an assertion message.
    pub(crate) fn render(&self) -> String {
        String::from_utf8_lossy(&self.body).escape_debug().to_string()
    }

    /// The raw response body, for a suite asserting on the encoding itself.
    pub(crate) fn body_bytes(&self) -> &[u8] {
        &self.body
    }
}

/// The ARN of a revenue attribution, as this service mints it.
pub(crate) fn attribution_arn(catalog: &str, attribution_id: &str) -> String {
    format!(
        "arn:aws:partnercentral:{REGION}:{ACCOUNT_ID}:catalog/{catalog}/revenue-attribution/\
         {attribution_id}"
    )
}

/// The ARN of a marketplace revenue share, as this service mints it.
pub(crate) fn share_arn(catalog: &str, share_id: &str) -> String {
    format!(
        "arn:aws:partnercentral:{REGION}:{ACCOUNT_ID}:catalog/{catalog}/\
         marketplace-revenue-share/{share_id}"
    )
}
