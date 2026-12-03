// SPDX-License-Identifier: CC0-1.0

//! How this endpoint refuses the CONTENT plane of a knowledge base, over the wire,
//! through the same [`MultiServiceRouter`] the production emulator mounts.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one recorded
//! request:
//!
//! * the content plane is not served by a knowledge base whose type holds quick responses
//!   instead of content: EVERY content operation addressed to one is refused HTTP 400
//!   `ValidationException` with one sentence naming the stored type, before it looks a
//!   content up — so none of them reports a missing content, an empty page or a success
//!   for an API that knowledge base does not have;
//! * a content path whose `contentId` segment is no content identifier is refused by the
//!   front door before any member constraint is evaluated: HTTP 401 with the bare
//!   `{"message":"Unauthorized"}` body and no modelled error shape, for every form of
//!   segment the identifier form turns away and on every content route that carries one;
//! * `StartContentUpload` decides a `contentType` by TWO rules — the media types this
//!   endpoint knows at all, quoted back in full when a request is outside them, and the
//!   ones the addressed knowledge base's type HOLDS, which is a different refusal naming
//!   that type;
//! * an `importJobType` outside the value set `StartImportJob` admits is refused with the
//!   modelled `ValidationException` and AWS's constraint sentence, naming the member, the
//!   rejected value and the set — not the body layer's fixed sentence.
//!
//! This view of the shared `wisdom` endpoint answers under its own registration key (see
//! `src/service.rs`), which is what every request below is signed for. The harness is
//! this suite's own and is shared with `knowledge_base_last_modified`, which signs its
//! requests for a Region of its own.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_wisdom_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region the requests of this suite are signed for.
const REGION: &str = "us-west-2";

/// The routing key this service answers under (`src/service.rs`'s
/// `OWN_REGISTRATION_KEY`): the shared `wisdom` endpoint identity is served by the Amazon
/// Q in Connect crate, so this legacy model is addressed by its own key.
pub(crate) const ROUTE_KEY: &str = "com-amazonaws-wisdom-wisdomservice";

/// The three `KnowledgeBaseType` values the model declares
/// (`smithy_query(query="shape",shape="KnowledgeBaseType")`).
const TYPE_CUSTOM: &str = "CUSTOM";
const TYPE_EXTERNAL: &str = "EXTERNAL";
const TYPE_QUICK_RESPONSES: &str = "QUICK_RESPONSES";

/// A uuid of the modelled `Uuid` form no create ever mints: a well-formed content
/// identifier that names no content, so a request carrying it is authorized and then
/// answered by the handler.
const ABSENT_UUID: &str = "00000000-0000-0000-0000-000000000000";

/// The error codes this suite distinguishes: the one the service's own input refusal
/// carries, the one it reports a missing resource with, and the one the front door's
/// unauthorized refusal names (a shape no operation of this model declares, which is what
/// tells a client the service did not answer).
const VALIDATION: &str = "ValidationException";
const NOT_FOUND: &str = "ResourceNotFoundException";
const UNAUTHORIZED: &str = "UnauthorizedException";

/// The one fixed sentence the front door refuses a caller it cannot place with, written
/// out here rather than imported from the implementation so the assertion pins the wire
/// text.
const MESSAGE_UNAUTHORIZED: &str = "Unauthorized";

/// Every media type the `contentType` pattern this endpoint publishes admits, split by
/// which knowledge base takes an UPLOAD of one
/// (`smithy_query(query="shape",shape="ContentType",model_path="services/service-com-amazonaws-wisdom-wisdomservice/smithy-model/local-additions.json")`).
///
/// A knowledge base that holds documents takes an upload of a DOCUMENT. Each other family
/// the same pattern admits belongs to the plane that produces it: a guide is authored
/// through its own surface, an external source's JSON names the source it is ingested FROM
/// — the `sourceConfiguration` of an external knowledge base, or an import job's
/// `externalSourceConfiguration` — and the comma-separated file is the quick-response
/// IMPORT file, which is staged against the knowledge base that holds quick responses
/// rather than against one that holds documents.
const UPLOADABLE_MEDIA_TYPES: [&str; 4] = [
    "text/plain",
    "text/html",
    "application/pdf",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
];
const OTHER_PLANES_MEDIA_TYPES: [&str; 5] = [
    "application/json+guide",
    "text/csv",
    "application/x.wisdom-json;source=salesforce",
    "application/x.wisdom-json;source=servicenow",
    "application/x.wisdom-json;source=zendesk",
];

