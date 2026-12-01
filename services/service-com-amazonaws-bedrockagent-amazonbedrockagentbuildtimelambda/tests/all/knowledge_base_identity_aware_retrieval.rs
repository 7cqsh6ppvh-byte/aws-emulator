// SPDX-License-Identifier: CC0-1.0

//! A knowledge base's identity-aware retrieval members, end to end over HTTP.
//!
//! RULE: `userContextModeForRetrieval` and `trustedIdentitySources` are members OF the
//! knowledge base that the write which carries them stores as it stands — the create
//! stores what its request supplied and the update overwrites them like every other
//! mutable member, so the write's own answer and every later read of that knowledge base
//! report exactly what was stored, in the order it was stored, and a write that carries
//! neither leaves the knowledge base carrying neither — while a value outside the
//! constraints the model puts on them is refused at the request boundary and writes
//! nothing.
//!
//! The rows span what the rule generalises over: which mode the write names, which kind
//! of identity source each entry is and which ARN form it takes, how many entries the
//! list holds (one, several, the modelled maximum, none at all), and whether each member
//! is supplied at all — through both writes that take them. The refusal rows span the
//! constraint classes the model declares on the two members themselves — the mode's enum
//! value set and the list's length bound.
//!
//! Every assertion goes through the router, so it exercises the real wire path (route
//! matching, model constraint validation, serialization) rather than calling a handler
//! directly.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header scoped to the `bedrock` signing name: the routing key
/// this service claims on.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/bedrock/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// A role ARN matching the modelled `KnowledgeBaseRoleArn` pattern.
const KB_ROLE: &str =
    "arn:aws:iam::000000000000:role/service-role/AmazonBedrockExecutionRoleForKnowledgeBase";

/// An embedding model ARN naming a model whose published output is an embedding.
const EMBEDDING_MODEL: &str =
    "arn:aws:bedrock:eu-west-1::foundation-model/amazon.titan-embed-text-v2:0";

/// The values the modelled `UserContextModeForRetrieval` enum admits
/// (`smithy_query(query="shape",shape="UserContextModeForRetrieval")`): which end-user
/// identity a knowledge base filters retrieval results by.
const USER_CONTEXT_MODES: [&str; 3] = [
    "API_INPUT_ONLY",
    "IDENTITY_ENHANCED_SESSION_ELSE_API_INPUT",
    "IDENTITY_ENHANCED_SESSION",
];

/// The most identity sources one knowledge base trusts: the modelled
/// `TrustedIdentitySources` length bound
/// (`smithy_query(query="shape",shape="TrustedIdentitySources")`).
const MAX_TRUSTED_IDENTITY_SOURCES: usize = 5;

/// One HTTP answer from the emulator, parsed.
#[derive(Debug)]
struct Answer {
    status: u16,
    /// The restJson1 error shape name, from `x-amzn-errortype` or the body's `__type`;
    /// `None` on a success.
    error_type: Option<String>,
    body: Value,
}

impl Answer {
    fn member(&self, path: &[&str]) -> &Value {
        let mut at = &self.body;
        for key in path {
            at = &at[*key];
        }
        at
    }

    fn string(&self, path: &[&str]) -> String {
        self.member(path)
            .as_str()
            .unwrap_or_else(|| panic!("{path:?} is not a string in {:?}", self.body))
            .to_string()
    }

    fn message(&self, case: &str) -> String {
        self.member(&["message"])
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case}: the refusal states no message: {:?}", self.body)
            })
            .to_string()
    }
}

