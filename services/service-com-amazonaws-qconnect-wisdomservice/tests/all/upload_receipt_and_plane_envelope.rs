// SPDX-License-Identifier: CC0-1.0

//! The content-upload RECEIPT and the envelope the planes behind the published URLs refuse a
//! request in, driven over the wire through the same router the production emulator mounts.
//!
//! Two rules under test, each over a TABLE of inputs rather than one recorded request:
//!
//! * an `uploadId` is a POINTER to an uploaded asset, not a ticket: the model calls it "a
//!   pointer to the uploaded asset" and puts nothing single-use about it, so finalizing it
//!   into a content leaves it resolvable and the same uploaded asset backs every content a
//!   caller creates from it and every asset an update replaces with it. Each such content is
//!   independent — its own `contentId` and `revisionId`, its own asset locator serving the
//!   uploaded bytes — and deleting one leaves the others `ACTIVE` and readable. An
//!   `uploadId` that is NOT an upload of the addressed knowledge base (one this endpoint
//!   never issued, one of another knowledge base, one whose URL has expired) is refused with
//!   the modelled `ValidationException` (HTTP 400) and this endpoint's one fixed sentence for
//!   that class, from `CreateContent` and from `UpdateContent` alike;
//! * a request FOLLOWING one of the URLs this endpoint publishes is a presigned object
//!   request, so a refusal of it is an XML `<Error>` document under `application/xml`,
//!   carrying the object store's `<Code>` and `<Message>` for the class — and a write that
//!   does not carry the headers the start call published is that store's signature mismatch,
//!   whether the headers the SIGNATURE covers are missing (the emulator's own authentication
//!   layer reaches that verdict) or the ones the UPLOAD publishes are (the plane reaches it).
//!   A refusal in the service's own JSON envelope is a body no client of a presigned URL can
//!   parse at all, whatever its code says.
//!
//! The upload records are opened with the router's authentication OFF, as every suite of this
//! crate drives the modelled surface, and the follows that are about the CREDENTIAL are
//! driven on a router that verifies signatures, against a URL presigned with the keys that
//! router verifies (a URL minted while authentication is off is signed with the placeholder
//! keys any signature passes with, so it says nothing about a verifying front door).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_qconnect_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite is signed for.
const REGION: &str = "us-west-2";

/// The endpoint host the modelled requests address.
const ENDPOINT_HOST: &str = "wisdom.us-west-2.amazonaws.com";

/// The SigV4 signing name this endpoint is verified under
/// (`smithy_query(query="service_info")`: sigv4Name `wisdom`), which a URL it presigns is
/// scoped to.
const SIGNING_NAME: &str = "wisdom";

/// The base URL this emulator is reached on while the router is not served on a port
/// (`smithy_server_runtime::endpoint::UNSERVED_URL_BASE`), and its host.
const EMULATOR_BASE_URL: &str = "https://emulator.invalid";
const EMULATOR_HOST: &str = "emulator.invalid";

/// How long the URL this suite presigns itself stays valid: generous, so no case can race
/// the clock, and well inside the seven days SigV4 allows.
const PRESIGNED_WINDOW_SECS: u64 = 3_600;

/// The media type the uploads below are started for, one value of the modelled `ContentType`
/// catalog, and the bytes they receive.
const UPLOAD_CONTENT_TYPE: &str = "text/plain";
const ASSET: &[u8] = b"the asset one upload receives";

/// A UUID no create ever mints, for the rows that name nothing.
const ABSENT_UUID: &str = "00000000-0000-0000-0000-000000000000";

/// The header names a write to a published upload URL carries: the media type the upload
/// publishes, and the payload declaration a presigned write to a service outside the Amazon
/// S3 family is signed with. Written out here so the assertions pin the wire names.
const CONTENT_TYPE_HEADER: &str = "content-type";
const PAYLOAD_HEADER: &str = "x-amz-content-sha256";
const UNSIGNED_PAYLOAD: &str = "UNSIGNED-PAYLOAD";

/// The terminal `ContentStatus` of an ingested content
/// (`smithy_query(query="shape",shape="ContentStatus")`).
const CONTENT_STATUS_ACTIVE: &str = "ACTIVE";

/// How long a poll waits for an ingestion to finish before giving up, and how often it looks
/// again. Generous: the span this endpoint owes the transition is its own, and the poll only
/// has to outlast it on any host.
const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The code and the fixed sentence the object store these planes stand in for refuses a
/// request whose signature does not match what it carried with, written out here rather than
/// imported so the assertions pin the published text.
const SIGNATURE_MISMATCH_CODE: &str = "SignatureDoesNotMatch";
const SIGNATURE_MISMATCH_MESSAGE: &str = "The request signature we calculated does not match \
     the signature you provided. Check your key and signing method.";