/// The media type the quick-response IMPORT file is staged under, which a knowledge base
/// that holds quick responses — and only that one — takes an upload of.
const IMPORT_FILE_MEDIA_TYPE: &str = "text/csv";

/// The expression this endpoint publishes for `StartContentUpload$contentType`: the
/// pattern above, quoted without the whole-value pair a model wraps a service's expression
/// in. Written out so the assertion pins the wire text rather than re-deriving it.
const PUBLISHED_MEDIA_TYPE_PATTERN: &str = r"(application/json\+guide)|(text/(plain|html|csv))|(application/(pdf|vnd\.openxmlformats-officedocument\.wordprocessingml\.document))|(application/x\.wisdom-json;source=(salesforce|servicenow|zendesk))";

/// The value set this endpoint lists for `ImportJobType`, in the order it lists them.
const PUBLISHED_IMPORT_JOB_TYPES: &str = "QUICK_RESPONSES, QUICK_REPLIES";

/// One wire answer, reduced to what a client branches on.
#[derive(Debug)]
pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) error_type: String,
    pub(crate) content_type: String,
    pub(crate) body: Value,
}

impl Reply {
    pub(crate) fn string(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    pub(crate) fn number(&self, pointer: &str) -> Option<f64> {
        self.body.pointer(pointer).and_then(Value::as_f64)
    }

    pub(crate) fn field(&self, pointer: &str) -> Option<&Value> {
        self.body.pointer(pointer)
    }

    /// The error code a client branches on: the `x-amzn-errortype` header, falling back to
    /// the body's `__type` for a protocol that carries it only there.
    pub(crate) fn code(&self) -> String {
        if self.error_type.is_empty() {
            self.string("/__type")
        } else {
            self.error_type.clone()
        }
    }

    pub(crate) fn message(&self) -> String {
        self.string("/message")
    }
}

/// Percent-encode one path label the way an AWS SDK encodes a non-greedy `@httpLabel`: an
/// ARN label carries `:` and `/`, which must not be read as path structure.
pub(crate) fn label(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// An emulator with just this service mounted on a fresh engine, driven in-process through
/// the production router.
pub(crate) struct Emulator {
    router: MultiServiceRouter,
    region: String,
}

impl Emulator {
    pub(crate) fn new() -> Self {
        Self::in_region(REGION)
    }

    /// An emulator every request of which is signed for `region`, which is where this
    /// endpoint serves it — the Region a resource it creates lives in.
    pub(crate) fn in_region(region: &str) -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signatures are not what these tests are about; the router still routes by the
        // SigV4 credential scope below, which is also where a resource's Region comes from.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self {
            router,
            region: region.to_string(),
        }
    }

    /// One signed call of this endpoint, built the way an SDK builds it.
    pub(crate) async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{}/{ROUTE_KEY}/aws4_request, \
             SignedHeaders=host, Signature=not-verified-in-this-suite",
            self.region
        );
        let host = format!("{ROUTE_KEY}.{}.amazonaws.com", self.region);
        let builder = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{uri}"))
            .header("host", host)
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
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                json!({ "unparsedBody": String::from_utf8_lossy(&bytes) })
            })
        };
        Reply {
            status,
            error_type,
            content_type,
            body,
        }
    }

    /// A knowledge base of `kind`, as its create persisted it: its id and its ARN.
    pub(crate) async fn knowledge_base(&self, name: &str, kind: &str) -> (String, String) {
        let reply = self
            .send(
                "POST",
                "/knowledgeBases",
                Some(json!({ "name": name, "knowledgeBaseType": kind })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"a {kind} knowledge base named {name}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        (
            reply.string("/knowledgeBase/knowledgeBaseId"),
            reply.string("/knowledgeBase/knowledgeBaseArn"),
        )
    }

    /// Start an upload of `content_type` under `knowledge_base_label`.
    async fn start_upload(&self, knowledge_base_label: &str, content_type: &str) -> Reply {
        self.send(
            "POST",
            &format!("/knowledgeBases/{}/upload", label(knowledge_base_label)),
            Some(json!({ "contentType": content_type })),
        )
        .await
    }
}

