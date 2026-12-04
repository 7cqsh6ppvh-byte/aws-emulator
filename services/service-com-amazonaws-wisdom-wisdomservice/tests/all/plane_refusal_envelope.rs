// SPDX-License-Identifier: CC0-1.0

//! The ENVELOPE this endpoint refuses a request following one of its published URLs in.
//!
//! RULE: a request that follows an upload destination or a content-asset location is a
//! presigned object request — its credential travels in the URL's own query — so a refusal of
//! it is an XML `<Error>` document under `application/xml`, carrying the object store's
//! `<Code>` and `<Message>` for the class, and a write that does not carry the headers the
//! start call published is that store's signature mismatch. Which LAYER reaches the verdict
//! does not change the envelope: the emulator's own authentication layer judges the
//! credential the URL carries, and the plane judges the headers the upload publishes.
//!
//! Every client of a presigned URL (the AWS SDKs, the CLI, any S3-style uploader) parses such
//! a refusal as XML, so a refusal in this service's own JSON envelope is a body it cannot
//! read at all, whatever its code says.
//!
//! The rows differ along the way the request is unusable (no credential at all, a signature
//! the request's own headers no longer match, a published header dropped or contradicted) and
//! along which layer answers it. The modelled calls that publish the URL are signed for this
//! view's own registration key, as every suite of this crate signs them; the follows that are
//! about the CREDENTIAL run on a router that verifies signatures, against a URL presigned
//! with the keys that router holds (a URL minted while authentication is off is signed with
//! the placeholder keys any signature passes with, so it says nothing about a verifying front
//! door).

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_wisdom_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every modelled request in this suite is signed for, and the registration key
/// this view answers under (`src/service.rs`).
const REGION: &str = "us-west-2";
const ROUTE_KEY: &str = "com-amazonaws-wisdom-wisdomservice";
const ENDPOINT_HOST: &str = "com-amazonaws-wisdom-wisdomservice.us-west-2.amazonaws.com";

/// The SigV4 signing name this endpoint is verified under
/// (`smithy_query(query="service_info")`: sigv4Name `wisdom`), which a URL it presigns is
/// scoped to.
const SIGNING_NAME: &str = "wisdom";

/// The base URL this emulator is reached on while the router is not served on a port
/// (`smithy_server_runtime::endpoint::UNSERVED_URL_BASE`), and its host.
const EMULATOR_BASE_URL: &str = "https://emulator.invalid";
const EMULATOR_HOST: &str = "emulator.invalid";

/// How long the URL this suite presigns stays valid: generous, so no case can race the clock.
const PRESIGNED_WINDOW_SECS: u64 = 3_600;

/// The media type the upload is started for, and the bytes a write sends.
const UPLOAD_CONTENT_TYPE: &str = "text/plain";
const ASSET: &[u8] = b"an asset a refused write must not store";

/// The header names a write to a published upload URL carries: the media type the upload
/// publishes, and the payload declaration a presigned write to a service outside the Amazon
/// S3 family is signed with.
const CONTENT_TYPE_HEADER: &str = "content-type";
const PAYLOAD_HEADER: &str = "x-amz-content-sha256";
const UNSIGNED_PAYLOAD: &str = "UNSIGNED-PAYLOAD";

/// The code and the fixed sentence the object store this plane stands in for refuses a
/// request whose signature does not match what it carried with, written out here rather than
/// imported so the assertions pin the published text.
const SIGNATURE_MISMATCH_CODE: &str = "SignatureDoesNotMatch";
const SIGNATURE_MISMATCH_MESSAGE: &str = "The request signature we calculated does not match \
     the signature you provided. Check your key and signing method.";

/// The code and sentence it refuses a request whose credential is unusable for any other
/// reason with, and the one it words a request presented after its own window has passed
/// with — the class the plane words the same way for a write past the upload's `urlExpiry`.
const ACCESS_DENIED_CODE: &str = "AccessDenied";
const ACCESS_DENIED_MESSAGE: &str = "Access Denied";
const REQUEST_EXPIRED_MESSAGE: &str = "Request has expired";

/// One wire answer, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    content_type: String,
    body: Value,
    text: String,
}