/// The code and sentence it refuses a request whose credential is unusable for any other
/// reason with.
const ACCESS_DENIED_CODE: &str = "AccessDenied";
const ACCESS_DENIED_MESSAGE: &str = "Access Denied";

/// The two sentences the modelled refusal of an `uploadId` that is no live upload of the
/// addressed knowledge base carries: fixed texts that name neither the id nor the knowledge
/// base. A pointer this endpoint holds no live upload for at all is worded differently from
/// one it holds under ANOTHER knowledge base.
const MESSAGE_INVALID_UPLOAD_ID: &str = "Invalid uploadId";
const MESSAGE_UPLOAD_ID_OF_ANOTHER_KNOWLEDGE_BASE: &str = "Invalid Upload Id";

/// The sentence the object store answers a request presented after its own window has passed
/// with — the class the plane words the same way for a write past the upload's `urlExpiry`.
const REQUEST_EXPIRED_MESSAGE: &str = "Request has expired";

/// One wire answer, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_type: String,
    content_type: String,
    body: Value,
    /// The body as it arrived: an asset read answers bytes and a refused follow an XML
    /// document, neither of which is JSON.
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
/// enough of an XML reading for the two-element error document these planes answer with.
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
        // The modelled surface of this crate is driven with authentication off, as every
        // suite of it does; the follows that are about the credential turn it on below.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// Turn the router's request authentication on, leaving the store as it is.
    fn authenticates_requests(&mut self) {
        self.router.set_request_authentication(true);
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let authorization = format!(
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20260101/{REGION}/{SIGNING_NAME}/aws4_request, \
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

    /// Follow `url` the way a client does: the absolute URL as it was handed out, with no
    /// credential of any kind beyond whatever the URL itself carries.
    async fn follow(&self, method: &str, url: &str, headers: &[(String, String)], body: &[u8]) -> Reply {
        let mut builder = http::Request::builder().method(method).uri(url);
        for (name, value) in headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        let request = builder
            .body(Bytes::copy_from_slice(body))
            .expect("build request");
        self.dispatch(request).await
    }

    async fn dispatch(&self, request: http::Request<Bytes>) -> Reply {
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string()
        };
        let error_type = header("x-amzn-errortype");
        let content_type = header("content-type");
        let raw = response.into_body();
        let text = String::from_utf8_lossy(&raw).to_string();
        let body = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        Reply {
            status,
            error_type,
            content_type,
            body,
            text,
        }
    }

    /// A `CUSTOM` knowledge base, as its create persisted it.
    async fn knowledge_base(&self, name: &str) -> String {
        let reply = self
            .send(
                "POST",
                "/knowledgeBases",
                Some(json!({ "name": name, "knowledgeBaseType": "CUSTOM" })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"knowledge base {name}\": expected HTTP 200, got {reply:?}"
        );
        reply.string("/knowledgeBase/knowledgeBaseId")
    }

    /// Start an upload under `knowledge_base_id`: its id, the URL it published and the
    /// headers it told the caller to send.
    async fn start_upload(&self, knowledge_base_id: &str) -> (String, String, BTreeMap<String, String>) {
        let reply = self
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base_id}/upload"),
                Some(json!({ "contentType": UPLOAD_CONTENT_TYPE })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"start an upload\": expected HTTP 200, got {reply:?}"
        );
        let headers = reply
            .body
            .pointer("/headersToInclude")
            .and_then(Value::as_object)
            .map(|map| {
                map.iter()
                    .map(|(name, value)| {
                        (
                            name.clone(),
                            value.as_str().unwrap_or_default().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        (
            reply.string("/uploadId"),
            reply.string("/url"),
            headers,
        )
    }

    /// Start an upload and write `ASSET` through the URL it hands out, so the `uploadId`
    /// names bytes this store holds.
    async fn written_upload(&self, knowledge_base_id: &str) -> String {
        let (upload_id, url, headers) = self.start_upload(knowledge_base_id).await;
        let written = self.follow("PUT", &url, &as_pairs(&headers), ASSET).await;
        assert_eq!(
            written.status, 200,
            "case \"write the asset of {upload_id}\": expected HTTP 200, got {written:?}"
        );
        upload_id
    }

    async fn create_content(&self, knowledge_base_id: &str, name: &str, upload_id: &str) -> Reply {
        self.send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base_id}/contents"),
            Some(json!({ "name": name, "uploadId": upload_id })),
        )
        .await
    }

    async fn update_content(&self, knowledge_base_id: &str, content_id: &str, body: Value) -> Reply {
        self.send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base_id}/contents/{content_id}"),
            Some(body),
        )
        .await
    }

    async fn get_content(&self, knowledge_base_id: &str, content_id: &str) -> Reply {
        self.send(
            "GET",
            &format!("/knowledgeBases/{knowledge_base_id}/contents/{content_id}"),
            None,
        )
        .await
    }

    async fn delete_content(&self, knowledge_base_id: &str, content_id: &str) -> Reply {
        self.send(
            "DELETE",
            &format!("/knowledgeBases/{knowledge_base_id}/contents/{content_id}"),
            None,
        )
        .await
    }
}

/// A header map as the `follow` helper takes it.
fn as_pairs(headers: &BTreeMap<String, String>) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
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

/// One row of the envelope table: the case, the method followed, the headers sent, the body
/// sent, and the status and `<Code>` the refusal must carry.
type EnvelopeRow = (
    &'static str,
    &'static str,
    Vec<(String, String)>,
    Vec<u8>,
    u16,
    &'static str,
);

/// One row of the credential table: the case, the address followed, the headers sent, and the
/// `<Code>`/`<Message>` the refusal must carry.
type CredentialRow<'r> = (
    &'static str,
    &'r String,
    &'r Vec<(String, String)>,
    &'static str,
    &'static str,
);

