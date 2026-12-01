// SPDX-License-Identifier: CC0-1.0

//! How `Retrieve` WORDS a per-association retrieval failure, driven end-to-end over the same
//! router the production emulator mounts.
//!
//! The rule under test, asserted over a table of every class of source a retrieval cannot read
//! rather than one request: one logical failure is worded by its CONTEXT, so the three places a
//! client can read about the same missing resource carry three different sentences —
//!
//! * the per-association entry of a retrieval that still succeeded describes the CLASS of that
//!   one source's failure (`RetrieveError$message`, "a human-readable description of the
//!   retrieval failure for the assistant association");
//! * the refusal of a request that named that source ALONE states what the whole CALL could
//!   not do; and
//! * a direct read of the same resource (`GetAssistantAssociation`, `GetKnowledgeBase`) keeps
//!   the sentence its own family is refused with.
//!
//! Each sentence is fixed text for its class and context, carrying nothing from the request —
//! the entry identifies its source in its own `associationId`, and the refusal reports the
//! resource it is about in the exception's own `resourceName`.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_qconnect_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite is signed for.
const REGION: &str = "us-west-2";

/// The endpoint host those requests address.
const ENDPOINT_HOST: &str = "wisdom.us-west-2.amazonaws.com";

/// Well-formed `Uuid` values no create of this suite ever mints, for the rows naming a source
/// this assistant holds nothing under. The all-zero id is NOT one: it names the
/// system-managed session every assistant is provisioned with.
const ABSENT_UUIDS: [&str; 4] = [
    "ffffffff-ffff-ffff-ffff-ffffffffffff",
    "eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee",
    "dddddddd-dddd-dddd-dddd-dddddddddddd",
    "cccccccc-cccc-cccc-cccc-cccccccccccc",
];

/// The two `AssociationType` values the model declares
/// (`smithy_query(query="shape",shape="AssociationType")`).
const TYPE_KNOWLEDGE_BASE: &str = "KNOWLEDGE_BASE";
const TYPE_EXTERNAL_BEDROCK: &str = "EXTERNAL_BEDROCK_KNOWLEDGE_BASE";

/// A Bedrock knowledge-base ARN and an IAM role ARN inside the modelled patterns of
/// `ExternalBedrockKnowledgeBaseConfig` — resources of ANOTHER service, which this emulator
/// does not hold.
const BEDROCK_ARN: &str = "arn:aws:bedrock:us-west-2:123456789012:knowledge-base/KB0123ABCD";
const ACCESS_ROLE_ARN: &str = "arn:aws:iam::123456789012:role/QConnectBedrockAccess";

/// The `RetrieveErrorCode` values a per-association failure carries
/// (`smithy_query(query="shape",shape="RetrieveErrorCode")`).
const CODE_RESOURCE_NOT_FOUND: &str = "RESOURCE_NOT_FOUND";
const CODE_DEPENDENCY_FAILED: &str = "DEPENDENCY_FAILED";

/// The sentences the per-association ENTRIES of a retrieval carry, written out here rather
/// than imported from the implementation so the assertions pin the wording a client reads.
const ENTRY_ASSOCIATION_NOT_FOUND: &str = "Could not find the specified association.";
const ENTRY_KNOWLEDGE_BASE_UNAVAILABLE: &str =
    "Associated knowledge base does not exist or is not active.";

/// The sentences the REFUSAL of a request naming a single unreadable source carries.
const REFUSAL_NO_ACTIVE_ASSOCIATION: &str = "Could not find Active Association of type";
const REFUSAL_KNOWLEDGE_BASE_NOT_ACTIVE: &str = "Associated knowledge base is not active.";
const REFUSAL_KNOWLEDGE_BASE_MISSING: &str = "Associated knowledge base does not exist.";

/// The sentence a request that depends on a service outside this one is described with, in
/// both contexts — the one class whose entry and refusal coincide, because the sentence the
/// model states for `DependencyFailedException` is about the request rather than a resource of
/// this account.
const MESSAGE_DEPENDENCY_FAILED: &str =
    "The request failed because it depends on another request that failed.";

