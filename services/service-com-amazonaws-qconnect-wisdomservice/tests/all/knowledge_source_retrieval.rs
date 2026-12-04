// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `Retrieve`, driven over HTTP through the same router the production
//! emulator mounts.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one request:
//!
//! * a retrieval answers out of the STORED contents of the knowledge bases the named
//!   assistant associations hold: one result per content that carries a term of
//!   `retrievalQuery`, keyed by the association that served it, carrying the window of that
//!   content's own text the query was found in, the source the content is reached at (its
//!   link-out URI when it has one, its id otherwise) and the origin of the knowledge base it
//!   came from — ranked by how much of the query the content carries;
//! * `numberOfResults` bounds how many of those ranked documents are reported, and a
//!   `filter` narrows them by the metadata the contents carry, under every comparator the
//!   modelled `RetrievalFilterConfiguration` declares;
//! * a named association that cannot be retrieved from — one the assistant does not hold
//!   (however the request spelled it), one whose knowledge base this account no longer
//!   holds, one whose knowledge base has no ingestion of its documents for a retrieval to
//!   read, or one naming data outside this service — is reported per association in
//!   `errors`, keyed by the id the request named and carrying the `RetrieveErrorCode` of its
//!   class, while the overall call still succeeds with the results of the associations that
//!   were queried; and a request naming a SINGLE such association is refused with the
//!   modelled exception of that same class;
//! * the assistant the route addresses is resolved first: a label this account holds none
//!   under is the modelled `ResourceNotFoundException` (HTTP 404);
//! * a retrieval writes nothing a later caller can see.
//!
//! Everything goes over the wire, so a response that is not computed from persisted state
//! cannot pass.
//!
//! The harness this suite builds its state with — the emulator, the fixture of assistants,
//! knowledge bases, contents and associations, and the reply reader — is `pub(crate)` so the
//! sibling suites of this crate's one test target retrieve out of the SAME fixture instead of
//! standing up a second copy of it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_qconnect_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite is signed for; the handlers read it out of the
/// SigV4 credential scope to build ARNs.
pub(crate) const REGION: &str = "us-west-2";

/// The endpoint host those requests address.
const ENDPOINT_HOST: &str = "wisdom.us-west-2.amazonaws.com";

/// A UUID no create ever mints, for the not-found assertions. The all-zero id is NOT one: it
/// names the system-managed session every assistant is provisioned with.
pub(crate) const ABSENT_UUID: &str = "ffffffff-ffff-ffff-ffff-ffffffffffff";

/// A second one, so a table can name more than one absent association at a time.
pub(crate) const OTHER_ABSENT_UUID: &str = "eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee";

/// The two `AssociationType` values the model declares
/// (`smithy_query(query="shape",shape="AssociationType")`).
const TYPE_KNOWLEDGE_BASE: &str = "KNOWLEDGE_BASE";
const TYPE_EXTERNAL_BEDROCK: &str = "EXTERNAL_BEDROCK_KNOWLEDGE_BASE";

/// A Bedrock knowledge-base ARN and an IAM role ARN inside the modelled patterns of
/// `ExternalBedrockKnowledgeBaseConfig` — resources of OTHER services, which this emulator
/// does not hold.
const BEDROCK_ARN: &str = "arn:aws:bedrock:us-west-2:123456789012:knowledge-base/KB0123ABCD";
const ACCESS_ROLE_ARN: &str = "arn:aws:iam::123456789012:role/QConnectBedrockAccess";

/// The `RetrieveErrorCode` values a per-association failure carries
/// (`smithy_query(query="shape",shape="RetrieveErrorCode")`), written out here rather than
/// imported from the implementation so the assertions pin the modelled values.
pub(crate) const CODE_RESOURCE_NOT_FOUND: &str = "RESOURCE_NOT_FOUND";
const CODE_DEPENDENCY_FAILED: &str = "DEPENDENCY_FAILED";

/// The one `ReferenceType` a content of a knowledge base of this service is retrieved under
/// (`smithy_query(query="shape",shape="ReferenceType")`).
const REFERENCE_TYPE_KNOWLEDGE_BASE: &str = "KNOWLEDGE_BASE";

/// The fixed sentences each failure in this suite is worded with, written out here rather
/// than imported from the implementation so the assertions pin the wording a client reads.
/// Each is FIXED text for its class and context, with no part taken from the request: the
/// per-association ENTRY of a multi-source request and the REFUSAL of a request that named
/// that source alone are worded differently, and neither is worded as the direct read of the
/// same missing resource.
const MESSAGE_ASSISTANT_NOT_FOUND: &str = "Assistant does not exist.";
pub(crate) const MESSAGE_ENTRY_ASSOCIATION_NOT_FOUND: &str =
    "Could not find the specified association.";
const MESSAGE_ENTRY_KNOWLEDGE_BASE_UNAVAILABLE: &str =
    "Associated knowledge base does not exist or is not active.";
const MESSAGE_REFUSAL_NO_ACTIVE_ASSOCIATION: &str =
    "Could not find Active Association of type KNOWLEDGE_BASE";
const MESSAGE_REFUSAL_KNOWLEDGE_BASE_NOT_ACTIVE: &str = "Associated knowledge base is not active.";
const MESSAGE_REFUSAL_KNOWLEDGE_BASE_MISSING: &str = "Associated knowledge base does not exist.";
const MESSAGE_DEPENDENCY_FAILED: &str =
    "The request failed because it depends on another request that failed.";