impl Reply {
    fn string(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The `<Code>` the `<Error>` document states, or the empty string for an answer that is
    /// not one.
    fn code(&self) -> &str {
        element(&self.text, "Code")
    }

    /// The `<Message>` it states.
    fn message(&self) -> &str {
        element(&self.text, "Message")
    }
}

/// The text of `<name>…</name>` in `document`, or the empty string when it carries none —
/// enough of an XML reading for the two-element error document this plane answers with.
fn element<'d>(document: &'d str, name: &str) -> &'d str {
    document
        .split_once(&format!("<{name}>"))
        .and_then(|(_before, rest)| rest.split_once(&format!("</{name}>")))
        .map_or("", |(text, _after)| text)
}

/// This service alone, on a fresh engine, driven in-process through the production router.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    fn authenticates_requests(&mut self) {
        self.router.set_request_authentication(true);
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{ROUTE_KEY}/aws4_request, \
             SignedHeaders=host, Signature=not-verified-in-this-suite"
        );
        let builder = http::Request::builder()
            .method(method)
            .uri(format!("https://{ENDPOINT_HOST}{uri}"))
            .header("host", ENDPOINT_HOST)
            .header("authorization", authorization);
        let request = match &body {
            Some(value) => builder
                .header("content-type", "application/json")
                .body(Bytes::from(
                    serde_json::to_vec(value).expect("serialize body"),
                ))
                .expect("build request"),
            None => builder.body(Bytes::new()).expect("build request"),
        };
        self.dispatch(request).await
    }

    /// Follow `url` the way a client does: the absolute address, with no credential of any
    /// kind beyond whatever the URL itself carries.
    async fn follow(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Reply {
        let mut builder = http::Request::builder().method(method).uri(url);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder
            .body(Bytes::copy_from_slice(body))
            .expect("build request");
        self.dispatch(request).await
    }

    async fn dispatch(&self, request: http::Request<Bytes>) -> Reply {
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let raw = response.into_body();
        let text = String::from_utf8_lossy(&raw).to_string();
        let body = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        Reply {
            status,
            content_type,
            body,
            text,
        }
    }

    /// A `CUSTOM` knowledge base and an upload started under it: the upload's id and path.
    async fn given_upload(&self) -> (String, String) {
        let knowledge_base = self
            .send(
                "POST",
                "/knowledgeBases",
                Some(json!({ "name": "kb-plane-envelope", "knowledgeBaseType": "CUSTOM" })),
            )
            .await;
        assert_eq!(
            knowledge_base.status, 200,
            "case \"the knowledge base\": expected HTTP 200, got {knowledge_base:?}"
        );
        let knowledge_base_id = knowledge_base.string("/knowledgeBase/knowledgeBaseId");
        let started = self
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base_id}/upload"),
                Some(json!({ "contentType": UPLOAD_CONTENT_TYPE })),
            )
            .await;
        assert_eq!(
            started.status, 200,
            "case \"the upload\": expected HTTP 200, got {started:?}"
        );
        let upload_id = started.string("/uploadId");
        (
            upload_id.clone(),
            format!("/knowledgeBases/{knowledge_base_id}/uploads/{upload_id}"),
        )
    }
}

/// `method` and `path` as a URL presigned with the keys the router verifies, signed at
/// `signed_at` and valid for `valid_for_secs` — the same presigner the framework's URL signer
/// mints a destination with (`emulator_server::request_authentication::presign_url`).
fn presigned_at(
    method: &str,
    path: &str,
    signed_at: std::time::SystemTime,
    valid_for_secs: u64,
) -> String {
    let keys = ::emulator_server::request_authentication::SigV4Authenticator::for_this_process();
    let target = ::emulator_server::request_authentication::PresignTarget {
        endpoint: EMULATOR_BASE_URL,
        method,
        signing_name: SIGNING_NAME,
        region: REGION,
        path,
        query: &[],
        headers: &[],
    };
    ::emulator_server::request_authentication::presign_url(
        &target,
        &keys.access_key_id,
        &keys.secret_access_key,
        signed_at,
        valid_for_secs,
    )
    .expect("the plane's own path presigns")
}

/// [`presigned_at`] for a URL signed now and valid for [`PRESIGNED_WINDOW_SECS`].
fn presigned(method: &str, path: &str) -> String {
    presigned_at(
        method,
        path,
        std::time::SystemTime::now(),
        PRESIGNED_WINDOW_SECS,
    )
}

