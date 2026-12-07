// SPDX-License-Identifier: CC0-1.0

//! The INVARIANT behind the retrieval-instruction missing-resource refusal: whichever
//! well-formed identifier a request carries, the 404 the service answers for an identifier
//! this account holds nothing under is one sentence whose ONLY variable part is that
//! identifier, taken from the request's `{retrievalInstructionId}` `@httpLabel`.
//!
//! So, for every identifier the modelled `RetrievalInstructionId` admits
//! (`smithy_query(query="operation",operation="GetRetrievalInstruction")`: `@required`
//! `@httpLabel`, `@length(min: 10, max: 10)`, `@pattern ^[a-z0-9]{10}$`) and that names no
//! stored instruction:
//!
//! * the answer is 404 `ResourceNotFoundException` (the modelled `httpError` for the class);
//! * `$.message` is the fixed text with that identifier interpolated, so the identifier is
//!   RECOVERABLE from the message body alone — a caller never has to re-derive it from its
//!   own request;
//! * nothing else varies with the request: not the operation invoked, not the version
//!   selector it asked for, and not what else the account happens to hold. In particular the
//!   sentence carries no per-operation preamble and no internal resource-type label.
//!
//! The sibling suite `retrieval_instruction_refusal_messages` pins the sentence of each
//! refusal CLASS of this surface; this one pins the identifier slot across the identifier
//! space, with drawn identifiers rather than a hand-picked row per shape.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header scoped to the `bedrock` signing name: the routing key this
/// service claims on.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/bedrock/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// The two halves of the fixed text the missing-instruction sentence is built from; what sits
/// between them is the identifier the request carried, and nothing else.
const MESSAGE_PREFIX: &str = "Retrieval instruction ";
const MESSAGE_SUFFIX: &str = " was not found in this account.";

/// The alphabet the modelled `^[a-z0-9]{10}$` admits, spelled out so a drawn identifier is
/// one the centralized request walk accepts and the handler has to resolve.
const ID_ALPHABET: &[char] = &[
    'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r', 's',
    't', 'u', 'v', 'w', 'x', 'y', 'z', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9',
];

/// The one length `RetrievalInstructionId` admits (`@length(min: 10, max: 10)`).
const ID_LEN: usize = 10;

/// How many identifiers the property case draws.
const CASES: usize = 96;

/// The generator's seed, fixed and stated here so a failing case is reproducible; it is
/// printed by every assertion message below.
const SEED: &str = "bedrock-agent-ri-missing-id-0001";

/// The per-operation preamble and internal resource-type labels no refusal of this surface
/// carries.
const FOREIGN_FRAGMENTS: [&str; 4] = [
    "Couldn't perform",
    "GetRetrievalInstruction",
    "resource type RetrievalInstruction",
    "resource type RetrievalInstructionVersion",
];

/// The sentence a missing retrieval instruction is refused with.
fn instruction_missing(id: &str) -> String {
    format!("{MESSAGE_PREFIX}{id}{MESSAGE_SUFFIX}")
}

/// One HTTP answer from the emulator, parsed.
#[derive(Debug)]
struct Answer {
    status: u16,
    /// The restJson1 error shape name, from `x-amzn-errortype` or the body's `__type`.
    error_type: Option<String>,
    body: Value,
}