/// One content operation of this endpoint, as a request against a knowledge base label:
/// the operation's name, its method, the path under the knowledge base, and the body it
/// needs to reach the handler.
struct ContentCall {
    operation: &'static str,
    method: &'static str,
    /// The path AFTER `/knowledgeBases/<label>`.
    path: String,
    body: Option<Value>,
}

/// Every content operation this crate implements, each addressed at `content_label` where
/// it names a content.
///
/// The members each body carries are the operation's own required ones
/// (`smithy_query(query="operation",operation="CreateContent,SearchContent")`:
/// `CreateContent` requires `name` and `uploadId`, `SearchContent` requires
/// `searchExpression` whose `filters` are required too), so every row reaches its handler
/// rather than being turned away by a missing member.
fn content_calls(content_label: &str) -> Vec<ContentCall> {
    vec![
        ContentCall {
            operation: "GetContent",
            method: "GET",
            path: format!("/contents/{}", label(content_label)),
            body: None,
        },
        ContentCall {
            operation: "GetContentSummary",
            method: "GET",
            path: format!("/contents/{}/summary", label(content_label)),
            body: None,
        },
        ContentCall {
            operation: "DeleteContent",
            method: "DELETE",
            path: format!("/contents/{}", label(content_label)),
            body: None,
        },
        ContentCall {
            operation: "UpdateContent",
            method: "POST",
            path: format!("/contents/{}", label(content_label)),
            body: Some(json!({ "title": "a new title" })),
        },
        ContentCall {
            operation: "ListContents",
            method: "GET",
            path: "/contents".to_string(),
            body: None,
        },
        ContentCall {
            operation: "CreateContent",
            method: "POST",
            path: "/contents".to_string(),
            body: Some(json!({ "name": "a content", "uploadId": "an-upload-id" })),
        },
        ContentCall {
            operation: "SearchContent",
            method: "POST",
            path: "/search".to_string(),
            body: Some(json!({
                "searchExpression": {
                    "filters": [{ "field": "NAME", "operator": "EQUALS", "value": "a content" }]
                }
            })),
        },
    ]
}

/// The sentence this endpoint refuses the content plane of a knowledge base of `kind`
/// with: fixed text apart from the stored type it names.
fn message_content_plane_unsupported(kind: &str) -> String {
    format!("Content APIs are not supported for {kind} knowledge bases")
}

/// RULE: a knowledge base whose type holds quick responses serves NO content API, so every
/// one of them refuses it alike — with the modelled 400 and one sentence naming that type
/// — before looking a content up.
#[tokio::test]
async fn every_content_api_refuses_a_knowledge_base_whose_type_holds_no_content() {
    let emulator = Emulator::new();
    let (quick_responses, quick_responses_arn) = emulator
        .knowledge_base("content-plane-quick-responses", TYPE_QUICK_RESPONSES)
        .await;
    let (custom, _) = emulator
        .knowledge_base("content-plane-custom", TYPE_CUSTOM)
        .await;

    // Both label forms the model's `UuidOrArn` admits name the same record, so both are
    // refused the same way.
    for addressed in [quick_responses.as_str(), quick_responses_arn.as_str()] {
        for call in content_calls(ABSENT_UUID) {
            let reply = emulator
                .send(
                    call.method,
                    &format!("/knowledgeBases/{}{}", label(addressed), call.path),
                    call.body.clone(),
                )
                .await;
            let case = format!("{} on a {TYPE_QUICK_RESPONSES} knowledge base", call.operation);
            assert_eq!(
                (reply.status, reply.code().as_str()),
                (400, VALIDATION),
                "case {case:?}: expected HTTP 400 {VALIDATION}, got {} {:?} with {}",
                reply.status,
                reply.code(),
                reply.body
            );
            assert_eq!(
                reply.message(),
                message_content_plane_unsupported(TYPE_QUICK_RESPONSES),
                "case {case:?}: expected the sentence this endpoint words that class with, \
                 got {}",
                reply.body
            );
            assert_eq!(
                reply.content_type, "application/json",
                "case {case:?}: restJson1 answers application/json even for an error, got {:?}",
                reply.content_type
            );
        }
    }

    // The control: a knowledge base whose type DOES hold content never gets that sentence
    // — each call is answered by its own handler, which here finds no such content (or
    // refuses the upload receipt the create names).
    for call in content_calls(ABSENT_UUID) {
        let reply = emulator
            .send(
                call.method,
                &format!("/knowledgeBases/{}{}", label(&custom), call.path),
                call.body.clone(),
            )
            .await;
        let case = format!("{} on a {TYPE_CUSTOM} knowledge base", call.operation);
        assert_ne!(
            reply.message(),
            message_content_plane_unsupported(TYPE_CUSTOM),
            "case {case:?}: a knowledge base that holds content must not be refused the \
             content plane, got {}",
            reply.body
        );
        assert!(
            reply.status == 200 || reply.status == 400 || reply.status == 404,
            "case {case:?}: expected the handler's own answer, got {} with {}",
            reply.status,
            reply.body
        );
    }
}

