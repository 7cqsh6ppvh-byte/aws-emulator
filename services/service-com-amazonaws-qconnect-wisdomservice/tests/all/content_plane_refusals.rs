// SPDX-License-Identifier: CC0-1.0

//! How this endpoint refuses the CONTENT plane of a knowledge base, over the wire, through
//! the same router the production emulator mounts.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one recorded
//! request:
//!
//! * the content plane is not served by a knowledge base whose type holds quick responses
//!   instead of content: EVERY content operation addressed to one is refused HTTP 400
//!   `ValidationException` with one sentence naming the stored type, before it looks a
//!   content up — so none of them reports a missing content, an empty page or a success
//!   for an API that knowledge base does not have;
//! * a content route whose path labels name no authorizable resource — the content's own
//!   segment, or the knowledge base holding it — is refused by the front door before any
//!   member constraint is evaluated: HTTP 401 with the bare `{"message":"Unauthorized"}`
//!   body, for every form of segment the identifier form turns away, in either label
//!   position, on both content routes;
//! * an `importJobType` outside the value set `StartImportJob` admits is refused with the
//!   modelled `ValidationException` and AWS's constraint sentence, naming the member, the
//!   rejected value and the set — not the body layer's fixed sentence.
//!
//! The harness is `content_constraint_refusals`'s: the same router, the same signed
//! Region, the same knowledge-base helper.

use serde_json::{json, Value};

use super::content_constraint_refusals::{Emulator, REGION, VALIDATION};

/// The `KnowledgeBaseType` values this suite addresses
/// (`smithy_query(query="shape",shape="KnowledgeBaseType")` declares five).
const TYPE_CUSTOM: &str = "CUSTOM";
const TYPE_QUICK_RESPONSES: &str = "QUICK_RESPONSES";

/// A uuid of the modelled `Uuid` form no create ever mints: a well-formed identifier that
/// names no resource, so a request carrying it is authorized and then answered by the
/// handler.
const ABSENT_UUID: &str = "00000000-0000-0000-0000-000000000000";

/// The code this endpoint reports a missing resource with, and the one the front door's
/// unauthorized refusal names (a shape no operation of this model declares for that
/// status, which is what tells a client the service did not answer).
const NOT_FOUND: &str = "ResourceNotFoundException";
const UNAUTHORIZED: &str = "UnauthorizedException";

/// The one fixed sentence that refusal states, written out here rather than imported from
/// the implementation so the assertion pins the wire text.
const MESSAGE_UNAUTHORIZED: &str = "Unauthorized";

/// The value set this endpoint lists for `ImportJobType`, in the order it lists them.
const PUBLISHED_IMPORT_JOB_TYPES: &str = "QUICK_RESPONSES, QUICK_REPLIES";

/// Percent-encode one path label the way an AWS SDK encodes a non-greedy `@httpLabel`.
fn label(value: &str) -> String {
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

/// The sentence this endpoint refuses the content plane of a knowledge base of `kind`
/// with: fixed text apart from the stored type it names.
fn message_content_plane_unsupported(kind: &str) -> String {
    format!("Content APIs are not supported for {kind} knowledge bases")
}

/// One content operation of this endpoint, as a request against a knowledge base label.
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
/// (`smithy_query(query="operation",operation="CreateContent,SearchContent")`), so every
/// row reaches its handler rather than being turned away by a missing member.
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

/// RULE: a knowledge base whose type holds quick responses serves NO content API, so every
/// one of them refuses it alike — with the modelled 400 and one sentence naming that type
/// — before looking a content up.
#[tokio::test]
async fn every_content_api_refuses_a_knowledge_base_whose_type_holds_no_content() {
    let emulator = Emulator::new();
    let quick_responses = emulator
        .knowledge_base("content-plane-quick-responses", TYPE_QUICK_RESPONSES)
        .await;
    let custom = emulator
        .knowledge_base("content-plane-custom", TYPE_CUSTOM)
        .await;

    for call in content_calls(ABSENT_UUID) {
        let reply = emulator
            .send(
                call.method,
                &format!("/knowledgeBases/{quick_responses}{}", call.path),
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
            "case {case:?}: expected the sentence this endpoint words that class with, got {}",
            reply.body
        );
    }

    // The control: a knowledge base whose type DOES hold content never gets that sentence
    // — each call is answered by its own handler, which here finds no such content (or
    // refuses the upload receipt the create names).
    for call in content_calls(ABSENT_UUID) {
        let reply = emulator
            .send(
                call.method,
                &format!("/knowledgeBases/{custom}{}", call.path),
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

/// RULE: on a content route, a path label that names no authorizable resource means the
/// route has no resource to authorize, so the front door refuses it with 401 and its own
/// bare envelope, before the modelled label constraint is evaluated.
#[tokio::test]
async fn a_content_route_whose_path_names_no_authorizable_resource_is_unauthorized() {
    let emulator = Emulator::new();
    let custom = emulator
        .knowledge_base("content-route-custom", TYPE_CUSTOM)
        .await;

    // The rows differ along the FORM of the segment: a word, a word in another case, a
    // uuid one digit short, a uuid in upper case, an ARN of another service, and a blank
    // segment.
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
                    format!("/knowledgeBases/{}/contents/{ABSENT_UUID}", label(segment)),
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
                // The body carries NOTHING else: no member of the request travels back,
                // and no modelled constraint clause either.
                assert_eq!(
                    reply.body.as_object().map(|members| members.len()),
                    Some(1),
                    "case {case:?}: the refusal states the sentence and nothing else, got {}",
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

    // The control: a WELL-FORMED identifier is authorized and answered by the handler,
    // which reports the content as missing — so the 401 is about the form of the segment
    // and not about whether the resource exists.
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

    // And a route that is NOT a content route keeps the modelled refusal of its own label.
    let reply = emulator
        .send("GET", "/knowledgeBases/not-a-knowledge-base", None)
        .await;
    assert_eq!(
        (reply.status, reply.code().as_str()),
        (400, VALIDATION),
        "case \"GetKnowledgeBase with a label outside the modelled form\": expected HTTP 400 \
         {VALIDATION}, got {} {:?} with {}",
        reply.status,
        reply.code(),
        reply.body
    );
}

/// RULE: an `importJobType` outside the value set this endpoint admits is refused with the
/// modelled `ValidationException` and AWS's constraint sentence — the member, the rejected
/// value and the admissible set — rather than the body layer's fixed sentence.
#[tokio::test]
async fn start_import_job_states_the_member_the_value_and_the_set_for_an_out_of_set_type() {
    let emulator = Emulator::new();
    let knowledge_base = emulator
        .knowledge_base("import-job-kb", TYPE_QUICK_RESPONSES)
        .await;

    // The rows differ along the FORM of the rejected value: another kind of import, a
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
                &format!("/knowledgeBases/{knowledge_base}/importJobs"),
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

    // The control: a value the set admits is not refused that way at all. The operation's
    // own refusal of the rest of that request — the `uploadId` above names no upload this
    // endpoint issued — carries the same modelled code, so what the control reads is the
    // SENTENCE: whatever `StartImportJob` answers a value the set admits with, it is not
    // the out-of-set constraint sentence.
    let reply = emulator
        .send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base}/importJobs"),
            Some(json!({ "importJobType": "QUICK_RESPONSES", "uploadId": "an-upload-id" })),
        )
        .await;
    assert!(
        !reply.message().contains("enum value set"),
        "case \"the value set's own first value\": it must not be refused as outside the set, \
         got {} with {}",
        reply.status,
        reply.body
    );
}