/// The sentences a DIRECT read of the missing resource is refused with, which no
/// per-association failure of a retrieval may be worded by.
const DIRECT_READ_ASSOCIATION_NOT_FOUND: &str = "Assistant Association does not exist.";
const DIRECT_READ_KNOWLEDGE_BASE_NOT_FOUND: &str = "Knowledge Base does not exist.";

/// One wire answer, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_type: String,
    body: Value,
}

impl Reply {
    fn string(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The `(associationId, code, message)` of every `errors` entry, in the order they were
    /// reported.
    fn errors(&self) -> Vec<(String, String, String)> {
        self.body
            .pointer("/errors")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|entry| {
                let member = |name: &str| {
                    entry
                        .pointer(&format!("/{name}"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                };
                (member("associationId"), member("code"), member("message"))
            })
            .collect()
    }

    /// How many results the answer reported.
    fn result_count(&self) -> usize {
        self.body
            .pointer("/results")
            .and_then(Value::as_array)
            .map_or(0, Vec::len)
    }
}

/// An emulator with just this service mounted on a fresh engine, driven in-process through the
/// production router.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signatures are not what this suite is about; the router still routes by the SigV4
        // credential scope below, which is also where an ARN's region comes from.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/wisdom/aws4_request, \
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
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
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

    /// One assistant, as its create persisted it.
    async fn assistant(&self, name: &str) -> String {
        let reply = self
            .send(
                "POST",
                "/assistants",
                Some(json!({ "name": name, "type": "AGENT" })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"assistant {name}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        reply.string("/assistant/assistantId")
    }

    /// One `CUSTOM` knowledge base, created WITH an ingestion of its documents for a retrieval
    /// to read, or without one when `ingested` is false.
    async fn knowledge_base(&self, name: &str, ingested: bool) -> String {
        let mut body = json!({ "name": name, "knowledgeBaseType": "CUSTOM" });
        if ingested {
            // One chunking strategy of the modelled catalog
            // (`smithy_query(query="shape",shape="ChunkingConfiguration")`).
            body["vectorIngestionConfiguration"] = json!({
                "chunkingConfiguration": {
                    "chunkingStrategy": "FIXED_SIZE",
                    "fixedSizeChunkingConfiguration": {
                        "maxTokens": 300,
                        "overlapPercentage": 20,
                    },
                }
            });
        }
        let reply = self.send("POST", "/knowledgeBases", Some(body)).await;
        assert_eq!(
            reply.status, 200,
            "case \"knowledge base {name}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        reply.string("/knowledgeBase/knowledgeBaseId")
    }

    /// One assistant association of `assistant_id`, answering its id.
    async fn association(&self, assistant_id: &str, association: Value) -> String {
        let reply = self
            .send(
                "POST",
                &format!("/assistants/{assistant_id}/associations"),
                Some(association),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"association under {assistant_id}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        reply.string("/assistantAssociation/assistantAssociationId")
    }

    /// One association naming a knowledge base of this service.
    async fn knowledge_base_association(&self, assistant_id: &str, knowledge_base: &str) -> String {
        self.association(
            assistant_id,
            json!({
                "associationType": TYPE_KNOWLEDGE_BASE,
                "association": { "knowledgeBaseId": knowledge_base },
            }),
        )
        .await
    }

    /// `Retrieve` out of the named associations.
    async fn retrieve(&self, assistant_id: &str, associations: &[&str]) -> Reply {
        self.send(
            "POST",
            &format!("/assistants/{assistant_id}/retrieve"),
            Some(json!({
                "retrievalQuery": "which refund window applies to a dispatched order",
                "retrievalConfiguration": {
                    "knowledgeSource": { "assistantAssociationIds": associations },
                    "numberOfResults": 10,
                },
            })),
        )
        .await
    }

    /// Delete one resource, asserting the modelled 204.
    async fn delete(&self, case: &str, uri: &str) {
        let reply = self.send("DELETE", uri, None).await;
        assert_eq!(
            reply.status, 204,
            "case {case:?}: expected HTTP 204, got {} with {}",
            reply.status, reply.body
        );
    }
}

/// One source a retrieval cannot read: how the request names it, what its per-association
/// entry must carry, and what a request naming it ALONE must be refused with.
struct Unretrievable {
    case: &'static str,
    label: String,
    code: &'static str,
    entry_message: String,
    refusal_status: u16,
    refusal_type: &'static str,
    refusal_message: String,
}

/// One assistant holding a readable source beside every class of unreadable one.
struct Fixture {
    assistant_id: String,
    /// The association whose knowledge base serves retrieval, so a multi-source request is a
    /// retrieval that still succeeded.
    readable: String,
    rows: Vec<Unretrievable>,
    /// The association that was deleted, and the knowledge base that was, for the direct reads.
    deleted_association: String,
    deleted_knowledge_base: String,
}

impl Fixture {
    async fn new(emulator: &Emulator) -> Self {
        let assistant_id = emulator.assistant("wording-assistant").await;
        let serving = emulator.knowledge_base("wording-serving", true).await;
        let readable = emulator
            .knowledge_base_association(&assistant_id, &serving)
            .await;

        // An association whose knowledge base this account no longer holds: the association
        // outlives the knowledge base it was made against.
        let orphaned_knowledge_base = emulator.knowledge_base("wording-orphaned", true).await;
        let orphaned = emulator
            .knowledge_base_association(&assistant_id, &orphaned_knowledge_base)
            .await;
        emulator
            .delete(
                "delete the orphaned knowledge base",
                &format!("/knowledgeBases/{orphaned_knowledge_base}"),
            )
            .await;

        // An association whose knowledge base has no ingestion of its documents, so it serves
        // no retrieval.
        let unindexed_knowledge_base = emulator.knowledge_base("wording-unindexed", false).await;
        let unindexed = emulator
            .knowledge_base_association(&assistant_id, &unindexed_knowledge_base)
            .await;

        // An association naming data outside this service.
        let bedrock = emulator
            .association(
                &assistant_id,
                json!({
                    "associationType": TYPE_EXTERNAL_BEDROCK,
                    "association": {
                        "externalBedrockKnowledgeBaseConfig": {
                            "bedrockKnowledgeBaseArn": BEDROCK_ARN,
                            "accessRoleArn": ACCESS_ROLE_ARN,
                        }
                    },
                }),
            )
            .await;

        // An association this assistant DID hold and no longer does. It names a knowledge base
        // of its own: one assistant holds at most one association per knowledge base.
        let removed_knowledge_base = emulator.knowledge_base("wording-removed", true).await;
        let removed = emulator
            .knowledge_base_association(&assistant_id, &removed_knowledge_base)
            .await;
        emulator
            .delete(
                "delete the association",
                &format!("/assistants/{assistant_id}/associations/{removed}"),
            )
            .await;

        let no_active_association =
            format!("{REFUSAL_NO_ACTIVE_ASSOCIATION} {TYPE_KNOWLEDGE_BASE}");
        let rows = vec![
            Unretrievable {
                case: "an id this assistant holds no association under",
                label: ABSENT_UUIDS[0].to_string(),
                code: CODE_RESOURCE_NOT_FOUND,
                entry_message: ENTRY_ASSOCIATION_NOT_FOUND.to_string(),
                refusal_status: 404,
                refusal_type: "ResourceNotFoundException",
                refusal_message: no_active_association.clone(),
            },
            Unretrievable {
                case: "this account's arn for an association nothing is held under",
                label: format!(
                    "arn:aws:wisdom:{REGION}:{}:association/{assistant_id}/{}",
                    engine::EMULATOR_ACCOUNT_ID, ABSENT_UUIDS[1]
                ),
                code: CODE_RESOURCE_NOT_FOUND,
                entry_message: ENTRY_ASSOCIATION_NOT_FOUND.to_string(),
                refusal_status: 404,
                refusal_type: "ResourceNotFoundException",
                refusal_message: no_active_association.clone(),
            },
            Unretrievable {
                case: "an association this assistant held and no longer does",
                label: removed.clone(),
                code: CODE_RESOURCE_NOT_FOUND,
                entry_message: ENTRY_ASSOCIATION_NOT_FOUND.to_string(),
                refusal_status: 404,
                refusal_type: "ResourceNotFoundException",
                refusal_message: no_active_association,
            },
            Unretrievable {
                case: "an association whose knowledge base this account no longer holds",
                label: orphaned,
                code: CODE_RESOURCE_NOT_FOUND,
                entry_message: ENTRY_KNOWLEDGE_BASE_UNAVAILABLE.to_string(),
                refusal_status: 404,
                refusal_type: "ResourceNotFoundException",
                refusal_message: REFUSAL_KNOWLEDGE_BASE_MISSING.to_string(),
            },
            Unretrievable {
                case: "an association whose knowledge base has no ingestion of its documents",
                label: unindexed,
                code: CODE_RESOURCE_NOT_FOUND,
                entry_message: ENTRY_KNOWLEDGE_BASE_UNAVAILABLE.to_string(),
                refusal_status: 404,
                refusal_type: "ResourceNotFoundException",
                refusal_message: REFUSAL_KNOWLEDGE_BASE_NOT_ACTIVE.to_string(),
            },
            Unretrievable {
                case: "an association naming data outside this service",
                label: bedrock,
                code: CODE_DEPENDENCY_FAILED,
                entry_message: MESSAGE_DEPENDENCY_FAILED.to_string(),
                refusal_status: 424,
                refusal_type: "DependencyFailedException",
                refusal_message: MESSAGE_DEPENDENCY_FAILED.to_string(),
            },
        ];

        Self {
            assistant_id,
            readable,
            rows,
            deleted_association: removed,
            deleted_knowledge_base: orphaned_knowledge_base,
        }
    }
}

/// RULE: the per-association entry of a retrieval that still succeeded describes the class of
/// that one source's failure, in its own fixed sentence, for every class of source a retrieval
/// cannot read.
#[tokio::test]
async fn a_per_association_entry_carries_the_batch_sentence_of_its_class() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    for row in &fixture.rows {
        let case = row.case;
        let reply = emulator
            .retrieve(
                &fixture.assistant_id,
                &[fixture.readable.as_str(), row.label.as_str()],
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected the retrieval to still succeed with HTTP 200, got {} with \
             {}",
            reply.status, reply.body
        );
        let errors = reply.errors();
        assert_eq!(
            errors,
            vec![(
                row.label.clone(),
                row.code.to_string(),
                row.entry_message.clone()
            )],
            "case {case:?}: expected one entry keyed by the identifier the request named, \
             carrying the batch sentence of its class, got {errors:?}"
        );
        // The batch sentence is the entry's OWN wording: never the sentence a direct read of
        // the same missing resource is refused with.
        for direct in [
            DIRECT_READ_ASSOCIATION_NOT_FOUND,
            DIRECT_READ_KNOWLEDGE_BASE_NOT_FOUND,
        ] {
            assert_ne!(
                row.entry_message, direct,
                "case {case:?}: expected the entry's own sentence, got the direct read's \
                 {direct:?}"
            );
        }
    }
}

/// RULE: a request naming a SINGLE source it cannot read is refused with the modelled
/// exception of that failure's class, worded by what the whole CALL could not do — which is
/// not the batch sentence, except for the one class whose sentence is about the request rather
/// than a resource.
#[tokio::test]
async fn a_single_source_refusal_carries_the_refusal_sentence_of_its_class() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    for row in &fixture.rows {
        let case = row.case;
        let reply = emulator
            .retrieve(&fixture.assistant_id, &[row.label.as_str()])
            .await;
        assert_eq!(
            (reply.status, reply.error_type.as_str()),
            (row.refusal_status, row.refusal_type),
            "case {case:?}: expected HTTP {} {}, got {} {:?} ({})",
            row.refusal_status,
            row.refusal_type,
            reply.status,
            reply.error_type,
            reply.body
        );
        assert_eq!(
            reply.string("/message"),
            row.refusal_message,
            "case {case:?}: expected the refusal's own sentence, got {}",
            reply.body
        );
        for direct in [
            DIRECT_READ_ASSOCIATION_NOT_FOUND,
            DIRECT_READ_KNOWLEDGE_BASE_NOT_FOUND,
        ] {
            assert_ne!(
                row.refusal_message, direct,
                "case {case:?}: expected the refusal's own sentence, got the direct read's \
                 {direct:?}"
            );
        }
    }
}

/// RULE: the entry and the refusal of the same failure are worded by their context, so a
/// class whose sentences are about a RESOURCE reads differently in the two places, while the
/// class whose sentence is about the request itself reads alike in both. Both sides are read
/// LIVE off the wire, from two retrievals naming the same source.
#[tokio::test]
async fn the_entry_and_the_refusal_of_one_failure_are_worded_by_context() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    for row in &fixture.rows {
        let case = row.case;
        let batch = emulator
            .retrieve(
                &fixture.assistant_id,
                &[fixture.readable.as_str(), row.label.as_str()],
            )
            .await;
        let entry = batch
            .errors()
            .into_iter()
            .find(|(association_id, _, _)| *association_id == row.label)
            .map(|(_, _, message)| message)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected an entry keyed by the requested identifier, got {}",
                    batch.body
                )
            });
        let alone = emulator
            .retrieve(&fixture.assistant_id, &[row.label.as_str()])
            .await;
        let refusal = alone.string("/message");

