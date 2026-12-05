// SPDX-License-Identifier: CC0-1.0

//! How the retrieval-instruction surface WORDS its refusals, end to end over HTTP.
//!
//! RULE: a refusal of this surface states the sentence the service words for that refusal
//! class, with nothing in it but the fixed text and the slots the class names — the
//! identifier the request carried, the version selector it asked for and the number of
//! versions in the way. So:
//!
//! * a taken name is one FIXED sentence, the same for every name and every account state,
//!   with no slot at all (the name is `@sensitive` and is never echoed);
//! * a missing instruction names the instruction by the identifier the request carried;
//! * a missing version names the version selector AND the instruction, so a caller can tell
//!   a dead version from a dead instruction;
//! * a delete blocked by versions names the instruction, how many versions stand in the way
//!   and the input member that removes them.
//!
//! None of them carries a per-operation preamble or an internal resource-type name: the
//! sentence depends on the refusal CLASS, not on which operation the caller invoked.
//!
//! Each suite drives a table whose rows differ along what the rule generalises over (the
//! name's shape, the operation that resolves the instruction, the version selector, the
//! number of versions in the way), and every row goes through the router, so each exercises
//! the real wire path rather than calling a handler.
//!
//! The one thing these tests reach into the store for is the instant a content review comes
//! due: the handlers store that instant rather than sleeping, so a test moves it into the
//! past instead of waiting the span out.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::state::service_state;
use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header scoped to the `bedrock` signing name: the routing key this
/// service claims on.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/bedrock/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// The sentence a create is refused with when the name it asks for is already held in this
/// account: fixed text end to end, with no slot for the name or for the instruction holding
/// it.
const NAME_TAKEN: &str = "A retrieval instruction with the requested name already exists in \
     this account. Retry with a different name, or call ListRetrievalInstructions to find \
     the existing one.";

/// The per-operation preamble the OTHER resource families of this service word their
/// refusals with, and the internal resource-type names the retrieval-instruction surface
/// must not leak into customer-visible text: no refusal of this surface carries any of them.
const FOREIGN_FRAGMENTS: [&str; 3] = [
    "Couldn't perform",
    "resource type RetrievalInstruction",
    "resource type RetrievalInstructionVersion",
];

/// The sentence a missing retrieval instruction is refused with.
fn instruction_missing(id: &str) -> String {
    format!("Retrieval instruction {id} was not found in this account.")
}

/// The sentence a missing retrieval-instruction version is refused with.
fn version_missing(id: &str, version: &str) -> String {
    format!("Version {version} of retrieval instruction {id} was not found in this account.")
}

/// The sentence a delete of the whole instruction is refused with while versions remain.
fn blocked_by_versions(id: &str, versions: usize) -> String {
    format!(
        "Retrieval instruction {id} cannot be deleted while it has versions. Delete its \
         {versions} version first by calling DeleteRetrievalInstruction with the \
         retrievalInstructionVersion parameter, then retry the delete."
    )
}

/// One value as a percent-encoded URI component, as a client that sends a non-greedy
/// `@httpLabel` encodes it.
fn label(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace(':', "%3A")
        .replace('/', "%2F")
}

/// One instruction content object; every field of the modelled `RetrievalInstructionContent`
/// is optional and at least one must be present
/// (`smithy_query(query="shape",shape="RetrievalInstructionContent")`).
fn content(member: &str, text: &str) -> Value {
    json!({ member: text })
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
    fn string(&self, key: &str) -> String {
        self.body[key]
            .as_str()
            .unwrap_or_else(|| panic!("{key:?} is not a string in {:?}", self.body))
            .to_string()
    }

    fn message(&self) -> String {
        self.body["message"].as_str().unwrap_or("").to_string()
    }
}