/// How long a poll for a content's ingestion may run before the suite gives up. Generous on
/// purpose: the condition it waits for is the clock-owed move to `ACTIVE`, and nothing here
/// asserts how long that took.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long the poll waits between re-reads.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One wire answer, reduced to what a client branches on.
#[derive(Debug)]
pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) error_type: String,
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

    /// The list at `pointer`, or an empty one when the answer carries none.
    fn array(&self, pointer: &str) -> Vec<Value> {
        self.body
            .pointer(pointer)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    /// Whether the answer carries a member at all at `pointer`.
    fn has(&self, pointer: &str) -> bool {
        self.body
            .pointer(pointer)
            .is_some_and(|value| !value.is_null())
    }

    /// The `(associationId, sourceId, referenceType, contentText)` of every result, in the
    /// order they were reported.
    pub(crate) fn results(&self) -> Vec<(String, String, String, String)> {
        self.array("/results")
            .iter()
            .map(|result| {
                let member = |name: &str| {
                    result
                        .pointer(&format!("/{name}"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                };
                (
                    member("associationId"),
                    member("sourceId"),
                    member("referenceType"),
                    member("contentText"),
                )
            })
            .collect()
    }

    /// The `(associationId, code, message)` of every `errors` entry, in the order they were
    /// reported.
    pub(crate) fn errors(&self) -> Vec<(String, String, String)> {
        self.array("/errors")
            .iter()
            .map(|entry| {
                let member = |name: &str| {
                    entry
                        .pointer(&format!("/{name}"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                };
                (
                    member("associationId"),
                    member("code"),
                    member("message"),
                )
            })
            .collect()
    }
}

/// An emulator with just this service mounted on a fresh engine, driven in-process through
/// the production router.
pub(crate) struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    pub(crate) fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signatures are not what this suite is about; the router still routes by the SigV4
        // credential scope below, which is also where an ARN's region comes from.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    pub(crate) async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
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
        self.dispatch(request).await
    }

    /// Follow a URL this service handed out exactly as a client does: `method` against the
    /// absolute URL, with NO credential of any kind.
    async fn follow(&self, method: &str, url: &str, content_type: &str, body: &[u8]) -> Reply {
        let request = http::Request::builder()
            .method(method)
            .uri(url)
            .header("content-type", content_type)
            .body(Bytes::copy_from_slice(body))
            .expect("build request");
        self.dispatch(request).await
    }

    async fn dispatch(&self, request: http::Request<Bytes>) -> Reply {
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

    /// One `CUSTOM` knowledge base — the one type whose contents can be uploaded through this
    /// API ("You can only upload content to a knowledge base of type CUSTOM") — created with
    /// an ingestion of its documents, or without one when `ingested` is false.
    async fn knowledge_base(&self, name: &str, ingested: bool) -> String {
        let mut body = json!({ "name": name, "knowledgeBaseType": "CUSTOM" });
        if ingested {
            body["vectorIngestionConfiguration"] = ingestion();
        }
        let reply = self.send("POST", "/knowledgeBases", Some(body)).await;
        assert_eq!(
            reply.status, 200,
            "case \"knowledge base {name}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        reply.string("/knowledgeBase/knowledgeBaseId")
    }

    /// One content of `knowledge_base_id`, written through the upload URL the service hands
    /// out, so the asset the retrieval reads is bytes this store holds.
    async fn content(&self, knowledge_base_id: &str, document: &Document) -> String {
        let started = self
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base_id}/upload"),
                Some(json!({ "contentType": "text/plain" })),
            )
            .await;
        assert_eq!(
            started.status, 200,
            "case \"upload for {}\": expected HTTP 200, got {} with {}",
            document.name, started.status, started.body
        );
        let written = self
            .follow(
                "PUT",
                &started.string("/url"),
                "text/plain",
                document.asset.as_bytes(),
            )
            .await;
        assert_eq!(
            written.status, 200,
            "case \"asset of {}\": expected HTTP 200, got {} with {}",
            document.name, written.status, written.body
        );

        let mut body = json!({
            "name": document.name,
            "title": document.title,
            "uploadId": started.string("/uploadId"),
            "metadata": document.metadata(),
        });
        if let Some(link_out_uri) = document.link_out_uri {
            body["overrideLinkOutUri"] = json!(link_out_uri);
        }
        let created = self
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base_id}/contents"),
                Some(body),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case \"content {}\": expected HTTP 200, got {} with {}",
            document.name, created.status, created.body
        );
        created.string("/content/contentId")
    }

    /// One assistant association, answered as `(id, arn)`.
    async fn association(&self, assistant_id: &str, association: Value) -> (String, String) {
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
        (
            reply.string("/assistantAssociation/assistantAssociationId"),
            reply.string("/assistantAssociation/assistantAssociationArn"),
        )
    }

    /// `Retrieve` against one assistant label, with the given association ids, query and
    /// optional `filter`/`numberOfResults`.
    pub(crate) async fn retrieve(&self, assistant_label: &str, request: Retrieval<'_>) -> Reply {
        let mut configuration = json!({
            "knowledgeSource": { "assistantAssociationIds": request.associations },
        });
        if let Some(filter) = request.filter {
            configuration["filter"] = filter;
        }
        if let Some(number_of_results) = request.number_of_results {
            configuration["numberOfResults"] = json!(number_of_results);
        }
        self.send(
            "POST",
            &format!("/assistants/{}/retrieve", encode(assistant_label)),
            Some(json!({
                "retrievalQuery": request.query,
                "retrievalConfiguration": configuration,
            })),
        )
        .await
    }
}

/// One `Retrieve` request, as this suite's tables state it.
pub(crate) struct Retrieval<'request> {
    associations: Vec<String>,
    query: &'request str,
    filter: Option<Value>,
    number_of_results: Option<i64>,
}

impl<'request> Retrieval<'request> {
    /// A retrieval of `query` out of `associations`, with neither member the configuration
    /// leaves optional.
    pub(crate) fn new(associations: &[&str], query: &'request str) -> Self {
        Self {
            associations: associations.iter().map(|id| (*id).to_string()).collect(),
            query,
            filter: None,
            number_of_results: None,
        }
    }