/// RULE: on a content route, a path label that names no authorizable resource — the
/// content's own segment or the knowledge base holding it — means the route has no resource
/// to authorize, so the front door refuses it with 401 and its own bare envelope, before
/// the modelled label constraint is evaluated.
#[tokio::test]
async fn a_content_route_whose_path_names_no_authorizable_resource_is_unauthorized() {
    let emulator = Emulator::new();
    let (custom, _) = emulator
        .knowledge_base("content-route-custom", TYPE_CUSTOM)
        .await;

    // The rows differ along the FORM of the segment: a word, a word in another case, a
    // uuid one digit short, a uuid in upper case, an ARN of another service, and a blank
    // segment. Each is sent as an SDK sends a path label ([`label`]).
    let segments = [
        ("a word that is no identifier", "NOT-A-CONTENT-ID".to_string()),
        ("the same word in lower case", "not-a-content-id".to_string()),
        (
            "a uuid one hex digit short",
            "0000000-0000-0000-0000-000000000000".to_string(),
        ),
        (
            "a uuid in upper case",
            "AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA".to_string(),
        ),
        (
            "another service's ARN",
            format!("arn:aws:connect:{REGION}:000000000000:content/{custom}/{ABSENT_UUID}"),
        ),
        ("a blank segment", " ".to_string()),
    ];

    // Each form is tried in BOTH label positions the route carries: the content's own
    // segment, and the knowledge base's — the route is authorized by the resources its
    // path names, so either segment naming none is the same refusal.
    for (form, segment) in &segments {
        for (operation, method) in [("GetContent", "GET"), ("DeleteContent", "DELETE")] {
            for (position, path) in [
                (
                    "as the content",
                    format!(
                        "/knowledgeBases/{}/contents/{}",
                        label(&custom),
                        label(segment)
                    ),
                ),
                (
                    "as the knowledge base",
                    format!(
                        "/knowledgeBases/{}/contents/{ABSENT_UUID}",
                        label(segment)
                    ),
                ),
            ] {
                let case = format!("{operation} with {form} {position}");
                let reply = emulator.send(method, &path, None).await;
            assert_eq!(
                reply.status, 401,
                "case {case:?}: expected HTTP 401, got {} with {}",
                reply.status, reply.body
            );
            assert_eq!(
                reply.message(),
                MESSAGE_UNAUTHORIZED,
                "case {case:?}: expected the one fixed sentence, got {}",
                reply.body
            );
            // The body carries NOTHING else: no member of the request travels back, and no
            // modelled constraint clause either.
            assert_eq!(
                reply.body.as_object().map(|members| members.len()),
                Some(1),
                "case {case:?}: the refusal states the sentence and nothing else, got {}",
                reply.body
            );
            assert_ne!(
                reply.code(),
                VALIDATION,
                "case {case:?}: the refusal is the front door's, not a modelled constraint \
                 violation, got {}",
                reply.body
            );
            assert_eq!(
                reply.code(),
                UNAUTHORIZED,
                "case {case:?}: expected the code that layer names, got {}",
                reply.body
            );
            }
        }
    }

    // The controls. A WELL-FORMED content identifier is authorized and answered by the
    // handler, which reports the content as missing — so the 401 is about the form of the
    // segment and not about whether the content exists.
    for (operation, method) in [("GetContent", "GET"), ("DeleteContent", "DELETE")] {
        let case = format!("{operation} with a well-formed id this knowledge base does not hold");
        let reply = emulator
            .send(
                method,
                &format!("/knowledgeBases/{}/contents/{ABSENT_UUID}", label(&custom)),
                None,
            )
            .await;
        assert_eq!(
            (reply.status, reply.code().as_str()),
            (404, NOT_FOUND),
            "case {case:?}: expected HTTP 404 {NOT_FOUND}, got {} {:?} with {}",
            reply.status,
            reply.code(),
            reply.body
        );
    }

    // And a route that is NOT a content route keeps the modelled refusal of its own label:
    // the authorization stage is the content paths' own, so a knowledge base read states
    // the constraint its label broke.
    let reply = emulator
        .send("GET", "/knowledgeBases/not-a-knowledge-base", None)
        .await;
    assert_eq!(
        (reply.status, reply.code().as_str()),
        (400, VALIDATION),
        "case \"GetKnowledgeBase with a label outside the modelled form\": expected \
         HTTP 400 {VALIDATION}, got {} {:?} with {}",
        reply.status,
        reply.code(),
        reply.body
    );
}