/// The emulator under test: one router over one shared engine, exactly as the production
/// router mounts this service.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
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

    async fn create(&self, request: Value) -> Answer {
        self.call("POST", "/retrievalinstructions/", Some(request))
            .await
    }

    /// A create whose content review has already been settled, so the instruction serves its
    /// content and a version can be cut from it.
    async fn created_and_settled(&self, case: &str, name: &str) -> String {
        let created = self
            .create(json!({
                "name": name,
                "instruction": content("persona", "a careful archivist"),
            }))
            .await;
        assert_eq!(
            created.status, 202,
            "case {case}: expected CreateRetrievalInstruction -> 202, got {created:?}"
        );
        let id = created.string("retrievalInstructionId");
        self.settle_review(case, &id);
        id
    }

    async fn get(&self, id: &str, version: Option<&str>) -> Answer {
        let query = version
            .map(|version| format!("?retrievalInstructionVersion={version}"))
            .unwrap_or_default();
        self.call(
            "GET",
            &format!("/retrievalinstructions/{}{query}", label(id)),
            None,
        )
        .await
    }

    async fn update(&self, id: &str) -> Answer {
        self.call(
            "PUT",
            &format!("/retrievalinstructions/{}", label(id)),
            Some(json!({ "instruction": content("persona", "someone else") })),
        )
        .await
    }

    async fn create_version(&self, id: &str) -> Answer {
        self.call(
            "POST",
            &format!("/retrievalinstructions/{}/versions", label(id)),
            Some(json!({})),
        )
        .await
    }

    /// A version cut that must be accepted, answering the number it was given.
    async fn cut_version(&self, case: &str, id: &str) -> String {
        let cut = self.create_version(id).await;
        assert_eq!(
            cut.status, 201,
            "case {case}: expected CreateRetrievalInstructionVersion -> 201, got {cut:?}"
        );
        cut.string("version")
    }

    async fn list_versions(&self, id: &str) -> Answer {
        self.call(
            "GET",
            &format!("/retrievalinstructions/{}/versions", label(id)),
            None,
        )
        .await
    }

    async fn delete(&self, id: &str, version: Option<&str>) -> Answer {
        let query = version
            .map(|version| format!("?retrievalInstructionVersion={version}"))
            .unwrap_or_default();
        self.call(
            "DELETE",
            &format!("/retrievalinstructions/{}{query}", label(id)),
            None,
        )
        .await
    }

    /// Bring the content review a create put in flight forward to an instant that has
    /// passed: the handlers store that instant rather than sleeping, so this is what a test
    /// does instead of waiting the span out.
    fn settle_review(&self, case: &str, id: &str) {
        let state = service_state(&*self.engine).expect("the bedrock-agent store");
        let mut state = state.lock();
        let review = state
            .retrieval_instructions
            .get_mut(id)
            .unwrap_or_else(|| panic!("case {case}: expected the stored retrieval instruction"))
            .pending_review
            .as_mut()
            .unwrap_or_else(|| panic!("case {case}: expected a content review in flight"));
        review.due = SystemTime::now() - Duration::from_secs(1);
    }
}