    fn filtered(mut self, filter: Value) -> Self {
        self.filter = Some(filter);
        self
    }

    pub(crate) fn limited(mut self, number_of_results: i64) -> Self {
        self.number_of_results = Some(number_of_results);
        self
    }
}

/// A `UuidOrArn` label as it travels in a URL: an ARN's slashes are percent-encoded, or they
/// would be path separators naming another route.
fn encode(label: &str) -> String {
    label.replace('/', "%2F")
}

/// The ingestion a knowledge base's documents are taken in by, which is what gives a
/// retrieval the excerpts it answers with: one chunking strategy of the modelled catalog
/// (`smithy_query(query="shape",shape="ChunkingConfiguration")`), with the two members
/// fixed-size chunking requires at their published bounds.
fn ingestion() -> Value {
    json!({
        "chunkingConfiguration": {
            "chunkingStrategy": "FIXED_SIZE",
            "fixedSizeChunkingConfiguration": { "maxTokens": 300, "overlapPercentage": 20 },
        }
    })
}

/// This account, as the emulator mints it into every ARN it hands out.
pub(crate) fn account() -> &'static str {
    engine::EMULATOR_ACCOUNT_ID
}

/// One content the fixture stores: how it is named, its title, the asset bytes it is created
/// from, the metadata a `filter` selects on, and the link-out URI a result reports as its
/// source when the content carries one.
pub(crate) struct Document {
    pub(crate) key: &'static str,
    name: &'static str,
    title: &'static str,
    pub(crate) asset: &'static str,
    locale: &'static str,
    revision: &'static str,
    channel: Option<&'static str>,
    link_out_uri: Option<&'static str>,
}

impl Document {
    fn metadata(&self) -> Value {
        let mut metadata = json!({ "locale": self.locale, "revision": self.revision });
        if let Some(channel) = self.channel {
            metadata["channel"] = json!(channel);
        }
        metadata
    }
}

/// The contents every retrieval in this suite reads out of. Their text, metadata and sources
/// differ along what the rules generalise over: which field carries a term (asset or title),
/// how many of a query's terms a document carries, whether a content names a link-out URI,
/// and which knowledge base holds it.
pub(crate) const DOCUMENTS: [Document; 3] = [
    Document {
        key: "refund-policy",
        name: "refund-policy",
        title: "Refund policy",
        asset: "Refunds are issued to the customer within seven days of dispatch.",
        locale: "en-GB",
        revision: "7",
        channel: Some("voice"),
        link_out_uri: Some("https://example.test/articles/refund-policy"),
    },
    Document {
        key: "escalation-runbook",
        name: "escalation-runbook",
        title: "Escalation runbook",
        asset: "Escalate to the duty manager after two failed customer callbacks.",
        locale: "en-US",
        revision: "12",
        channel: None,
        link_out_uri: None,
    },
    Document {
        key: "billing-faq",
        name: "billing-faq",
        title: "Billing FAQ",
        asset: "A customer refund appears on the next statement.",
        locale: "en-GB",
        revision: "3",
        channel: None,
        link_out_uri: None,
    },
];

/// Which knowledge base of the fixture holds each document: the first two go in the support
/// knowledge base, the third in the billing one, so a request can name one source or both.
const BILLING_DOCUMENT: &str = "billing-faq";

/// One assistant, two knowledge bases holding the documents above, and the associations that
/// name them — the state every test in this suite retrieves out of.
pub(crate) struct Fixture {
    pub(crate) assistant_id: String,
    /// The association naming the support knowledge base, and the one naming the billing
    /// knowledge base.
    pub(crate) support: String,
    pub(crate) billing: String,
    /// The ARN of the support association, for the rows that name an association by ARN.
    support_arn: String,
    /// The association naming a Bedrock knowledge base — data outside this service.
    bedrock: String,
    /// The association whose knowledge base is deleted after the association is made, with
    /// that knowledge base's id.
    orphaned: String,
    orphaned_knowledge_base: String,
    /// The association whose knowledge base was created with no ingestion of its documents,
    /// with that knowledge base's id.
    unindexed: String,
    unindexed_knowledge_base: String,
    /// The id of each document, by key.
    contents: BTreeMap<&'static str, String>,
    /// The knowledge base each document lives in, by key.
    knowledge_bases: BTreeMap<&'static str, String>,
}

impl Fixture {
    /// Create the whole fixture and wait until every content it holds is retrievable.
    pub(crate) async fn new(emulator: &Emulator) -> Self {
        let assistant_id = emulator.assistant("retrieval-assistant").await;
        let support_knowledge_base = emulator.knowledge_base("retrieval-support", true).await;
        let billing_knowledge_base = emulator.knowledge_base("retrieval-billing", true).await;
        let orphaned_knowledge_base = emulator.knowledge_base("retrieval-orphaned", true).await;
        let unindexed_knowledge_base = emulator.knowledge_base("retrieval-unindexed", false).await;

        let mut contents = BTreeMap::new();
        let mut knowledge_bases = BTreeMap::new();
        for document in &DOCUMENTS {
            let knowledge_base = if document.key == BILLING_DOCUMENT {
                &billing_knowledge_base
            } else {
                &support_knowledge_base
            };
            contents.insert(
                document.key,
                emulator.content(knowledge_base, document).await,
            );
            knowledge_bases.insert(document.key, knowledge_base.clone());
        }

        let (support, support_arn) = emulator
            .association(
                &assistant_id,
                json!({
                    "associationType": TYPE_KNOWLEDGE_BASE,
                    "association": { "knowledgeBaseId": support_knowledge_base },
                }),
            )
            .await;
        let (billing, _) = emulator
            .association(
                &assistant_id,
                json!({
                    "associationType": TYPE_KNOWLEDGE_BASE,
                    "association": { "knowledgeBaseId": billing_knowledge_base },
                }),
            )
            .await;
        let (bedrock, _) = emulator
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
        let (orphaned, _) = emulator
            .association(
                &assistant_id,
                json!({
                    "associationType": TYPE_KNOWLEDGE_BASE,
                    "association": { "knowledgeBaseId": orphaned_knowledge_base },
                }),
            )
            .await;
        // The same document the support knowledge base holds, stored in the knowledge base
        // that has no ingestion of its documents: what makes that source unretrievable is the
        // missing ingestion, not an empty collection.
        emulator
            .content(&unindexed_knowledge_base, &DOCUMENTS[0])
            .await;
        let (unindexed, _) = emulator
            .association(
                &assistant_id,
                json!({
                    "associationType": TYPE_KNOWLEDGE_BASE,
                    "association": { "knowledgeBaseId": unindexed_knowledge_base },
                }),
            )
            .await;
        let deleted = emulator
            .send(
                "DELETE",
                &format!("/knowledgeBases/{orphaned_knowledge_base}"),
                None,
            )
            .await;
        assert_eq!(
            deleted.status, 204,
            "case \"delete the orphaned knowledge base\": expected HTTP 204, got {} with {}",
            deleted.status, deleted.body
        );

        let fixture = Self {
            assistant_id,
            support,
            billing,
            support_arn,
            bedrock,
            orphaned,
            orphaned_knowledge_base,
            unindexed,
            unindexed_knowledge_base,
            contents,
            knowledge_bases,
        };
        fixture.await_ingestion(emulator).await;
        fixture
    }