/// RULE: `StartContentUpload` decides a `contentType` by two separate rules — the media
/// types this endpoint knows (quoted back in full when the request is outside them), and
/// the ones the addressed knowledge base's type takes an upload of.
#[tokio::test]
async fn a_start_content_upload_decides_the_media_type_by_the_pattern_and_by_the_type() {
    let emulator = Emulator::new();
    let (custom, _) = emulator
        .knowledge_base("media-type-custom", TYPE_CUSTOM)
        .await;

    // Every media type the pattern admits and a CUSTOM knowledge base supports is
    // accepted, and the slot it hands out is the upload's own.
    for media_type in UPLOADABLE_MEDIA_TYPES {
        let reply = emulator.start_upload(&custom, media_type).await;
        assert_eq!(
            reply.status, 200,
            "case {media_type:?}: a {TYPE_CUSTOM} knowledge base takes an upload of this \
             media type, got {} with {}",
            reply.status, reply.body
        );
        assert!(
            !reply.string("/uploadId").is_empty() && !reply.string("/url").is_empty(),
            "case {media_type:?}: the start must report the upload it persisted, got {}",
            reply.body
        );
        assert_eq!(
            reply
                .field("/headersToInclude")
                .and_then(|headers| headers.pointer("/content-type"))
                .and_then(Value::as_str),
            Some(media_type),
            "case {media_type:?}: the upload is minted for the media type asked for, got {}",
            reply.body
        );
    }

    // A media type the pattern admits that this knowledge base's type does not hold is
    // refused with the type the request addressed, named the way this endpoint names it
    // internally — a different refusal from the pattern one below.
    for media_type in OTHER_PLANES_MEDIA_TYPES {
        let reply = emulator.start_upload(&custom, media_type).await;
        assert_eq!(
            (reply.status, reply.code().as_str()),
            (400, VALIDATION),
            "case {media_type:?}: an asset of another plane is produced there rather than \
             uploaded into a knowledge base of documents, got {} {:?} with {}",
            reply.status,
            reply.code(),
            reply.body
        );
        assert_eq!(
            reply.message(),
            "Unsupported ContentType for KnowledgeBaseType: custom",
            "case {media_type:?}: expected the sentence naming the addressed type, got {}",
            reply.body
        );
    }

    // A media type the pattern does NOT admit is refused with AWS's constraint sentence,
    // which quotes the whole expression this endpoint publishes — including the first
    // alternative, the media type the snapshot model predates.
    let outside = ["image/png", "application/json", "text/markdown"];
    for media_type in outside {
        let reply = emulator.start_upload(&custom, media_type).await;
        assert_eq!(
            (reply.status, reply.code().as_str()),
            (400, VALIDATION),
            "case {media_type:?}: expected HTTP 400 {VALIDATION}, got {} {:?} with {}",
            reply.status,
            reply.code(),
            reply.body
        );
        assert_eq!(
            reply.message(),
            format!(
                "1 validation error detected: Value '{media_type}' at 'contentType' failed to \
                 satisfy constraint: Member must satisfy regular expression pattern: \
                 {PUBLISHED_MEDIA_TYPE_PATTERN}"
            ),
            "case {media_type:?}: expected the published expression quoted whole, got {}",
            reply.body
        );
    }

    // And a knowledge base of another type takes an upload of the media type IT holds and
    // of nothing else: the quick-response knowledge base stages the import file, and the
    // external one — whose content is ingested from its source — takes no upload at all.
    for (kind, named, takes) in [
        (TYPE_EXTERNAL, "external", None),
        (
            TYPE_QUICK_RESPONSES,
            "quick_replies",
            Some(IMPORT_FILE_MEDIA_TYPE),
        ),
    ] {
        let (knowledge_base, _) = emulator
            .knowledge_base(&format!("media-type-{named}"), kind)
            .await;
        for media_type in UPLOADABLE_MEDIA_TYPES.iter().chain(&OTHER_PLANES_MEDIA_TYPES) {
            let case = format!("{media_type:?} against a {kind} knowledge base");
            let reply = emulator.start_upload(&knowledge_base, media_type).await;
            if takes == Some(*media_type) {
                assert_eq!(
                    reply.status, 200,
                    "case {case:?}: this is the media type that knowledge base holds, got {} \
                     with {}",
                    reply.status, reply.body
                );
                continue;
            }
            assert_eq!(
                (reply.status, reply.code().as_str()),
                (400, VALIDATION),
                "case {case:?}: expected HTTP 400 {VALIDATION}, got {} {:?} with {}",
                reply.status,
                reply.code(),
                reply.body
            );
            assert_eq!(
                reply.message(),
                format!("Unsupported ContentType for KnowledgeBaseType: {named}"),
                "case {case:?}: expected the sentence naming the addressed type, got {}",
                reply.body
            );
        }
    }
}