/// One row of the refusal table: the case, the address followed, the headers sent, and the
/// `<Code>`/`<Message>` the refusal must carry.
type RefusalRow<'r> = (
    &'static str,
    &'r String,
    &'r Vec<(&'static str, &'static str)>,
    &'static str,
    &'static str,
);

#[tokio::test]
async fn every_refusal_of_a_published_url_is_an_xml_error_document() {
    let mut emulator = Emulator::new();
    let (_upload_id, upload_path) = emulator.given_upload().await;
    let signed = presigned("PUT", &upload_path);
    let unsigned = format!("{EMULATOR_BASE_URL}{upload_path}");
    // A URL whose own window has already passed, stated by SIGNING it in the past rather than
    // by waiting for a short window to run out: nothing here depends on how fast the host
    // runs.
    let late = presigned_at(
        "PUT",
        &upload_path,
        std::time::SystemTime::now() - std::time::Duration::from_secs(2 * PRESIGNED_WINDOW_SECS),
        PRESIGNED_WINDOW_SECS,
    );

    // The headers a correctly presigned write carries: the host it was signed for, the media
    // type the upload publishes, and the payload declaration the signature covers.
    let every_header: Vec<(&'static str, &'static str)> = vec![
        ("host", EMULATOR_HOST),
        (CONTENT_TYPE_HEADER, UPLOAD_CONTENT_TYPE),
        (PAYLOAD_HEADER, UNSIGNED_PAYLOAD),
    ];
    let without_payload: Vec<(&'static str, &'static str)> = every_header
        .iter()
        .copied()
        .filter(|(name, _)| *name != PAYLOAD_HEADER)
        .collect();
    let without_media_type: Vec<(&'static str, &'static str)> = every_header
        .iter()
        .copied()
        .filter(|(name, _)| *name != CONTENT_TYPE_HEADER)
        .collect();
    let contradicting_media_type: Vec<(&'static str, &'static str)> = every_header
        .iter()
        .copied()
        .map(|(name, value)| {
            if name == CONTENT_TYPE_HEADER {
                (name, "text/csv")
            } else {
                (name, value)
            }
        })
        .collect();

    emulator.authenticates_requests();

    // The write that carries every published header verifies and is served, so the refusals
    // below are a bound and not a ban.
    let written = emulator
        .follow("PUT", &signed, &every_header, ASSET)
        .await;
    assert_eq!(
        written.status, 200,
        "case \"a correctly presigned write\": expected HTTP 200, got {written:?}"
    );

    // (case, the address followed, the headers sent, the expected <Code>/<Message>)
    let rows: Vec<RefusalRow<'_>> = vec![
        (
            "a presigned write that drops the header its signature covers",
            &signed,
            &without_payload,
            SIGNATURE_MISMATCH_CODE,
            SIGNATURE_MISMATCH_MESSAGE,
        ),
        (
            "a presigned write that omits the header the upload publishes",
            &signed,
            &without_media_type,
            SIGNATURE_MISMATCH_CODE,
            SIGNATURE_MISMATCH_MESSAGE,
        ),
        (
            "a presigned write that contradicts the header the upload publishes",
            &signed,
            &contradicting_media_type,
            SIGNATURE_MISMATCH_CODE,
            SIGNATURE_MISMATCH_MESSAGE,
        ),
        (
            "a presigned write whose URL's own window has passed",
            &late,
            &every_header,
            ACCESS_DENIED_CODE,
            REQUEST_EXPIRED_MESSAGE,
        ),
        (
            "a write presenting no credential at all",
            &unsigned,
            &every_header,
            ACCESS_DENIED_CODE,
            ACCESS_DENIED_MESSAGE,
        ),
    ];
    for (case, address, sent, code, message) in rows {
        let refused = emulator.follow("PUT", address, sent, ASSET).await;
        assert_eq!(
            refused.status, 403,
            "case {case:?}: expected HTTP 403, got {refused:?}"
        );
        assert_eq!(
            refused.content_type, "application/xml",
            "case {case:?}: a refusal of a presigned request is an XML document, got {refused:?}"
        );
        assert!(
            refused.text.contains("<Error>") && refused.text.contains("</Error>"),
            "case {case:?}: expected an <Error> document, got {:?}",
            refused.text
        );
        assert_eq!(
            (refused.code(), refused.message()),
            (code, message),
            "case {case:?}: expected the <Code>/<Message> {code:?}/{message:?}, got {:?}",
            refused.text
        );
    }
}