/// The emulator under test: one router over one shared engine, exactly as the production
/// router mounts this service.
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

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> Answer {
        let bytes = body
            .map(|value| Bytes::from(serde_json::to_vec(&value).expect("serialize request body")))
            .unwrap_or_default();
        let request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "bedrock-agent.eu-west-1.amazonaws.com")
            .header("authorization", AUTHORIZATION)
            .header("content-type", "application/json")
            .body(bytes)
            .expect("build the request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let header_error = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(ToString::to_string);
        let raw = response.into_body();
        let body: Value = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or_else(|error| {
                panic!(
                    "{method} {uri} -> {status} body is not JSON ({error}): {}",
                    String::from_utf8_lossy(&raw)
                )
            })
        };
        let error_type = header_error.or_else(|| {
            body.get("__type")
                .and_then(Value::as_str)
                .map(ToString::to_string)
        });
        Answer {
            status,
            error_type,
            body,
        }
    }

    async fn create(&self, name: &str, identity: Identity) -> Answer {
        self.call("PUT", "/knowledgebases/", Some(request_body(name, identity)))
            .await
    }

    async fn update(&self, knowledge_base_id: &str, name: &str, identity: Identity) -> Answer {
        self.call(
            "PUT",
            &format!("/knowledgebases/{knowledge_base_id}"),
            Some(request_body(name, identity)),
        )
        .await
    }

    /// Create a knowledge base under `name` carrying no identity-aware retrieval members,
    /// and answer the id it minted.
    async fn created_plain(&self, name: &str) -> String {
        let created = self.create(name, Identity::default()).await;
        assert_eq!(
            created.status, 202,
            "case setup: expected CreateKnowledgeBase -> 202, got {created:?}"
        );
        created.string(&["knowledgeBase", "knowledgeBaseId"])
    }

    /// The identity-aware retrieval members this store reports for one knowledge base.
    async fn reported(&self, case: &str, knowledge_base_id: &str) -> (Value, Value) {
        let fetched = self
            .call("GET", &format!("/knowledgebases/{knowledge_base_id}"), None)
            .await;
        assert_eq!(
            fetched.status, 200,
            "case {case}: expected GetKnowledgeBase -> 200, got {fetched:?}"
        );
        (
            fetched
                .member(&["knowledgeBase", "userContextModeForRetrieval"])
                .clone(),
            fetched
                .member(&["knowledgeBase", "trustedIdentitySources"])
                .clone(),
        )
    }
}

/// What one row asks a write to carry for the two identity-aware retrieval members: a
/// member left `None` is left out of the request body entirely.
#[derive(Clone, Debug, Default)]
struct Identity {
    mode: Option<String>,
    sources: Option<Value>,
}

impl Identity {
    fn new(mode: Option<&str>, sources: Option<Value>) -> Self {
        Self {
            mode: mode.map(ToString::to_string),
            sources,
        }
    }

    /// What a knowledge base carrying this row reports back: a member the write left out
    /// is reported as absent.
    fn expected(&self) -> (Value, Value) {
        (
            self.mode
                .as_deref()
                .map_or(Value::Null, |mode| json!(mode)),
            self.sources.clone().unwrap_or(Value::Null),
        )
    }
}

/// A `CreateKnowledgeBase`/`UpdateKnowledgeBase` body for a self-managed vector knowledge
/// base, carrying whichever identity-aware retrieval members the row supplies. Every other
/// member is the same across the rows, so those two are the only thing a row changes.
fn request_body(name: &str, identity: Identity) -> Value {
    let mut body = json!({
        "name": name,
        "roleArn": KB_ROLE,
        "knowledgeBaseConfiguration": {
            "type": "VECTOR",
            "vectorKnowledgeBaseConfiguration": { "embeddingModelArn": EMBEDDING_MODEL },
        },
        "storageConfiguration": {
            "type": "OPENSEARCH_SERVERLESS",
            "opensearchServerlessConfiguration": {
                "collectionArn":
                    "arn:aws:aoss:eu-west-1:000000000000:collection/identity-aware-retrieval",
                "vectorIndexName": "identity-aware-retrieval-index",
                "fieldMapping": {
                    "vectorField": "bedrock-knowledge-base-default-vector",
                    "textField": "AMAZON_BEDROCK_TEXT_CHUNK",
                    "metadataField": "AMAZON_BEDROCK_METADATA",
                },
            },
        },
    });
    if let Some(mode) = identity.mode {
        body["userContextModeForRetrieval"] = json!(mode);
    }
    if let Some(sources) = identity.sources {
        body["trustedIdentitySources"] = sources;
    }
    body
}