        // The one class whose sentence is the model's own for `DependencyFailedException` is
        // about the REQUEST rather than a resource of this account, so the two contexts have
        // the same thing to say; every other class does not.
        let about_the_request = entry == MESSAGE_DEPENDENCY_FAILED;
        assert_eq!(
            entry == refusal,
            about_the_request,
            "case {case:?}: expected the batch entry and the refusal to be worded by their \
             context, got {entry:?} and {refusal:?}"
        );
        assert!(
            !entry.is_empty() && !refusal.is_empty(),
            "case {case:?}: expected both contexts to be worded at all, got {entry:?} and \
             {refusal:?}"
        );
    }
}

/// RULE: a direct read of a resource keeps the sentence its own family is refused with — the
/// per-association wording of a retrieval belongs to the retrieval alone.
#[tokio::test]
async fn a_direct_read_of_the_missing_resource_keeps_its_own_sentence() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    for (case, uri, expected) in [
        (
            "the deleted association, read directly",
            format!(
                "/assistants/{}/associations/{}",
                fixture.assistant_id, fixture.deleted_association
            ),
            DIRECT_READ_ASSOCIATION_NOT_FOUND,
        ),
        (
            "the deleted knowledge base, read directly",
            format!("/knowledgeBases/{}", fixture.deleted_knowledge_base),
            DIRECT_READ_KNOWLEDGE_BASE_NOT_FOUND,
        ),
    ] {
        let reply = emulator.send("GET", &uri, None).await;
        assert_eq!(
            (reply.status, reply.error_type.as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected HTTP 404 ResourceNotFoundException, got {} {:?} ({})",
            reply.status,
            reply.error_type,
            reply.body
        );
        assert_eq!(
            reply.string("/message"),
            expected,
            "case {case:?}: expected the family's own sentence, got {}",
            reply.body
        );
    }
}