    /// Every association of the fixture whose knowledge base serves retrieval.
    fn sources(&self) -> Vec<&str> {
        vec![self.support.as_str(), self.billing.as_str()]
    }

    /// The content id of one document of the fixture.
    fn content(&self, key: &str) -> String {
        self.contents
            .get(key)
            .cloned()
            .unwrap_or_else(|| panic!("the fixture holds a content for {key:?}"))
    }

    /// The association that serves one document of the fixture.
    fn association_of(&self, key: &str) -> String {
        if key == BILLING_DOCUMENT {
            self.billing.clone()
        } else {
            self.support.clone()
        }
    }

    /// What a result for one document must report: the association that served it, its
    /// source, the origin of its knowledge base and the text the query was found in.
    pub(crate) fn expected(&self, key: &str, text: &str) -> (String, String, String, String) {
        let document = DOCUMENTS
            .iter()
            .find(|document| document.key == key)
            .unwrap_or_else(|| panic!("the table holds a document for {key:?}"));
        (
            self.association_of(key),
            document
                .link_out_uri
                .map_or_else(|| self.content(key), str::to_string),
            REFERENCE_TYPE_KNOWLEDGE_BASE.to_string(),
            text.to_string(),
        )
    }

    /// Poll until every content the fixture created is retrievable.
    ///
    /// A create reports a content `CREATE_IN_PROGRESS` and the clock owes its ingestion, so
    /// this waits for the CONDITION — every document retrievable by the term they all carry
    /// — rather than for a span.
    async fn await_ingestion(&self, emulator: &Emulator) {
        let deadline = Instant::now() + POLL_DEADLINE;
        loop {
            let reply = emulator
                .retrieve(
                    &self.assistant_id,
                    Retrieval::new(&self.sources(), "customer").limited(10),
                )
                .await;
            assert_eq!(
                reply.status, 200,
                "case \"poll for ingestion\": expected HTTP 200, got {} with {}",
                reply.status, reply.body
            );
            if reply.results().len() == DOCUMENTS.len() {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case \"poll for ingestion\": expected every content to become retrievable, \
                 got {:?}",
                reply.results()
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// The results of a reply as a SET, for the rows whose documents score alike and are
/// therefore reported in an order the test does not fix.
pub(crate) fn as_set(
    results: &[(String, String, String, String)],
) -> Vec<(String, String, String, String)> {
    let mut sorted = results.to_vec();
    sorted.sort();
    sorted
}

/// RULE: a retrieval reports the stored contents of the knowledge bases the named
/// associations hold that carry a term of the query, each keyed by the association that
/// served it and carrying that content's own text, source and origin.
#[tokio::test]
async fn a_retrieval_reports_the_matching_text_of_the_named_sources() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    /// One row: the case, the associations the request names, the query, and the documents
    /// the answer must carry with the text each one reports.
    struct Row<'row> {
        case: &'row str,
        associations: Vec<&'row str>,
        query: &'row str,
        expected: Vec<(&'row str, &'row str)>,
    }

    let support = fixture.support.clone();
    let billing = fixture.billing.clone();
    let rows = vec![
        Row {
            case: "a term the asset of one content of each source carries",
            associations: vec![&support, &billing],
            query: "refund",
            expected: vec![
                ("refund-policy", DOCUMENTS[0].asset),
                ("billing-faq", DOCUMENTS[2].asset),
            ],
        },
        Row {
            case: "the same term, with only one source named",
            associations: vec![&billing],
            query: "refund",
            expected: vec![("billing-faq", DOCUMENTS[2].asset)],
        },
        Row {
            case: "a query whose letter case differs from the stored text",
            associations: vec![&support, &billing],
            query: "REFUND",
            expected: vec![
                ("refund-policy", DOCUMENTS[0].asset),
                ("billing-faq", DOCUMENTS[2].asset),
            ],
        },
        Row {
            case: "a query of two terms one content carries both of",
            associations: vec![&support, &billing],
            query: "duty manager",
            expected: vec![("escalation-runbook", DOCUMENTS[1].asset)],
        },
        Row {
            case: "a term only a content's TITLE carries, so the title is the text reported",
            associations: vec![&support],
            query: "escalation",
            expected: vec![("escalation-runbook", DOCUMENTS[1].title)],
        },
        Row {
            case: "a term the request's own punctuation separates",
            associations: vec![&support],
            query: "refunds, issued!",
            expected: vec![("refund-policy", DOCUMENTS[0].asset)],
        },
        Row {
            case: "a term no stored content carries",
            associations: vec![&support, &billing],
            query: "chargeback",
            expected: vec![],
        },
        Row {
            case: "a query naming no term at all",
            associations: vec![&support, &billing],
            query: ".,;",
            expected: vec![],
        },
    ];

    for row in rows {
        let case = row.case;
        let reply = emulator
            .retrieve(
                &fixture.assistant_id,
                Retrieval::new(&row.associations, row.query).limited(10),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        let expected: Vec<(String, String, String, String)> = row
            .expected
            .iter()
            .map(|(key, text)| fixture.expected(key, text))
            .collect();
        let actual = reply.results();
        assert_eq!(
            as_set(&actual),
            as_set(&expected),
            "case {case:?}: expected the results {expected:?}, got {actual:?}"
        );
        assert!(
            reply.has("/errors") && reply.errors().is_empty(),
            "case {case:?}: expected an empty errors list, got {}",
            reply.body
        );
    }
}

/// RULE: the results are ranked by how much of the query a content carries, and
/// `numberOfResults` bounds how many of them are reported.
#[tokio::test]
async fn the_ranked_results_are_bounded_by_the_number_the_request_asks_for() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    // Every document carries "customer"; only two carry "refund" as well, and only one of
    // those carries "dispatch" — so this query orders the three documents strictly.
    let query = "customer refund dispatch";
    let ranked = ["refund-policy", "billing-faq", "escalation-runbook"];

    // The rows differ along the count asked for: none at all, one, every match, fewer than
    // match, and far more than match. A count below the minimum the member publishes is
    // refused rather than answered, which
    // `tests/all/retrieval_and_message_input_constraints.rs` states.
    let rows: Vec<(&str, Option<i64>, usize)> = vec![
        ("no numberOfResults at all", None, ranked.len()),
        ("one result", Some(1), 1),
        ("two results", Some(2), 2),
        ("as many results as match", Some(3), 3),
        ("far more results than match", Some(1_000), ranked.len()),
    ];

    for (case, number_of_results, expected_count) in rows {
        let mut request = Retrieval::new(&fixture.sources(), query);
        if let Some(number_of_results) = number_of_results {
            request = request.limited(number_of_results);
        }
        let reply = emulator.retrieve(&fixture.assistant_id, request).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        let actual = reply.results();
        let expected: Vec<String> = ranked
            .iter()
            .take(expected_count)
            .map(|key| fixture.content(key))
            .collect();
        let sources: Vec<String> = actual
            .iter()
            .map(|(_, source_id, _, _)| source_id.clone())
            .collect();
        // The first document names a link-out URI, so it is reported by that source rather
        // than by its id — the ranking is asserted on the source each result names.
        let expected_sources: Vec<String> = expected
            .iter()
            .zip(ranked.iter())
            .map(|(content_id, key)| {
                DOCUMENTS
                    .iter()
                    .find(|document| document.key == *key)
                    .and_then(|document| document.link_out_uri)
                    .map_or_else(|| content_id.clone(), str::to_string)
            })
            .collect();
        assert_eq!(
            sources, expected_sources,
            "case {case:?}: expected the {expected_count} best-matching documents in rank \
             order, got {actual:?}"
        );
    }
}

/// RULE: a `filter` narrows the retrieved documents to the ones whose stored metadata
/// satisfies it, under every comparator the modelled `RetrievalFilterConfiguration` declares
/// — and an attribute a content does not carry satisfies no comparison over it.
#[tokio::test]
async fn a_filter_selects_on_the_metadata_the_contents_carry() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    // One row per member of the filter union
    // (`smithy_query(query="shape",shape="RetrievalFilterConfiguration")`), plus a key no
    // content carries and both ways a nested filter combines its branches. The query is the
    // term every document carries, so each row's answer is the filter's work alone.
    let rows: Vec<(&str, Value, Vec<&str>)> = vec![
        (
            "equals on a text attribute",
            json!({ "equals": { "key": "locale", "value": "en-GB" } }),
            vec!["refund-policy", "billing-faq"],
        ),
        (
            "notEquals on a text attribute",
            json!({ "notEquals": { "key": "locale", "value": "en-GB" } }),
            vec!["escalation-runbook"],
        ),
        (
            "equals on a numeric value",
            json!({ "equals": { "key": "revision", "value": 7 } }),
            vec!["refund-policy"],
        ),
        (
            "greaterThan on a numeric value",
            json!({ "greaterThan": { "key": "revision", "value": 7 } }),
            vec!["escalation-runbook"],
        ),
        (
            "greaterThanOrEquals on a numeric value",
            json!({ "greaterThanOrEquals": { "key": "revision", "value": 7 } }),
            vec!["refund-policy", "escalation-runbook"],
        ),
        (
            "lessThan on a numeric value",
            json!({ "lessThan": { "key": "revision", "value": 7 } }),
            vec!["billing-faq"],
        ),
        (
            "lessThanOrEquals on a numeric value",
            json!({ "lessThanOrEquals": { "key": "revision", "value": 3 } }),
            vec!["billing-faq"],
        ),
        (
            "in a list of values",
            json!({ "in": { "key": "locale", "value": ["en-GB", "en-IE"] } }),
            vec!["refund-policy", "billing-faq"],
        ),
        (
            "notIn a list of values",
            json!({ "notIn": { "key": "locale", "value": ["en-GB", "en-IE"] } }),
            vec!["escalation-runbook"],
        ),
        (
            "startsWith a prefix every attribute has",
            json!({ "startsWith": { "key": "locale", "value": "en-" } }),
            vec!["refund-policy", "escalation-runbook", "billing-faq"],
        ),
        (
            "stringContains a fragment",
            json!({ "stringContains": { "key": "locale", "value": "GB" } }),
            vec!["refund-policy", "billing-faq"],
        ),
        (
            "listContains against an attribute that is one value, not a list",
            json!({ "listContains": { "key": "locale", "value": "en-GB" } }),
            vec![],
        ),
        (
            "equals on an attribute only one content carries",
            json!({ "equals": { "key": "channel", "value": "voice" } }),
            vec!["refund-policy"],
        ),
        (
            "equals on an attribute no content carries",
            json!({ "equals": { "key": "tier", "value": "gold" } }),
            vec![],
        ),
        (
            "andAll of two comparisons",
            json!({
                "andAll": [
                    { "equals": { "key": "locale", "value": "en-GB" } },
                    { "greaterThan": { "key": "revision", "value": 5 } },
                ]
            }),
            vec!["refund-policy"],
        ),
        (
            "orAll of two comparisons",
            json!({
                "orAll": [
                    { "equals": { "key": "revision", "value": 12 } },
                    { "equals": { "key": "channel", "value": "voice" } },
                ]
            }),
            vec!["refund-policy", "escalation-runbook"],
        ),
    ];

    for (case, filter, expected_keys) in rows {
        let reply = emulator
            .retrieve(
                &fixture.assistant_id,
                Retrieval::new(&fixture.sources(), "customer")
                    .limited(10)
                    .filtered(filter),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        let actual = reply.results();
        let mut sources: Vec<String> = actual
            .iter()
            .map(|(_, source_id, _, _)| source_id.clone())
            .collect();
        sources.sort();
        let mut expected: Vec<String> = expected_keys
            .iter()
            .map(|key| {
                DOCUMENTS
                    .iter()
                    .find(|document| document.key == *key)
                    .and_then(|document| document.link_out_uri)
                    .map_or_else(|| fixture.content(key), str::to_string)
            })
            .collect();
        expected.sort();
        assert_eq!(
            sources, expected,
            "case {case:?}: expected the documents {expected_keys:?}, got {actual:?}"
        );
    }
}

/// One source a retrieval cannot read: how the request names it, the code and the message its
/// per-association entry carries, and the status, error code, message and refusal members a
/// request naming it ALONE must answer with. The entry is keyed by `label` itself — the
/// identifier the request named — so no row states that twice; the two messages are stated
/// separately because this endpoint words an entry and a refusal differently.
struct Unreadable {
    case: &'static str,
    label: String,
    code: &'static str,
    entry_message: &'static str,
    status: u16,
    error_type: &'static str,
    refusal_message: &'static str,
    resource_name: Option<String>,
}

/// Every form of unreadable source the fixture can state: an association nothing is held
/// under (as an id, as this account's ARN, as another account's ARN, and as an association of
/// another assistant), an association whose knowledge base is gone, one whose knowledge base
/// has no ingestion of its documents, and one naming data outside this service.
async fn unreadable_sources(emulator: &Emulator, fixture: &Fixture) -> Vec<Unreadable> {
    // A live association of ANOTHER assistant: an id this account holds, under a parent the
    // route does not name.
    let other_assistant = emulator.assistant("retrieval-other-assistant").await;
    let other_knowledge_base = emulator.knowledge_base("retrieval-other-kb", true).await;
    let (other_association, _) = emulator
        .association(
            &other_assistant,
            json!({
                "associationType": TYPE_KNOWLEDGE_BASE,
                "association": { "knowledgeBaseId": other_knowledge_base },
            }),
        )
        .await;

    vec![
        Unreadable {
            case: "an association id nothing is held under",
            label: ABSENT_UUID.to_string(),
            code: CODE_RESOURCE_NOT_FOUND,
            entry_message: MESSAGE_ENTRY_ASSOCIATION_NOT_FOUND,
            refusal_message: MESSAGE_REFUSAL_NO_ACTIVE_ASSOCIATION,
            status: 404,
            error_type: "ResourceNotFoundException",
            resource_name: Some(ABSENT_UUID.to_string()),
        },
        Unreadable {
            case: "this account's arn for an association nothing is held under",
            label: format!(
                "arn:aws:wisdom:{REGION}:{}:association/{}/{ABSENT_UUID}",
                account(),
                fixture.assistant_id
            ),
            code: CODE_RESOURCE_NOT_FOUND,
            entry_message: MESSAGE_ENTRY_ASSOCIATION_NOT_FOUND,
            refusal_message: MESSAGE_REFUSAL_NO_ACTIVE_ASSOCIATION,
            status: 404,
            error_type: "ResourceNotFoundException",
            resource_name: Some(format!(
                "arn:aws:wisdom:{REGION}:{}:association/{}/{ABSENT_UUID}",
                account(),
                fixture.assistant_id
            )),
        },
        Unreadable {
            case: "another account's arn for a live association",
            label: format!(
                "arn:aws:wisdom:{REGION}:123456789012:association/{}/{}",
                fixture.assistant_id, fixture.support
            ),
            code: CODE_RESOURCE_NOT_FOUND,
            entry_message: MESSAGE_ENTRY_ASSOCIATION_NOT_FOUND,
            refusal_message: MESSAGE_REFUSAL_NO_ACTIVE_ASSOCIATION,
            status: 404,
            error_type: "ResourceNotFoundException",
            resource_name: Some(format!(
                "arn:aws:wisdom:{REGION}:123456789012:association/{}/{}",
                fixture.assistant_id, fixture.support
            )),
        },
        Unreadable {
            case: "a live association of another assistant",
            label: other_association,
            code: CODE_RESOURCE_NOT_FOUND,
            entry_message: MESSAGE_ENTRY_ASSOCIATION_NOT_FOUND,
            refusal_message: MESSAGE_REFUSAL_NO_ACTIVE_ASSOCIATION,
            status: 404,
            error_type: "ResourceNotFoundException",
            resource_name: None,
        },
        Unreadable {
            case: "an association whose knowledge base this account no longer holds",
            label: fixture.orphaned.clone(),
            code: CODE_RESOURCE_NOT_FOUND,
            entry_message: MESSAGE_ENTRY_KNOWLEDGE_BASE_UNAVAILABLE,
            refusal_message: MESSAGE_REFUSAL_KNOWLEDGE_BASE_MISSING,
            status: 404,
            error_type: "ResourceNotFoundException",
            resource_name: Some(fixture.orphaned_knowledge_base.clone()),
        },
        Unreadable {
            case: "an association whose knowledge base has no ingestion of its documents",
            label: fixture.unindexed.clone(),
            code: CODE_RESOURCE_NOT_FOUND,
            entry_message: MESSAGE_ENTRY_KNOWLEDGE_BASE_UNAVAILABLE,
            refusal_message: MESSAGE_REFUSAL_KNOWLEDGE_BASE_NOT_ACTIVE,
            status: 404,
            error_type: "ResourceNotFoundException",
            resource_name: Some(fixture.unindexed_knowledge_base.clone()),
        },
        Unreadable {
            case: "an association naming data outside this service",
            label: fixture.bedrock.clone(),
            code: CODE_DEPENDENCY_FAILED,
            entry_message: MESSAGE_DEPENDENCY_FAILED,
            refusal_message: MESSAGE_DEPENDENCY_FAILED,
            status: 424,
            error_type: "DependencyFailedException",
            resource_name: None,
        },
    ]
}

/// RULE: a request that spans more than one association still succeeds and reports each
/// association it could not read as one entry of `errors`, keyed by the id the request named,
/// while the associations it could read contribute their results.
#[tokio::test]
async fn a_failed_source_of_a_multi_source_request_is_reported_in_errors() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    for row in unreadable_sources(&emulator, &fixture).await {
        let case = row.case;
        let reply = emulator
            .retrieve(
                &fixture.assistant_id,
                Retrieval::new(&[&fixture.support, &row.label], "refund").limited(10),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        let errors = reply.errors();
        assert_eq!(
            errors,
            vec![(
                row.label.clone(),
                row.code.to_string(),
                row.entry_message.to_string()
            )],
            "case {case:?}: expected one errors entry keyed by the identifier the request \
             named, got {errors:?}"
        );
        let results = reply.results();
        assert_eq!(
            as_set(&results),
            as_set(&[fixture.expected("refund-policy", DOCUMENTS[0].asset)]),
            "case {case:?}: expected the readable source's own result, got {results:?}"
        );
    }
}

/// RULE: what makes a knowledge base unretrievable is the missing ingestion of its documents,
/// not the documents themselves — the same records stay readable through the content API of
/// the knowledge base a retrieval reports as not serving.
#[tokio::test]
async fn a_source_that_serves_no_retrieval_still_holds_its_documents() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    let refused = emulator
        .retrieve(
            &fixture.assistant_id,
            Retrieval::new(&[&fixture.unindexed], "refund"),
        )
        .await;
    assert_eq!(
        (refused.status, refused.error_type.as_str()),
        (404, "ResourceNotFoundException"),
        "case \"retrieve from the unindexed source\": expected HTTP 404 \
         ResourceNotFoundException, got {} {:?} ({})",
        refused.status,
        refused.error_type,
        refused.body
    );

    let listed = emulator
        .send(
            "GET",
            &format!(
                "/knowledgeBases/{}/contents?maxResults=100",
                fixture.unindexed_knowledge_base
            ),
            None,
        )
        .await;
    assert_eq!(
        listed.status, 200,
        "case \"list the unindexed source's contents\": expected HTTP 200, got {} with {}",
        listed.status, listed.body
    );
    let names: Vec<String> = listed
        .array("/contentSummaries")
        .iter()
        .map(|summary| {
            summary
                .pointer("/name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    assert_eq!(
        names,
        vec![DOCUMENTS[0].name.to_string()],
        "case \"list the unindexed source's contents\": expected the stored document to be \
         held all the same, got {names:?}"
    );
}

/// RULE: a request naming a SINGLE association it cannot read has no result to report beside
/// the failure, so it is refused with the modelled exception of that failure's class.
#[tokio::test]
async fn a_single_failed_source_refuses_the_whole_call() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    for row in unreadable_sources(&emulator, &fixture).await {
        let case = row.case;
        let reply = emulator
            .retrieve(
                &fixture.assistant_id,
                Retrieval::new(&[&row.label], "refund"),
            )
            .await;
        assert_eq!(
            (reply.status, reply.error_type.as_str()),
            (row.status, row.error_type),
            "case {case:?}: expected HTTP {} {}, got {} {:?} ({})",
            row.status,
            row.error_type,
            reply.status,
            reply.error_type,
            reply.body
        );
        assert_eq!(
            reply.string("/message"),
            row.refusal_message,
            "case {case:?}: expected the refusal's own sentence for this class, got {}",
            reply.body
        );
        if let Some(resource_name) = &row.resource_name {
            assert_eq!(
                &reply.string("/resourceName"),
                resource_name,
                "case {case:?}: expected the resource the request named, got {}",
                reply.body
            );
        }
    }
}

/// RULE: a request spanning several associations none of which can be read still succeeds,
/// reporting every one of them in `errors` — in the order the request named them — with no
/// results at all.
#[tokio::test]
async fn every_unreadable_source_of_a_multi_source_request_is_reported_in_errors() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    // Four of the five associations one request may name (the modelled
    // `AssistantAssociationIdList` is `len 1..5`), each unreadable for a different reason and
    // named in a different form: an id nothing is held under, an association whose knowledge
    // base is gone, this account's ARN for another absent id, and one naming data outside the
    // service.
    let absent_arn = format!(
        "arn:aws:wisdom:{REGION}:{}:association/{}/{}",
        account(),
        fixture.assistant_id,
        OTHER_ABSENT_UUID
    );
    let requested = [
        ABSENT_UUID.to_string(),
        fixture.orphaned.clone(),
        absent_arn.clone(),
        fixture.bedrock.clone(),
    ];
    let expected = vec![
        (
            ABSENT_UUID.to_string(),
            CODE_RESOURCE_NOT_FOUND.to_string(),
            MESSAGE_ENTRY_ASSOCIATION_NOT_FOUND.to_string(),
        ),
        (
            fixture.orphaned.clone(),
            CODE_RESOURCE_NOT_FOUND.to_string(),
            MESSAGE_ENTRY_KNOWLEDGE_BASE_UNAVAILABLE.to_string(),
        ),
        (
            absent_arn.clone(),
            CODE_RESOURCE_NOT_FOUND.to_string(),
            MESSAGE_ENTRY_ASSOCIATION_NOT_FOUND.to_string(),
        ),
        (
            fixture.bedrock.clone(),
            CODE_DEPENDENCY_FAILED.to_string(),
            MESSAGE_DEPENDENCY_FAILED.to_string(),
        ),
    ];

    let labels: Vec<&str> = requested.iter().map(String::as_str).collect();
    let reply = emulator
        .retrieve(&fixture.assistant_id, Retrieval::new(&labels, "refund"))
        .await;
    assert_eq!(
        reply.status, 200,
        "case \"every source unreadable\": expected HTTP 200, got {} with {}",
        reply.status, reply.body
    );
    let errors = reply.errors();
    assert_eq!(
        errors, expected,
        "case \"every source unreadable\": expected one entry per requested association, in \
         the order the request named them, got {errors:?}"
    );
    let results = reply.results();
    assert!(
        results.is_empty(),
        "case \"every source unreadable\": expected no results, got {results:?}"
    );
}

/// RULE: an association named by ARN is the same source as the one named by id — the result
/// and the per-association entry both name it by the id the model's `Uuid` member carries.
#[tokio::test]
async fn an_association_named_by_arn_is_the_source_it_names() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    for (case, label) in [
        ("the association's id", fixture.support.clone()),
        ("the association's arn", fixture.support_arn.clone()),
    ] {
        let reply = emulator
            .retrieve(
                &fixture.assistant_id,
                Retrieval::new(&[&label], "refund").limited(10),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        let results = reply.results();
        assert_eq!(
            as_set(&results),
            as_set(&[fixture.expected("refund-policy", DOCUMENTS[0].asset)]),
            "case {case:?}: expected the source's own result keyed by its id, got {results:?}"
        );
    }
}

/// RULE: the assistant the route addresses is resolved FIRST, so a label this account holds
/// no assistant under is the modelled not-found however the request's own sources look.
#[tokio::test]
async fn an_assistant_label_nothing_is_held_under_is_the_modelled_not_found() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    let labels = vec![
        ("a well-formed absent assistant id", ABSENT_UUID.to_string()),
        (
            "this account's arn for an absent assistant",
            format!(
                "arn:aws:wisdom:{REGION}:{}:assistant/{ABSENT_UUID}",
                account()
            ),
        ),
        (
            "another partition's arn for a live assistant",
            format!(
                "arn:aws-cn:wisdom:{REGION}:{}:assistant/{}",
                account(),
                fixture.assistant_id
            ),
        ),
    ];