/// Every refusal of this surface is free of the other families' preamble and of the internal
/// resource-type names.
fn assert_no_foreign_fragment(case: &str, message: &str) {
    for fragment in FOREIGN_FRAGMENTS {
        assert!(
            !message.contains(fragment),
            "case {case}: expected the refusal to carry none of {fragment:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_taken_name_is_refused_with_one_fixed_sentence() {
    let emulator = Emulator::new();

    // The rows differ in the name's shape within the modelled `RetrievalInstructionName`
    // pattern (`^([0-9a-zA-Z][_-]?){1,100}$`) and in the content the refused create carried:
    // the sentence has no slot, so none of that reaches it.
    let rows = [
        ("hyphenated", "ri-taken-name", "retrievalGuidance"),
        ("underscored", "ri_taken_name2", "persona"),
        ("camel", "riTakenName3", "answerFormat"),
        ("digits-only", "0123456789", "answerPolicy"),
        // One character is the shortest name the pattern admits; it is a character the
        // sentence itself does not contain, so the no-echo assertion below still means
        // something.
        ("single-character", "Q", "retrievalGuidance"),
    ];
    for (case, name, member) in rows {
        let first = emulator
            .create(json!({
                "name": name,
                "instruction": content("answerFormat", "one paragraph"),
            }))
            .await;
        assert_eq!(
            first.status, 202,
            "case {case}: expected the first create -> 202, got {first:?}"
        );

        let refused = emulator
            .create(json!({
                "name": name,
                "instruction": content(member, "entirely different content"),
            }))
            .await;
        assert_eq!(
            (refused.status, refused.error_type.as_deref()),
            (409, Some("ConflictException")),
            "case {case}: expected a taken name -> 409 ConflictException, got {refused:?}"
        );
        let message = refused.message();
        assert_eq!(
            message, NAME_TAKEN,
            "case {case}: expected the taken-name sentence, got {message:?}"
        );
        assert!(
            !message.contains(name),
            "case {case}: expected the refusal to withhold the @sensitive name, got {message:?}"
        );
        assert_no_foreign_fragment(case, &message);
    }
}

#[tokio::test]
async fn a_missing_instruction_is_refused_by_its_own_identifier() {
    let emulator = Emulator::new();

    // The identifiers are well-formed `RetrievalInstructionId` values (the modelled
    // `^[a-z0-9]{10}$`) that name nothing; the rows differ in the id's shape, and for each
    // one EVERY operation that has to resolve an instruction states the same sentence —
    // the one the class names, not one per operation.
    for id in ["zz9q0w1e2r", "0000000000", "abcdefghij", "9999999999"] {
        let answers = [
            ("get", emulator.get(id, None).await),
            ("get-version", emulator.get(id, Some("1")).await),
            ("update", emulator.update(id).await),
            ("create-version", emulator.create_version(id).await),
            ("list-versions", emulator.list_versions(id).await),
            ("delete", emulator.delete(id, None).await),
            ("delete-version", emulator.delete(id, Some("1")).await),
        ];
        for (operation, answer) in answers {
            let case = format!("{id}/{operation}");
            assert_eq!(
                (answer.status, answer.error_type.as_deref()),
                (404, Some("ResourceNotFoundException")),
                "case {case}: expected an unknown instruction -> 404 \
                 ResourceNotFoundException, got {answer:?}"
            );
            let message = answer.message();
            assert_eq!(
                message,
                instruction_missing(id),
                "case {case}: expected the missing-instruction sentence naming {id}, got \
                 {message:?}"
            );
            assert_no_foreign_fragment(&case, &message);
        }
    }
}

#[tokio::test]
async fn a_missing_version_is_refused_by_selector_and_instruction() {
    let emulator = Emulator::new();

    let id = emulator.created_and_settled("uncut", "ri-uncut").await;

    // The rows are version selectors the instruction holds no cut under, spanning the
    // modelled `^[1-9][0-9]{0,8}$` token: its lowest value, a middle one, and the widest it
    // admits. A version number is never one the instruction allocated here, so each names a
    // resource that does not exist.
    for selector in ["1", "2", "7", "42", "999999999"] {
        for (operation, answer) in [
            ("get", emulator.get(&id, Some(selector)).await),
            ("delete", emulator.delete(&id, Some(selector)).await),
        ] {
            let case = format!("uncut/{selector}/{operation}");
            assert_eq!(
                (answer.status, answer.error_type.as_deref()),
                (404, Some("ResourceNotFoundException")),
                "case {case}: expected an uncut version -> 404 ResourceNotFoundException, \
                 got {answer:?}"
            );
            let message = answer.message();
            assert_eq!(
                message,
                version_missing(&id, selector),
                "case {case}: expected the missing-version sentence naming version \
                 {selector} of {id}, got {message:?}"
            );
            // A dead version is said APART from a dead instruction: the instruction is
            // alive, and the sentence that would say otherwise is not this one.
            assert_ne!(
                message,
                instruction_missing(&id),
                "case {case}: expected the version's own sentence, got {message:?}"
            );
            assert_no_foreign_fragment(&case, &message);
        }
    }
}

#[tokio::test]
async fn a_version_number_a_delete_freed_stays_missing() {
    let emulator = Emulator::new();

    let id = emulator.created_and_settled("reuse", "ri-reuse").await;

    // Version numbers are allocated monotonically and never reused, so each number this
    // instruction allocates and then loses is refused by the version sentence from then on,
    // while the numbers still held are served.
    let mut dead: Vec<String> = Vec::new();
    for round in 1..=3 {
        let case = format!("reuse/{round}");
        let cut = emulator.cut_version(&case, &id).await;
        assert_eq!(
            cut,
            round.to_string(),
            "case {case}: expected the cut to take the next number, got {cut:?}"
        );
        let removed = emulator.delete(&id, Some(&cut)).await;
        assert_eq!(
            (removed.status, removed.string("version")),
            (200, cut.clone()),
            "case {case}: expected the version delete -> 200, got {removed:?}"
        );
        dead.push(cut);

        for gone in &dead {
            let read = emulator.get(&id, Some(gone)).await;
            assert_eq!(
                (read.status, read.error_type.as_deref()),
                (404, Some("ResourceNotFoundException")),
                "case {case}: expected the deleted version {gone} to stay missing, got \
                 {read:?}"
            );
            let message = read.message();
            assert_eq!(
                message,
                version_missing(&id, gone),
                "case {case}: expected the missing-version sentence naming version {gone} \
                 of {id}, got {message:?}"
            );
            assert_no_foreign_fragment(&case, &message);
        }
    }

    // The instruction itself is still there, and its own sentence is the one a read of it
    // would never give.
    let draft = emulator.get(&id, None).await;
    assert_eq!(
        draft.status, 200,
        "case reuse: expected the instruction to survive its versions, got {draft:?}"
    );
}

#[tokio::test]
async fn a_delete_blocked_by_versions_names_the_instruction_and_the_way_out() {
    let emulator = Emulator::new();

    let id = emulator.created_and_settled("blocked", "ri-blocked").await;

    // The rows differ in HOW MANY versions stand in the way: the count is a slot read from
    // the store, so it follows the versions that currently exist.
    for versions in 1..=3usize {
        let case = format!("blocked/{versions}");
        emulator.cut_version(&case, &id).await;

        let refused = emulator.delete(&id, None).await;
        assert_eq!(
            (refused.status, refused.error_type.as_deref()),
            (409, Some("ConflictException")),
            "case {case}: expected a delete with versions -> 409 ConflictException, got \
             {refused:?}"
        );
        let message = refused.message();
        assert_eq!(
            message,
            blocked_by_versions(&id, versions),
            "case {case}: expected the blocked-delete sentence naming {id} and the \
             {versions} version(s) in the way, got {message:?}"
        );
        assert_no_foreign_fragment(&case, &message);

        // The refused delete removed nothing.
        let read = emulator.get(&id, None).await;
        assert_eq!(
            read.status, 200,
            "case {case}: expected the instruction to survive the refusal, got {read:?}"
        );
    }

    // With every version gone the identical call is served: the refusal was about the
    // versions, not about this instruction.
    for version in ["1", "2", "3"] {
        let deleted = emulator.delete(&id, Some(version)).await;
        assert_eq!(
            deleted.status, 200,
            "case blocked: expected the version delete -> 200, got {deleted:?}"
        );
    }
    let deleted = emulator.delete(&id, None).await;
    assert_eq!(
        deleted.status, 200,
        "case blocked: expected the unblocked delete -> 200, got {deleted:?}"
    );
    // And from then on the instruction itself is the missing resource.
    let gone = emulator.get(&id, None).await;
    assert_eq!(
        (gone.status, gone.message()),
        (404, instruction_missing(&id)),
        "case blocked: expected the deleted instruction's own sentence, got {gone:?}"
    );
}