/// A trusted identity source naming an IAM Identity Center identity store, as the
/// modelled `TrustedIdentitySource$identityStoreArn` pattern lays one out: either the
/// `d-` directory id form or the uuid form.
fn identity_store(store: &str) -> Value {
    json!({ "identityStoreArn": format!("arn:aws:identitystore::000000000000:identitystore/{store}") })
}

/// A trusted identity source naming a SAML or OIDC identity provider, as the modelled
/// `TrustedIdentitySource$identityProviderArn` pattern lays one out.
fn identity_provider(kind: &str, name: &str) -> Value {
    json!({ "identityProviderArn": format!("arn:aws:iam::000000000000:{kind}-provider/{name}") })
}

/// `MAX_TRUSTED_IDENTITY_SOURCES` distinct sources: the list at its modelled longest,
/// alternating the two kinds the union admits.
fn a_full_list() -> Value {
    Value::Array(
        (0..MAX_TRUSTED_IDENTITY_SOURCES)
            .map(|index| {
                if index % 2 == 0 {
                    identity_store(&format!("d-00000000{index:02}"))
                } else {
                    identity_provider("saml", &format!("Provider{index}"))
                }
            })
            .collect(),
    )
}

/// The identity-aware retrieval members a create supplies are the ones the knowledge base
/// carries, and the ones every read of it reports.
#[tokio::test]
async fn create_stores_the_identity_aware_retrieval_members_it_is_given() {
    let emulator = Emulator::new();

    // The rows differ along which mode is named, which kind of source each entry is and
    // which ARN form it takes, how many entries the list holds, and whether each member
    // is supplied at all.
    let rows: Vec<(&str, Identity)> = vec![
        ("neither member supplied", Identity::default()),
        (
            "a mode with no trusted identity sources",
            Identity::new(Some("IDENTITY_ENHANCED_SESSION"), None),
        ),
        (
            "trusted identity sources with no mode",
            Identity::new(None, Some(json!([identity_store("d-0123456789")]))),
        ),
        (
            "an identity store named by its uuid",
            Identity::new(
                Some("API_INPUT_ONLY"),
                Some(json!([identity_store(
                    "12345678-1234-1234-1234-123456789abc"
                )])),
            ),
        ),
        (
            "both kinds of provider ARN the union admits",
            Identity::new(
                Some("IDENTITY_ENHANCED_SESSION_ELSE_API_INPUT"),
                Some(json!([
                    identity_provider("saml", "ExampleCorpIdentityProvider"),
                    identity_provider("oidc", "oidc.example.com/application/kb"),
                ])),
            ),
        ),
        (
            "the modelled maximum number of sources",
            Identity::new(Some("IDENTITY_ENHANCED_SESSION"), Some(a_full_list())),
        ),
        (
            "an empty source list",
            Identity::new(Some("API_INPUT_ONLY"), Some(json!([]))),
        ),
    ];

    for (index, (case, identity)) in rows.into_iter().enumerate() {
        // Each row gets its own knowledge base: a name is this account's to hold once.
        let name = format!("identity-create-kb-{index}");
        let created = emulator.create(&name, identity.clone()).await;
        assert_eq!(
            created.status, 202,
            "case {case}: expected CreateKnowledgeBase -> 202, got {created:?}"
        );

        let (expected_mode, expected_sources) = identity.expected();
        let answered_mode = created.member(&["knowledgeBase", "userContextModeForRetrieval"]);
        assert_eq!(
            answered_mode, &expected_mode,
            "case {case}: expected CreateKnowledgeBase to answer userContextModeForRetrieval \
             {expected_mode:?}, got {answered_mode:?}"
        );
        let answered_sources = created.member(&["knowledgeBase", "trustedIdentitySources"]);
        assert_eq!(
            answered_sources, &expected_sources,
            "case {case}: expected CreateKnowledgeBase to answer trustedIdentitySources \
             {expected_sources:?}, got {answered_sources:?}"
        );

        let knowledge_base_id = created.string(&["knowledgeBase", "knowledgeBaseId"]);
        let (reported_mode, reported_sources) = emulator.reported(case, &knowledge_base_id).await;
        assert_eq!(
            reported_mode, expected_mode,
            "case {case}: expected GetKnowledgeBase to report userContextModeForRetrieval \
             {expected_mode:?}, got {reported_mode:?}"
        );
        assert_eq!(
            reported_sources, expected_sources,
            "case {case}: expected GetKnowledgeBase to report trustedIdentitySources \
             {expected_sources:?}, got {reported_sources:?}"
        );
    }
}