    for (case, label) in labels {
        let reply = emulator
            .retrieve(&label, Retrieval::new(&[&fixture.support], "refund"))
            .await;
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
            MESSAGE_ASSISTANT_NOT_FOUND,
            "case {case:?}: expected the assistant family's sentence, got {}",
            reply.body
        );
        assert_eq!(
            reply.string("/resourceName"),
            label,
            "case {case:?}: expected the label the request named, got {}",
            reply.body
        );
    }
}

/// RULE: a retrieval reports; it changes nothing a later caller sees — not the contents it
/// read, not the associations it resolved, and not what a repeated retrieval answers.
#[tokio::test]
async fn a_retrieval_changes_nothing_a_later_caller_sees() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    let content_key = "refund-policy";
    let content_id = fixture.content(content_key);
    let knowledge_base = fixture
        .knowledge_bases
        .get(content_key)
        .cloned()
        .expect("the fixture holds the knowledge base of the content");
    let content_before = emulator
        .send(
            "GET",
            &format!("/knowledgeBases/{knowledge_base}/contents/{content_id}"),
            None,
        )
        .await;
    let association_before = emulator
        .send(
            "GET",
            &format!(
                "/assistants/{}/associations/{}",
                fixture.assistant_id, fixture.support
            ),
            None,
        )
        .await;

    let first = emulator
        .retrieve(
            &fixture.assistant_id,
            Retrieval::new(&fixture.sources(), "customer refund").limited(10),
        )
        .await;
    let second = emulator
        .retrieve(
            &fixture.assistant_id,
            Retrieval::new(&fixture.sources(), "customer refund").limited(10),
        )
        .await;
    assert_eq!(
        first.results(),
        second.results(),
        "case \"two identical retrievals\": expected the same answer twice, got {:?} then {:?}",
        first.results(),
        second.results()
    );

    let content_after = emulator
        .send(
            "GET",
            &format!("/knowledgeBases/{knowledge_base}/contents/{content_id}"),
            None,
        )
        .await;
    assert_eq!(
        content_after.body, content_before.body,
        "case \"the content a retrieval read\": expected the record untouched, got {} after {}",
        content_after.body, content_before.body
    );
    let association_after = emulator
        .send(
            "GET",
            &format!(
                "/assistants/{}/associations/{}",
                fixture.assistant_id, fixture.support
            ),
            None,
        )
        .await;
    assert_eq!(
        association_after.body, association_before.body,
        "case \"the association a retrieval resolved\": expected the record untouched, got {} \
         after {}",
        association_after.body, association_before.body
    );
}