/// RULE: a retrieval naming only sources it cannot read still succeeds, reporting one entry per
/// requested identifier — whatever how many the request named, up to the five the modelled
/// `AssistantAssociationIdList` allows — with no results at all.
#[tokio::test]
async fn every_unknown_source_is_one_entry_of_the_successful_answer() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    // The counts a request may name beside the one that is refused instead: the list is
    // `len 1..5`, and a request naming a single unreadable source is the refusal the suite's
    // other test pins.
    for count in 2..=ABSENT_UUIDS.len() {
        let requested: Vec<&str> = ABSENT_UUIDS[..count].to_vec();
        let reply = emulator
            .retrieve(&fixture.assistant_id, &requested)
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"{count} unknown sources\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        let expected: Vec<(String, String, String)> = requested
            .iter()
            .map(|label| {
                (
                    (*label).to_string(),
                    CODE_RESOURCE_NOT_FOUND.to_string(),
                    ENTRY_ASSOCIATION_NOT_FOUND.to_string(),
                )
            })
            .collect();
        let errors = reply.errors();
        assert_eq!(
            errors, expected,
            "case \"{count} unknown sources\": expected one entry per requested identifier, in \
             the order the request named them, got {errors:?}"
        );
        assert_eq!(
            reply.result_count(),
            0,
            "case \"{count} unknown sources\": expected no results, got {}",
            reply.body
        );
    }
}