/// The update overwrites both members: the pair the request carries is the pair the
/// knowledge base carries afterwards, and a request that carries neither leaves it
/// carrying neither.
#[tokio::test]
async fn update_overwrites_the_identity_aware_retrieval_members() {
    let emulator = Emulator::new();
    let name = "identity-update-kb";
    let knowledge_base_id = emulator.created_plain(name).await;

    // The rows run one after another on the SAME knowledge base, so each one proves the
    // write replaced what the row before it stored rather than merging with it. The last
    // rows drop one member and then both.
    let rows: Vec<(&str, Identity)> = vec![
        (
            "a mode and one identity store",
            Identity::new(
                Some("IDENTITY_ENHANCED_SESSION"),
                Some(json!([identity_store("d-abcdef0123")])),
            ),
        ),
        (
            "a different mode and a longer list",
            Identity::new(
                Some("IDENTITY_ENHANCED_SESSION_ELSE_API_INPUT"),
                Some(json!([
                    identity_provider("oidc", "oidc.example.com"),
                    identity_store("d-abcdef0123"),
                    identity_provider("saml", "SecondProvider"),
                ])),
            ),
        ),
        (
            "the same list in the reverse order",
            Identity::new(
                Some("IDENTITY_ENHANCED_SESSION_ELSE_API_INPUT"),
                Some(json!([
                    identity_provider("saml", "SecondProvider"),
                    identity_store("d-abcdef0123"),
                    identity_provider("oidc", "oidc.example.com"),
                ])),
            ),
        ),
        (
            "the modelled maximum number of sources",
            Identity::new(Some("API_INPUT_ONLY"), Some(a_full_list())),
        ),
        (
            "an empty source list",
            Identity::new(Some("API_INPUT_ONLY"), Some(json!([]))),
        ),
        (
            "a mode with the sources dropped",
            Identity::new(Some("API_INPUT_ONLY"), None),
        ),
        ("neither member supplied", Identity::default()),
    ];

    for (case, identity) in rows {
        let updated = emulator
            .update(&knowledge_base_id, name, identity.clone())
            .await;
        assert_eq!(
            updated.status, 202,
            "case {case}: expected UpdateKnowledgeBase -> 202, got {updated:?}"
        );

        let (expected_mode, expected_sources) = identity.expected();
        let answered_mode = updated.member(&["knowledgeBase", "userContextModeForRetrieval"]);
        assert_eq!(
            answered_mode, &expected_mode,
            "case {case}: expected UpdateKnowledgeBase to answer userContextModeForRetrieval \
             {expected_mode:?}, got {answered_mode:?}"
        );
        let answered_sources = updated.member(&["knowledgeBase", "trustedIdentitySources"]);
        assert_eq!(
            answered_sources, &expected_sources,
            "case {case}: expected UpdateKnowledgeBase to answer trustedIdentitySources \
             {expected_sources:?}, got {answered_sources:?}"
        );

        let (reported_mode, reported_sources) = emulator.reported(case, &knowledge_base_id).await;
        assert_eq!(
            reported_mode, expected_mode,
            "case {case}: expected GetKnowledgeBase to report userContextModeForRetrieval \
             {expected_mode:?}, got {reported_mode:?}"
        );
        assert_eq!(
            reported_sources, expected_sources,
            "case {case}: expected GetKnowledgeBase to report trustedIdentitySources \
             {expected_sources:?}, got {reported_sources:?}"
        );
    }
}