impl Answer {
    fn message(&self) -> String {
        self.body["message"].as_str().unwrap_or("").to_string()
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

    /// `GetRetrievalInstruction`, with the version selector the caller asked for (or none, so
    /// the documented DRAFT default applies).
    async fn get(&self, id: &str, version: Option<&str>) -> Answer {
        let query = version
            .map(|version| format!("?retrievalInstructionVersion={version}"))
            .unwrap_or_default();
        self.call("GET", &format!("/retrievalinstructions/{id}{query}"), None)
            .await
    }

    async fn create(&self, name: &str) -> Answer {
        self.call(
            "POST",
            "/retrievalinstructions/",
            Some(json!({
                "name": name,
                "instruction": { "persona": "a careful archivist" },
            })),
        )
        .await
    }
}

/// The whole invariant, asserted on one answer: the class's status and error shape, the
/// sentence naming the identifier the request carried, and nothing of the request or of the
/// emulator's internals beyond that identifier.
fn assert_missing_instruction(case: &str, requested_id: &str, answer: &Answer) {
    assert_eq!(
        (answer.status, answer.error_type.as_deref()),
        (404, Some("ResourceNotFoundException")),
        "case {case}: expected an instruction this account holds nothing under -> 404 \
         ResourceNotFoundException, got {answer:?}"
    );
    let message = answer.message();
    assert_eq!(
        message,
        instruction_missing(requested_id),
        "case {case}: expected the missing-instruction sentence naming {requested_id}, got \
         {message:?}"
    );
    // The identifier is recoverable from the body alone: strip the fixed halves and what is
    // left is exactly what the request asked for.
    let recovered = message
        .strip_prefix(MESSAGE_PREFIX)
        .and_then(|rest| rest.strip_suffix(MESSAGE_SUFFIX));
    assert_eq!(
        recovered,
        Some(requested_id),
        "case {case}: expected the requested identifier to be recoverable from {message:?}, \
         got {recovered:?}"
    );
    for fragment in FOREIGN_FRAGMENTS {
        assert!(
            !message.contains(fragment),
            "case {case}: expected the refusal to carry none of {fragment:?}, got {message:?}"
        );
    }
}

/// The identifiers the property case draws: the one modelled length over the modelled
/// alphabet. Nothing is written to disk — failure persistence is off and a drawn case is a
/// plain `String`.
fn drawn_ids() -> Vec<String> {
    use proptest::strategy::{Strategy, ValueTree};
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

    assert_eq!(
        SEED.len(),
        32,
        "seed {SEED:?}: the generator's seed is 32 bytes, got {}",
        SEED.len()
    );
    let mut runner = TestRunner::new_with_rng(
        Config {
            // The count is the caller's loop, which draws one value tree per case; what this
            // configuration contributes is that no failure is persisted to disk.
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, SEED.as_bytes()),
    );
    let strategy =
        proptest::collection::vec(proptest::sample::select(ID_ALPHABET), ID_LEN..=ID_LEN)
            .prop_map(|characters| characters.into_iter().collect::<String>());
    (0..CASES)
        .map(|case| {
            strategy
                .new_tree(&mut runner)
                .unwrap_or_else(|error| {
                    panic!("seed {SEED:?}: case {case} could not be generated: {error}")
                })
                .current()
        })
        .collect()
}

#[tokio::test]
async fn every_drawn_identifier_is_refused_by_the_identifier_it_asked_for() {
    // The account holds nothing, so every drawn identifier names a missing instruction.
    let emulator = Emulator::new();

    for (case, drawn) in drawn_ids().into_iter().enumerate() {
        assert_eq!(
            drawn.len(),
            ID_LEN,
            "seed {SEED:?} case {case}: a drawn identifier is {ID_LEN} characters, got {drawn:?}"
        );
        let answer = emulator.get(&drawn, None).await;
        assert_missing_instruction(
            &format!("seed {SEED:?} case {case} (drawn {drawn:?})"),
            &drawn,
            &answer,
        );
    }
}

#[tokio::test]
async fn the_sentence_does_not_follow_the_version_selector() {
    let emulator = Emulator::new();

    // The identifiers span the modelled alphabet's ends at the first and last position, and
    // the selectors span the modelled `^(DRAFT|[1-9][0-9]{0,8})$` token: omitted (the
    // documented DRAFT default), DRAFT spelled out, its lowest number and the widest number
    // it admits. A missing instruction is refused the same way whichever version it was
    // asked for — the version slot belongs to the OTHER sentence of this surface, the one a
    // stored instruction with no such cut is refused with.
    for id in ["aaaaaaaaaa", "zzzzzzzzz0", "0000000000", "9999999999", "a0z9a0z9a0"] {
        for selector in [None, Some("DRAFT"), Some("1"), Some("999999999")] {
            let answer = emulator.get(id, selector).await;
            assert_missing_instruction(
                &format!("{id}/{}", selector.unwrap_or("omitted")),
                id,
                &answer,
            );
        }
    }
}

#[tokio::test]
async fn the_sentence_names_the_requested_identifier_not_a_stored_one() {
    let emulator = Emulator::new();

    // One instruction IS stored, so the account is not empty and the refusal has something
    // else it could have named.
    let created = emulator.create("ri-stored-neighbour").await;
    assert_eq!(
        created.status, 202,
        "case stored: expected CreateRetrievalInstruction -> 202, got {created:?}"
    );
    let stored_id = created.body["retrievalInstructionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case stored: no retrievalInstructionId in {created:?}"))
        .to_string();
    let served = emulator.get(&stored_id, None).await;
    assert_eq!(
        served.status, 200,
        "case stored: expected the stored instruction to be served, got {served:?}"
    );

    // Identifiers that differ from the stored one in one position each: the sentence follows
    // the request, never the neighbour the account holds.
    let mut neighbours = Vec::new();
    for position in [0usize, ID_LEN / 2, ID_LEN - 1] {
        let mut characters: Vec<char> = stored_id.chars().collect();
        // Rotate that one character within the modelled alphabet, so the result is still an
        // identifier the walk accepts and is not the stored one.
        let index = ID_ALPHABET
            .iter()
            .position(|candidate| *candidate == characters[position])
            .unwrap_or_else(|| {
                panic!(
                    "case stored: the minted identifier {stored_id:?} is outside the modelled \
                     alphabet"
                )
            });
        characters[position] = ID_ALPHABET[(index + 1) % ID_ALPHABET.len()];
        neighbours.push(characters.into_iter().collect::<String>());
    }

    for neighbour in neighbours {
        let case = format!("neighbour/{neighbour}");
        assert_ne!(
            neighbour, stored_id,
            "case {case}: the neighbour must differ from the stored identifier"
        );
        let answer = emulator.get(&neighbour, None).await;
        assert_missing_instruction(&case, &neighbour, &answer);
        let message = answer.message();
        assert!(
            !message.contains(&stored_id),
            "case {case}: expected the refusal to name only the requested identifier, got \
             {message:?}"
        );
    }

    // And the stored instruction is still served after every refusal: a refused read changed
    // nothing.
    let served_again = emulator.get(&stored_id, None).await;
    assert_eq!(
        served_again.status, 200,
        "case stored: expected the stored instruction to survive the refusals, got \
         {served_again:?}"
    );
}