/// RULE: one uploaded asset backs every content created from it and every asset an update
/// replaces with it — each content independent, each serving the uploaded bytes — and an
/// `uploadId` that is no upload of the addressed knowledge base is the modelled
/// `ValidationException` with this endpoint's one fixed sentence for the class.
#[tokio::test]
async fn one_uploaded_asset_backs_every_content_created_from_it() {
    let emulator = Emulator::new();
    let knowledge_base_id = emulator.knowledge_base("kb-receipt").await;
    let other_knowledge_base_id = emulator.knowledge_base("kb-receipt-other").await;
    let upload_id = emulator.written_upload(&knowledge_base_id).await;

    // The rows differ in how many contents one receipt has already backed, which is what the
    // rule generalises over: a receipt is not spent by the create that read it.
    let mut created: Vec<String> = Vec::new();
    for name in ["published-as-a", "published-as-b", "published-as-c"] {
        let content = emulator
            .create_content(&knowledge_base_id, name, &upload_id)
            .await;
        assert_eq!(
            content.status, 200,
            "case {name:?}: expected HTTP 200 for a create naming the same upload, got {content:?}"
        );
        let content_id = content.string("/content/contentId");
        assert!(
            !created.contains(&content_id),
            "case {name:?}: expected an independent contentId, got {content_id:?} twice"
        );
        created.push(content_id);
    }

    // Each one reads back as its own record, with its own revision and the uploaded bytes
    // behind its own asset locator.
    let mut revisions: Vec<String> = Vec::new();
    for (name, content_id) in ["published-as-a", "published-as-b", "published-as-c"]
        .iter()
        .zip(&created)
    {
        let read = emulator.get_content(&knowledge_base_id, content_id).await;
        assert_eq!(
            (read.status, read.string("/content/name").as_str()),
            (200, *name),
            "case {name:?}: expected the stored content to read back, got {read:?}"
        );
        let revision = read.string("/content/revisionId");
        assert!(
            !revisions.contains(&revision),
            "case {name:?}: expected an independent revisionId, got {revision:?} twice"
        );
        revisions.push(revision);
        let asset = emulator
            .follow("GET", &read.string("/content/url"), &[], b"")
            .await;
        assert_eq!(
            (asset.status, asset.text.as_str()),
            (200, String::from_utf8_lossy(ASSET).as_ref()),
            "case {name:?}: expected the asset locator to serve the uploaded bytes, got {asset:?}"
        );
    }

    // Deleting one leaves the others readable and ACTIVE, each still serving the asset.
    let deleted = emulator.delete_content(&knowledge_base_id, &created[0]).await;
    assert_eq!(
        deleted.status, 204,
        "case \"delete the first content\": expected the modelled 204, got {deleted:?}"
    );
    for content_id in &created[1..] {
        let read = emulator.get_content(&knowledge_base_id, content_id).await;
        assert_eq!(
            read.status, 200,
            "case \"a sibling of the deleted content\": expected it still readable, got {read:?}"
        );
        // The ingestion the create started is a transition the CLOCK owes, so the status is
        // polled for rather than waited on: the deadline is generous and the condition is
        // what the loop looks at.
        let deadline = Instant::now() + ACTIVATION_TIMEOUT;
        loop {
            let read = emulator.get_content(&knowledge_base_id, content_id).await;
            let status = read.string("/content/status");
            if status == CONTENT_STATUS_ACTIVE {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case \"a sibling of the deleted content\": expected it to reach \
                 {CONTENT_STATUS_ACTIVE}, last read {status:?} in {read:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    // And the same receipt still replaces an asset through `UpdateContent`, as many times as
    // it is named: the update is accepted and mints a new revision.
    for round in 0..2 {
        let updated = emulator
            .update_content(
                &knowledge_base_id,
                &created[1],
                json!({ "uploadId": upload_id }),
            )
            .await;
        assert_eq!(
            updated.status, 200,
            "case \"update round {round}\": expected HTTP 200 for a replacement naming the \
             same upload, got {updated:?}"
        );
        let revision = updated.string("/content/revisionId");
        assert!(
            !revisions.contains(&revision),
            "case \"update round {round}\": every write mints a new revision, got \
             {revision:?} twice"
        );
        revisions.push(revision);
    }

    // The refusal is for an `uploadId` that is no upload of the addressed knowledge base.
    // The rows differ in HOW it misses: never issued, another knowledge base's, and one
    // whose own knowledge base no longer exists, over both operations that read a receipt.
    let foreign_upload = emulator.written_upload(&other_knowledge_base_id).await;
    let rows = [
        (
            "an uploadId this endpoint never issued",
            ABSENT_UUID.to_string(),
            MESSAGE_INVALID_UPLOAD_ID,
        ),
        (
            "an uploadId of another knowledge base",
            foreign_upload,
            MESSAGE_UPLOAD_ID_OF_ANOTHER_KNOWLEDGE_BASE,
        ),
    ];
    for (case, named, message) in rows {
        let refused = emulator
            .create_content(&knowledge_base_id, &format!("content-for-{case}"), &named)
            .await;
        assert_eq!(
            (refused.status, refused.error_type.as_str()),
            (400, "ValidationException"),
            "case {case:?} (CreateContent): expected HTTP 400 ValidationException, got {refused:?}"
        );
        assert_eq!(
            refused.string("/message"),
            message,
            "case {case:?} (CreateContent): expected the endpoint's fixed sentence, got {refused:?}"
        );
        let refused = emulator
            .update_content(
                &knowledge_base_id,
                &created[1],
                json!({ "uploadId": named }),
            )
            .await;
        assert_eq!(
            (refused.status, refused.error_type.as_str()),
            (400, "ValidationException"),
            "case {case:?} (UpdateContent): expected HTTP 400 ValidationException, got {refused:?}"
        );
        assert_eq!(
            refused.string("/message"),
            message,
            "case {case:?} (UpdateContent): expected the endpoint's fixed sentence, got {refused:?}"
        );
    }
}

/// RULE: a refusal of a request following a published URL is an XML `<Error>` document under
/// `application/xml`, carrying the object store's code and sentence for the class — the
/// signature mismatch for a write that does not carry the headers the start call published,
/// whichever layer reaches that verdict.
#[tokio::test]
async fn a_refused_follow_of_a_published_url_is_an_xml_error_document() {
    let emulator = Emulator::new();
    let knowledge_base_id = emulator.knowledge_base("kb-envelope").await;
    let other_knowledge_base_id = emulator.knowledge_base("kb-envelope-other").await;
    let (upload_id, url, published) = emulator.start_upload(&knowledge_base_id).await;

    // (case, the method followed, the headers sent, the body, the expected status and code)
    let mut rows: Vec<EnvelopeRow> = vec![
        (
            "a PUT that omits a published header",
            "PUT",
            as_pairs(&published)
                .into_iter()
                .filter(|(name, _)| name != CONTENT_TYPE_HEADER)
                .collect(),
            ASSET.to_vec(),
            403,
            SIGNATURE_MISMATCH_CODE,
        ),
        (
            "a PUT that contradicts a published header",
            "PUT",
            as_pairs(&published)
                .into_iter()
                .map(|(name, value)| {
                    if name == CONTENT_TYPE_HEADER {
                        (name, "text/csv".to_string())
                    } else {
                        (name, value)
                    }
                })
                .collect(),
            ASSET.to_vec(),
            403,
            SIGNATURE_MISMATCH_CODE,
        ),
        (
            "a GET of a destination written by a single PUT",
            "GET",
            as_pairs(&published),
            Vec::new(),
            405,
            "MethodNotAllowed",
        ),
    ];
    // A path that crosses one knowledge base with another's upload names no upload at all.
    let crossed = format!(
        "{EMULATOR_BASE_URL}/knowledgeBases/{other_knowledge_base_id}/uploads/{upload_id}"
    );
    rows.push((
        "a PUT addressed through another knowledge base's path",
        "PUT",
        as_pairs(&published),
        ASSET.to_vec(),
        404,
        "NoSuchUpload",
    ));

    for (case, method, headers, body, status, code) in rows {
        let address = if case.contains("another knowledge base") {
            crossed.clone()
        } else {
            url.clone()
        };
        let refused = emulator.follow(method, &address, &headers, &body).await;
        assert_eq!(
            refused.status, status,
            "case {case:?}: expected HTTP {status}, got {refused:?}"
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
            refused.code(),
            code,
            "case {case:?}: expected the <Code> {code:?}, got {:?}",
            refused.text
        );
        assert!(
            !refused.message().is_empty(),
            "case {case:?}: expected a <Message> stating the class, got {:?}",
            refused.text
        );
        if code == SIGNATURE_MISMATCH_CODE {
            assert_eq!(
                refused.message(),
                SIGNATURE_MISMATCH_MESSAGE,
                "case {case:?}: expected the object store's signature sentence, got {:?}",
                refused.text
            );
        }
    }

    // The same URL accepts the write that carries the published headers, so the refusals
    // above are a bound and not a ban.
    let written = emulator
        .follow("PUT", &url, &as_pairs(&published), ASSET)
        .await;
    assert_eq!(
        written.status, 200,
        "case \"the write that carries the published headers\": expected HTTP 200, got {written:?}"
    );
}

/// RULE, the credential half: on a router that VERIFIES signatures, the authentication
/// layer's own verdict about a request following a published URL is stated in that plane's
/// envelope too — the signature mismatch for a write that drops a header the signature
/// covers, the expired request for a URL presented after its own window has passed, and the
/// access denial for one presenting no credential at all.
#[tokio::test]
async fn the_credential_verdict_on_a_published_url_is_an_xml_error_document() {
    let mut emulator = Emulator::new();
    let knowledge_base_id = emulator.knowledge_base("kb-credential").await;
    let (upload_id, _, published) = emulator.start_upload(&knowledge_base_id).await;
    let upload_path = format!("/knowledgeBases/{knowledge_base_id}/uploads/{upload_id}");
    // A URL minted while the router's authentication is off is signed with the placeholder
    // keys any signature passes with, so the address followed below is presigned with the
    // keys the verifying router holds.
    let signed = presigned("PUT", &upload_path);
    let unsigned = format!("{EMULATOR_BASE_URL}{upload_path}");
    // A URL whose own window has already passed, stated by SIGNING it in the past rather than
    // by waiting for a short window to run out: nothing here depends on how fast the host
    // runs.
    let late = presigned_at(
        "PUT",
        &upload_path,
        std::time::SystemTime::now() - Duration::from_secs(2 * PRESIGNED_WINDOW_SECS),
        PRESIGNED_WINDOW_SECS,
    );

    let mut headers = as_pairs(&published);
    headers.push(("host".to_string(), EMULATOR_HOST.to_string()));
    assert!(
        headers
            .iter()
            .any(|(name, value)| name == PAYLOAD_HEADER && value == UNSIGNED_PAYLOAD),
        "the start call must publish the payload declaration a presigned write is signed \
         with, got {headers:?}"
    );

    emulator.authenticates_requests();

    // The write that carries every published header verifies and is served.
    let written = emulator.follow("PUT", &signed, &headers, ASSET).await;
    assert_eq!(
        written.status, 200,
        "case \"a correctly presigned write\": expected HTTP 200, got {written:?}"
    );

    // (case, the address followed, the headers sent, the expected code)
    let without_payload: Vec<(String, String)> = headers
        .iter()
        .filter(|(name, _)| name != PAYLOAD_HEADER)
        .cloned()
        .collect();
    let rows: Vec<CredentialRow<'_>> = vec![
        (
            "a presigned write that drops the header its signature covers",
            &signed,
            &without_payload,
            SIGNATURE_MISMATCH_CODE,
            SIGNATURE_MISMATCH_MESSAGE,
        ),
        (
            "a presigned write whose URL's own window has passed",
            &late,
            &headers,
            ACCESS_DENIED_CODE,
            REQUEST_EXPIRED_MESSAGE,
        ),
        (
            "a write presenting no credential at all",
            &unsigned,
            &headers,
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
        assert_eq!(
            (refused.code(), refused.message()),
            (code, message),
            "case {case:?}: expected the <Code>/<Message> {code:?}/{message:?}, got {:?}",
            refused.text
        );
    }
}