/// A value outside the constraints the model declares for either member is a bad request:
/// the refusal is the modelled `ValidationException` at its modelled status, names the
/// member it was about, states the requirement that was broken, and leaves the knowledge
/// base carrying exactly what the last served write stored.
#[tokio::test]
async fn identity_aware_retrieval_members_outside_their_constraints_are_refused() {
    let emulator = Emulator::new();
    let name = "identity-refusal-kb";
    let knowledge_base_id = emulator.created_plain(name).await;

    // What the knowledge base is left carrying, whatever the refusals below ask for.
    let stored = Identity::new(
        Some("IDENTITY_ENHANCED_SESSION"),
        Some(json!([identity_store("d-0123456789")])),
    );
    let accepted = emulator
        .update(&knowledge_base_id, name, stored.clone())
        .await;
    assert_eq!(
        accepted.status, 202,
        "case setup: expected UpdateKnowledgeBase -> 202, got {accepted:?}"
    );

    /// One refused write, with the member it is about, the clause the refusal must state
    /// and every value it must also name.
    struct RefusalCase {
        case: &'static str,
        identity: Identity,
        member: &'static str,
        clause: String,
        /// An enumerated member's admissible values, which this front door lists in its
        /// own order.
        admits: Vec<&'static str>,
    }

    // One source past the list's modelled length bound.
    let too_many = Value::Array(
        (0..=MAX_TRUSTED_IDENTITY_SOURCES)
            .map(|index| identity_store(&format!("d-00000000{index:02}")))
            .collect(),
    );

    let cases: Vec<RefusalCase> = vec![
        RefusalCase {
            case: "a mode outside the UserContextModeForRetrieval enum",
            identity: Identity::new(Some("IDENTITY_ENHANCED"), None),
            member: "userContextModeForRetrieval",
            clause: "failed to satisfy constraint: Member must satisfy enum value set:".to_string(),
            admits: USER_CONTEXT_MODES.to_vec(),
        },
        RefusalCase {
            case: "one source past the list's length bound",
            identity: Identity::new(None, Some(too_many)),
            member: "trustedIdentitySources",
            clause: format!(
                "failed to satisfy constraint: Member must have length less than or equal to \
                 {MAX_TRUSTED_IDENTITY_SOURCES}"
            ),
            admits: Vec::new(),
        },
    ];

    let (expected_mode, expected_sources) = stored.expected();
    for row in cases {
        let case = row.case;
        // The same value is refused by BOTH writes that take the member, so neither front
        // door admits what the other refuses.
        for operation in ["CreateKnowledgeBase", "UpdateKnowledgeBase"] {
            let refused = if operation == "CreateKnowledgeBase" {
                emulator
                    .create("identity-refusal-create-kb", row.identity.clone())
                    .await
            } else {
                emulator
                    .update(&knowledge_base_id, name, row.identity.clone())
                    .await
            };
            assert_eq!(
                refused.status, 400,
                "case {case}: expected {operation} -> 400, got {refused:?}"
            );
            assert_eq!(
                refused.error_type.as_deref(),
                Some("ValidationException"),
                "case {case}: expected {operation} to answer the modelled ValidationException, \
                 got {refused:?}"
            );
            let message = refused.message(case);
            assert!(
                message.contains(&row.clause),
                "case {case}: expected {operation} to state {:?}, got {message:?}",
                row.clause
            );
            assert!(
                message.contains(row.member),
                "case {case}: expected {operation} to name the member it was about ({:?}), got \
                 {message:?}",
                row.member
            );
            for admitted in &row.admits {
                assert!(
                    message.contains(admitted),
                    "case {case}: expected {operation} to list the admitted value {admitted:?}, \
                     got {message:?}"
                );
            }
        }

        // The refusals wrote nothing: the knowledge base still carries what the served
        // update stored.
        let (reported_mode, reported_sources) = emulator.reported(case, &knowledge_base_id).await;
        assert_eq!(
            reported_mode, expected_mode,
            "case {case}: expected the refused writes to leave userContextModeForRetrieval at \
             {expected_mode:?}, got {reported_mode:?}"
        );
        assert_eq!(
            reported_sources, expected_sources,
            "case {case}: expected the refused writes to leave trustedIdentitySources at \
             {expected_sources:?}, got {reported_sources:?}"
        );
    }
}