/// RULE: an `importJobType` outside the value set this endpoint admits is refused with the
/// modelled `ValidationException` and AWS's constraint sentence — the member, the rejected
/// value and the admissible set — rather than the body layer's fixed sentence.
#[tokio::test]
async fn start_import_job_states_the_member_the_value_and_the_set_for_an_out_of_set_type() {
    let emulator = Emulator::new();
    let (knowledge_base, _) = emulator
        .knowledge_base("import-job-kb", TYPE_QUICK_RESPONSES)
        .await;

    // The rows differ along the FORM of the rejected value: another service's job type, a
    // declared value in the wrong case, a value carrying the error envelope's own
    // metacharacters, and the empty string.
    let rejected = [
        "KNOWLEDGE_BASE_CONTENT",
        "quick_responses",
        "\"}, \"__type\": \"Spoofed\", \"x\": \"",
        "",
    ];
    for value in rejected {
        let reply = emulator
            .send(
                "POST",
                &format!("/knowledgeBases/{}/importJobs", label(&knowledge_base)),
                Some(json!({ "importJobType": value, "uploadId": "an-upload-id" })),
            )
            .await;
        assert_eq!(
            (reply.status, reply.code().as_str()),
            (400, VALIDATION),
            "case {value:?}: expected HTTP 400 {VALIDATION}, got {} {:?} with {}",
            reply.status,
            reply.code(),
            reply.body
        );
        assert_eq!(
            reply.message(),
            format!(
                "1 validation error detected: Value '{value}' at 'importJobType' failed to \
                 satisfy constraint: Member must satisfy enum value set: \
                 [{PUBLISHED_IMPORT_JOB_TYPES}]"
            ),
            "case {value:?}: expected the member, the value and the set, got {}",
            reply.body
        );
    }

    // The control: a value the set admits is not refused that way at all — it reaches the
    // operation, which is still a scaffold and says so.
    let reply = emulator
        .send(
            "POST",
            &format!("/knowledgeBases/{}/importJobs", label(&knowledge_base)),
            Some(json!({ "importJobType": "QUICK_RESPONSES", "uploadId": "an-upload-id" })),
        )
        .await;
    assert_ne!(
        reply.code(),
        VALIDATION,
        "case \"the value set's own first value\": it must not be refused as outside the \
         set, got {} with {}",
        reply.status,
        reply.body
    );
}
