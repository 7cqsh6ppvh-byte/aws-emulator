// SPDX-License-Identifier: CC0-1.0

//! The retrieval-instruction plane, end to end over HTTP: `CreateRetrievalInstruction`,
//! `GetRetrievalInstruction`, `UpdateRetrievalInstruction`,
//! `CreateRetrievalInstructionVersion`, `ListRetrievalInstructionVersions` and
//! `DeleteRetrievalInstruction`.
//!
//! The rules these suites pin:
//!
//! * a create mints the instruction, stores the content it carried as a CANDIDATE and
//!   reports `INACTIVE`/`CREATING`; the content is served, and the status becomes `ACTIVE`,
//!   only once the review the record holds comes due;
//! * a name is the account's to hold once: a second create under it is refused 409;
//! * an instruction content object with no field set is a bad request;
//! * a numbered version is an immutable snapshot of the reviewed content, numbered from 1,
//!   monotonically and never reused;
//! * an update puts replacement content under review and changes nothing a reader sees until
//!   that review is due; a create or update in flight refuses the next change;
//! * the instruction itself cannot be deleted while it has versions;
//! * the version listing is newest first, pages, and never lists DRAFT.
//!
//! Every assertion goes through the router, so each exercises the real wire path (route
//! matching, model constraint validation, serialization) rather than calling a handler.
//!
//! The one thing these tests reach into the store for is the instant a content review comes
//! due: the handlers store that instant rather than sleeping, so a test moves it into the
//! past instead of waiting the span out. One suite
//! ([`the_review_comes_due_without_the_store_being_touched`]) waits for the condition
//! instead, under a deadline generous enough for any host, so the clock path itself is
//! covered too.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::state::service_state;
use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header scoped to the `bedrock` signing name: the routing key this
/// service claims on, and the source of the region its ARNs carry.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/bedrock/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// The region that header scopes the request to, which is what a minted ARN carries.
const REGION: &str = "eu-west-1";

/// The statuses and transitions the modelled enums name
/// (`smithy_query(query="shape",shape="RetrievalInstructionStatus,RetrievalInstructionLastTransitionStatus")`).
const INACTIVE: &str = "INACTIVE";
const ACTIVE: &str = "ACTIVE";
const CREATING: &str = "CREATING";
const UPDATING: &str = "UPDATING";
const CREATE_SUCCESSFUL: &str = "CREATE_SUCCESSFUL";
const UPDATE_SUCCESSFUL: &str = "UPDATE_SUCCESSFUL";

/// The version selector a read resolves when the request names none
/// (`GetRetrievalInstruction$retrievalInstructionVersion`: "When omitted, DRAFT is used").
const DRAFT: &str = "DRAFT";

/// How long a poll for a due review waits before it gives up: far past the span the service
/// owes the review, so what is waited for is the CONDITION and the deadline only bounds a
/// hung emulator.
const REVIEW_DEADLINE: Duration = Duration::from_secs(60);

/// How often that poll looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The envelope this service words a conflict in (`Couldn't perform <operation> operation. …`),
/// which the duplicate-name and the has-versions refusals are both stated through.
fn conflict_envelope(operation: &str) -> String {
    format!("Couldn't perform {operation} operation.")
}

/// One value as a percent-encoded URI component, as a client that sends a non-greedy
/// `@httpLabel` encodes it.
fn label(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace(':', "%3A")
        .replace('/', "%2F")
}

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

    fn message(&self) -> String {
        self.member(&["message"]).as_str().unwrap_or("").to_string()
    }

    /// The reported `tags` map, as a sorted map so a comparison is order-free.
    fn tags(&self, case: &str) -> BTreeMap<String, String> {
        self.member(&["tags"])
            .as_object()
            .unwrap_or_else(|| panic!("case {case}: expected a tags map, got {:?}", self.body))
            .iter()
            .map(|(key, value)| {
                (
                    key.clone(),
                    value
                        .as_str()
                        .unwrap_or_else(|| panic!("case {case}: a tag value is a string"))
                        .to_string(),
                )
            })
            .collect()
    }

    /// The version numbers one `ListRetrievalInstructionVersions` page reports, in the order
    /// the page reports them.
    fn listed_versions(&self, case: &str) -> Vec<String> {
        self.member(&["retrievalInstructionVersionSummaries"])
            .as_array()
            .unwrap_or_else(|| panic!("case {case}: expected a summary list, got {:?}", self.body))
            .iter()
            .map(|summary| {
                summary["version"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case}: a version is a string"))
                    .to_string()
            })
            .collect()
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

    /// A create that must be accepted, answering the `retrievalInstructionId` it minted.
    async fn create_instruction(&self, case: &str, request: Value) -> String {
        let created = self.create(request).await;
        assert_eq!(
            created.status, 202,
            "case {case}: expected CreateRetrievalInstruction -> 202, got {created:?}"
        );
        created.string(&["retrievalInstructionId"])
    }

    /// A create whose content review has already been settled, so the instruction serves its
    /// content and the next change is not refused.
    async fn created_and_settled(&self, case: &str, request: Value) -> String {
        let id = self.create_instruction(case, request).await;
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

    async fn update(&self, id: &str, request: Value) -> Answer {
        self.call(
            "PUT",
            &format!("/retrievalinstructions/{}", label(id)),
            Some(request),
        )
        .await
    }

    async fn create_version(&self, id: &str, request: Value) -> Answer {
        self.call(
            "POST",
            &format!("/retrievalinstructions/{}/versions", label(id)),
            Some(request),
        )
        .await
    }

    /// A version cut that must be accepted, answering the number it was given.
    async fn cut_version(&self, case: &str, id: &str, request: Value) -> String {
        let cut = self.create_version(id, request).await;
        assert_eq!(
            cut.status, 201,
            "case {case}: expected CreateRetrievalInstructionVersion -> 201, got {cut:?}"
        );
        cut.string(&["version"])
    }

    async fn list_versions(&self, id: &str, query: &str) -> Answer {
        self.call(
            "GET",
            &format!("/retrievalinstructions/{}/versions{query}", label(id)),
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

    async fn list_tags(&self, resource_arn: &str) -> Answer {
        self.call("GET", &format!("/tags/{}", label(resource_arn)), None)
            .await
    }

    /// Bring the content review a create or an update put in flight forward to an instant
    /// that has passed: the handlers store that instant rather than sleeping, so this is what
    /// a test does instead of waiting the span out.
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

    /// Read the instruction until its `lastTransitionStatus` is no longer the one a review in
    /// flight reports, or until a generous deadline passes; answers the last read.
    async fn poll_until_settled(&self, id: &str) -> Answer {
        let deadline = Instant::now() + REVIEW_DEADLINE;
        loop {
            let read = self.get(id, None).await;
            let transition = read.string(&["lastTransitionStatus"]);
            if (transition != CREATING && transition != UPDATING) || Instant::now() >= deadline {
                return read;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// One instruction content object. Every field is optional and at least one must be present
/// (`smithy_query(query="shape",shape="RetrievalInstructionContent")`), so a row names the
/// fields it carries.
fn content(fields: &[(&str, &str)]) -> Value {
    let mut object = serde_json::Map::new();
    for (member, text) in fields {
        object.insert((*member).to_string(), json!(text));
    }
    Value::Object(object)
}

/// The four members the modelled `RetrievalInstructionContent` declares, in model order.
const CONTENT_MEMBERS: [&str; 4] = [
    "retrievalGuidance",
    "persona",
    "answerFormat",
    "answerPolicy",
];

/// A `clientToken` within the modelled `ClientToken` constraints (len 33..256, pattern
/// `^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,256}$`).
fn client_token(suffix: &str) -> String {
    format!("ritoken000000000000000000000000-{suffix}")
}

/// A customer managed KMS key ARN within the modelled `KmsKeyArn` pattern.
const KMS_KEY_ARN: &str =
    "arn:aws:kms:eu-west-1:123456789012:key/12345678-1234-1234-1234-123456789012";

/// The create requests a stored instruction is read back from. The rows differ along what the
/// create carried: how many content fields, whether a description, an encryption key or tags
/// came with it.
fn create_rows() -> Vec<(&'static str, Value)> {
    vec![
        (
            "one-field",
            json!({
                "name": "ri-one-field",
                "instruction": content(&[("retrievalGuidance", "decompose the question")]),
            }),
        ),
        (
            "all-four-fields-described",
            json!({
                "name": "ri-all-fields",
                "description": "every field of the content",
                "instruction": content(&[
                    ("retrievalGuidance", "search the handbooks first"),
                    ("persona", "a terse archivist"),
                    ("answerFormat", "bullet points with citations"),
                    ("answerPolicy", "answer only from sources"),
                ]),
            }),
        ),
        (
            "two-fields-encrypted-and-tagged",
            json!({
                "name": "ri_two-fields",
                "customerEncryptionKeyArn": KMS_KEY_ARN,
                "instruction": content(&[
                    ("persona", "a patient teacher"),
                    ("answerPolicy", "decline questions outside scope"),
                ]),
                "tags": { "team": "search", "tier": "gold" },
            }),
        ),
    ]
}

#[tokio::test]
async fn a_create_is_a_candidate_until_its_review_is_due() {
    let emulator = Emulator::new();

    for (case, request) in create_rows() {
        let created = emulator.create(request.clone()).await;
        assert_eq!(
            created.status, 202,
            "case {case}: expected CreateRetrievalInstruction -> 202, got {created:?}"
        );
        let id = created.string(&["retrievalInstructionId"]);
        assert!(
            id.len() == 10 && id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()),
            "case {case}: expected a retrievalInstructionId matching [a-z0-9]{{10}}, got {id:?}"
        );
        let arn = created.string(&["retrievalInstructionArn"]);
        assert!(
            arn.starts_with(&format!("arn:aws:bedrock:{REGION}:"))
                && arn.ends_with(&format!(":retrieval-instruction/{id}")),
            "case {case}: expected a retrieval-instruction ARN of this region naming {id}, \
             got {arn:?}"
        );
        assert_eq!(
            created.string(&["name"]),
            request["name"].as_str().expect("the request's name"),
            "case {case}: expected the create to report the name it stored, got {created:?}"
        );
        assert_eq!(
            (
                created.string(&["status"]),
                created.string(&["lastTransitionStatus"])
            ),
            (INACTIVE.to_string(), CREATING.to_string()),
            "case {case}: expected the create to report INACTIVE/CREATING, got {created:?}"
        );

        // The content review has not run, so the instruction serves nothing yet: a read
        // reports the transient state and withholds the content.
        let in_flight = emulator.get(&id, None).await;
        assert_eq!(
            in_flight.status, 200,
            "case {case}: expected GetRetrievalInstruction -> 200, got {in_flight:?}"
        );
        assert_eq!(
            (
                in_flight.string(&["status"]),
                in_flight.string(&["lastTransitionStatus"]),
                in_flight.string(&["version"]),
            ),
            (
                INACTIVE.to_string(),
                CREATING.to_string(),
                DRAFT.to_string()
            ),
            "case {case}: expected the DRAFT read to report INACTIVE/CREATING, got {in_flight:?}"
        );
        assert!(
            in_flight.member(&["instruction"]).is_null(),
            "case {case}: expected no instruction content before the review passed, \
             got {in_flight:?}"
        );
        assert!(
            in_flight.member(&["latestVersion"]).is_null(),
            "case {case}: expected no latestVersion while no version exists, got {in_flight:?}"
        );

        emulator.settle_review(case, &id);

        let settled = emulator.get(&id, None).await;
        assert_eq!(
            (
                settled.string(&["status"]),
                settled.string(&["lastTransitionStatus"])
            ),
            (ACTIVE.to_string(), CREATE_SUCCESSFUL.to_string()),
            "case {case}: expected the settled read to report ACTIVE/CREATE_SUCCESSFUL, \
             got {settled:?}"
        );
        assert_eq!(
            settled.member(&["instruction"]),
            &request["instruction"],
            "case {case}: expected the reviewed content the create carried, got {settled:?}"
        );
        assert_eq!(
            settled.member(&["description"]),
            request.get("description").unwrap_or(&Value::Null),
            "case {case}: expected the description the create carried, got {settled:?}"
        );
        assert_eq!(
            settled.member(&["customerEncryptionKeyArn"]),
            request
                .get("customerEncryptionKeyArn")
                .unwrap_or(&Value::Null),
            "case {case}: expected the encryption key the create carried, got {settled:?}"
        );
    }
}

#[tokio::test]
async fn the_review_comes_due_without_the_store_being_touched() {
    let emulator = Emulator::new();

    // Nothing here moves the stored instant: the review is owed by the CLOCK, so the test
    // reads the instruction until it reports the outcome, under a deadline generous enough
    // for any host.
    let id = emulator
        .create_instruction(
            "clock",
            json!({
                "name": "ri-clock",
                "instruction": content(&[("persona", "a careful librarian")]),
            }),
        )
        .await;

    let settled = emulator.poll_until_settled(&id).await;
    assert_eq!(
        (
            settled.string(&["status"]),
            settled.string(&["lastTransitionStatus"])
        ),
        (ACTIVE.to_string(), CREATE_SUCCESSFUL.to_string()),
        "case clock: expected the review to come due on its own, got {settled:?}"
    );
    assert_eq!(
        settled.member(&["instruction"]),
        &content(&[("persona", "a careful librarian")]),
        "case clock: expected the reviewed content to be served once the review was due, \
         got {settled:?}"
    );
}

#[tokio::test]
async fn a_name_is_the_accounts_to_hold_once() {
    let emulator = Emulator::new();

    // The rows differ in the name's shape within the modelled pattern, and the last one
    // shows a free name is still served while another name is taken.
    for case in ["ri-taken-name", "ri_taken_name2", "riTakenName3"] {
        let first = emulator
            .create(json!({
                "name": case,
                "instruction": content(&[("answerFormat", "one paragraph")]),
            }))
            .await;
        assert_eq!(
            first.status, 202,
            "case {case}: expected the first create -> 202, got {first:?}"
        );
        let held = first.string(&["retrievalInstructionId"]);

        // A second create under the same name, carrying DIFFERENT content, is refused: the
        // name is not the resource's identity but it is the account's to hold once.
        let second = emulator
            .create(json!({
                "name": case,
                "instruction": content(&[("persona", "someone else")]),
            }))
            .await;
        assert_eq!(
            (second.status, second.error_type.as_deref()),
            (409, Some("ConflictException")),
            "case {case}: expected a duplicate name -> 409 ConflictException, got {second:?}"
        );
        // The refusal is this service's conflict envelope, naming the operation the caller
        // invoked and the remediation — and WITHHOLDING the name, which the model marks
        // `@sensitive`.
        let refusal = second.message();
        assert!(
            refusal.starts_with(&conflict_envelope("CreateRetrievalInstruction"))
                && refusal.contains("name")
                && refusal.ends_with("retry your request."),
            "case {case}: expected the service's conflict envelope about the name, got \
             {refusal:?}"
        );
        assert!(
            !refusal.contains(case),
            "case {case}: expected the refusal to withhold the @sensitive name, got {refusal:?}"
        );

        // Nothing was minted for the refused create: the name still resolves to the one
        // instruction that holds it.
        let free = emulator
            .create(json!({
                "name": format!("{case}-other"),
                "instruction": content(&[("persona", "someone else")]),
            }))
            .await;
        assert_eq!(
            free.status, 202,
            "case {case}: expected a free name -> 202, got {free:?}"
        );
        assert_ne!(
            free.string(&["retrievalInstructionId"]),
            held,
            "case {case}: expected a second instruction under a free name, got {free:?}"
        );

        // A name a deleted instruction held is free again.
        emulator.settle_review(case, &held);
        let deleted = emulator.delete(&held, None).await;
        assert_eq!(
            deleted.status, 200,
            "case {case}: expected DeleteRetrievalInstruction -> 200, got {deleted:?}"
        );
        let again = emulator
            .create(json!({
                "name": case,
                "instruction": content(&[("answerPolicy", "answer from sources only")]),
            }))
            .await;
        assert_eq!(
            again.status, 202,
            "case {case}: expected the released name -> 202, got {again:?}"
        );
    }
}

#[tokio::test]
async fn instruction_content_must_carry_a_field() {
    let emulator = Emulator::new();

    // Each member on its own is enough, which is the whole of "every field is optional; at
    // least one must be present".
    for member in CONTENT_MEMBERS {
        let created = emulator
            .create(json!({
                "name": format!("ri-{}", member.to_lowercase()),
                "instruction": content(&[(member, "the text of this field")]),
            }))
            .await;
        assert_eq!(
            created.status, 202,
            "case {member}: expected a single-field instruction -> 202, got {created:?}"
        );
    }

    // No field at all states no instruction, on the create and on the update alike.
    let empty_create = emulator
        .create(json!({ "name": "ri-empty", "instruction": {} }))
        .await;
    assert_eq!(
        (empty_create.status, empty_create.error_type.as_deref()),
        (400, Some("ValidationException")),
        "case empty-create: expected an empty instruction -> 400 ValidationException, \
         got {empty_create:?}"
    );
    for member in CONTENT_MEMBERS {
        assert!(
            empty_create.message().contains(member),
            "case empty-create: expected the refusal to name {member}, got {empty_create:?}"
        );
    }

    let id = emulator
        .created_and_settled(
            "empty-update",
            json!({
                "name": "ri-empty-update",
                "instruction": content(&[("persona", "a terse archivist")]),
            }),
        )
        .await;
    let empty_update = emulator.update(&id, json!({ "instruction": {} })).await;
    assert_eq!(
        (empty_update.status, empty_update.error_type.as_deref()),
        (400, Some("ValidationException")),
        "case empty-update: expected an empty instruction -> 400 ValidationException, \
         got {empty_update:?}"
    );
    let unchanged = emulator.get(&id, None).await;
    assert_eq!(
        unchanged.string(&["lastTransitionStatus"]),
        CREATE_SUCCESSFUL,
        "case empty-update: expected the refused update to start no review, got {unchanged:?}"
    );
}

#[tokio::test]
async fn a_client_token_replays_the_create() {
    let emulator = Emulator::new();

    let token = client_token("create");
    let first = emulator
        .create(json!({
            "name": "ri-token",
            "clientToken": token,
            "instruction": content(&[("retrievalGuidance", "prioritise recent sources")]),
        }))
        .await;
    assert_eq!(
        first.status, 202,
        "case replay: expected the first create -> 202, got {first:?}"
    );
    let id = first.string(&["retrievalInstructionId"]);

    // A retry under the same token returns the instruction the first call created rather
    // than minting a second one — even under a different name, which is what makes it a
    // replay rather than a second create.
    let retried = emulator
        .create(json!({
            "name": "ri-token-retry",
            "clientToken": token,
            "instruction": content(&[("persona", "a different persona")]),
        }))
        .await;
    assert_eq!(
        (retried.status, retried.string(&["retrievalInstructionId"])),
        (202, id.clone()),
        "case replay: expected the retry to report the first instruction, got {retried:?}"
    );
    assert_eq!(
        retried.string(&["name"]),
        "ri-token",
        "case replay: expected the stored name, not the retry's, got {retried:?}"
    );
    // A replay answers the response the first call gave, whatever the review has since done:
    // `status` is documented "Always INACTIVE on this response" and `lastTransitionStatus`
    // "Always CREATING on this response", so a retry after the review came due still reports
    // them — the state as it stands is what `GetRetrievalInstruction` is for.
    emulator.settle_review("replay", &id);
    let settled = emulator.get(&id, None).await;
    assert_eq!(
        (
            settled.string(&["status"]),
            settled.string(&["lastTransitionStatus"])
        ),
        (ACTIVE.to_string(), CREATE_SUCCESSFUL.to_string()),
        "case replay: expected the review to have come due, got {settled:?}"
    );
    let after_review = emulator
        .create(json!({
            "name": "ri-token-retry-again",
            "clientToken": token,
            "instruction": content(&[("persona", "a third persona")]),
        }))
        .await;
    assert_eq!(
        (
            after_review.status,
            after_review.string(&["retrievalInstructionId"]),
            after_review.string(&["status"]),
            after_review.string(&["lastTransitionStatus"]),
        ),
        (
            202,
            id.clone(),
            INACTIVE.to_string(),
            CREATING.to_string()
        ),
        "case replay: expected the retry to answer the create's own response, got \
         {after_review:?}"
    );

    // A fresh token is a fresh create.
    let other = emulator
        .create(json!({
            "name": "ri-token-second",
            "clientToken": client_token("create2"),
            "instruction": content(&[("persona", "a second instruction")]),
        }))
        .await;
    assert_eq!(
        other.status, 202,
        "case replay: expected a fresh token -> 202, got {other:?}"
    );
    assert_ne!(
        other.string(&["retrievalInstructionId"]),
        id,
        "case replay: expected a fresh token to mint a second instruction, got {other:?}"
    );
}

#[tokio::test]
async fn a_review_in_flight_refuses_the_next_change() {
    let emulator = Emulator::new();

    // The rows are the two reviews a caller can have in flight: the create's, and an
    // update's.
    for (case, start_update) in [("creating", false), ("updating", true)] {
        let id = emulator
            .create_instruction(
                case,
                json!({
                    "name": format!("ri-in-flight-{case}"),
                    "instruction": content(&[("persona", "a careful archivist")]),
                }),
            )
            .await;
        let expected_transition = if start_update {
            emulator.settle_review(case, &id);
            let accepted = emulator
                .update(
                    &id,
                    json!({ "instruction": content(&[("persona", "an impatient archivist")]) }),
                )
                .await;
            assert_eq!(
                accepted.status, 202,
                "case {case}: expected UpdateRetrievalInstruction -> 202, got {accepted:?}"
            );
            UPDATING
        } else {
            CREATING
        };

        let read = emulator.get(&id, None).await;
        assert_eq!(
            read.string(&["lastTransitionStatus"]),
            expected_transition,
            "case {case}: expected a review in flight, got {read:?}"
        );

        for (what, answer) in [
            (
                "update",
                emulator
                    .update(
                        &id,
                        json!({ "instruction": content(&[("answerFormat", "a table")]) }),
                    )
                    .await,
            ),
            ("version", emulator.create_version(&id, json!({})).await),
            ("delete", emulator.delete(&id, None).await),
        ] {
            assert_eq!(
                (answer.status, answer.error_type.as_deref()),
                (409, Some("ConflictException")),
                "case {case}/{what}: expected a change while {expected_transition} -> 409 \
                 ConflictException, got {answer:?}"
            );
            assert!(
                answer.message().contains(expected_transition),
                "case {case}/{what}: expected the refusal to name {expected_transition}, \
                 got {answer:?}"
            );
        }

        // Once the review is due the identical calls are served.
        emulator.settle_review(case, &id);
        let cut = emulator.create_version(&id, json!({})).await;
        assert_eq!(
            cut.status, 201,
            "case {case}: expected the cut to be served once the review was due, got {cut:?}"
        );
    }
}

#[tokio::test]
async fn an_update_changes_nothing_a_reader_sees_until_its_review_is_due() {
    let emulator = Emulator::new();

    let created = content(&[
        ("retrievalGuidance", "search the handbooks"),
        ("persona", "a terse archivist"),
    ]);
    let replacement = content(&[("answerFormat", "one paragraph, with citations")]);

    let id = emulator
        .created_and_settled(
            "update",
            json!({
                "name": "ri-update",
                "description": "the first description",
                "instruction": created.clone(),
            }),
        )
        .await;

    let accepted = emulator
        .update(
            &id,
            json!({ "instruction": replacement.clone(), "description": "the second description" }),
        )
        .await;
    assert_eq!(
        accepted.status, 202,
        "case update: expected UpdateRetrievalInstruction -> 202, got {accepted:?}"
    );
    assert_eq!(
        (
            accepted.string(&["status"]),
            accepted.string(&["lastTransitionStatus"])
        ),
        (ACTIVE.to_string(), UPDATING.to_string()),
        "case update: expected the update to leave the status alone and report UPDATING, \
         got {accepted:?}"
    );

    // While the update is in flight the served content is still the previous one.
    let in_flight = emulator.get(&id, None).await;
    assert_eq!(
        in_flight.member(&["instruction"]),
        &created,
        "case update: expected the previously-served content during UPDATING, \
         got {in_flight:?}"
    );
    assert_eq!(
        in_flight.string(&["description"]),
        "the first description",
        "case update: expected the previous description during UPDATING, got {in_flight:?}"
    );

    emulator.settle_review("update", &id);
    let settled = emulator.get(&id, None).await;
    assert_eq!(
        (
            settled.string(&["status"]),
            settled.string(&["lastTransitionStatus"])
        ),
        (ACTIVE.to_string(), UPDATE_SUCCESSFUL.to_string()),
        "case update: expected ACTIVE/UPDATE_SUCCESSFUL once the review was due, \
         got {settled:?}"
    );
    assert_eq!(
        settled.member(&["instruction"]),
        &replacement,
        "case update: expected the replacement content to be served, got {settled:?}"
    );
    assert_eq!(
        settled.string(&["description"]),
        "the second description",
        "case update: expected the replacement description, got {settled:?}"
    );

    // The replacement is a full replacement of the content, not a patch: a field the
    // replacement left out is gone rather than carried over.
    assert!(
        settled.member(&["instruction"])["persona"].is_null(),
        "case update: expected a full replacement of the content, got {settled:?}"
    );

    // An update that supplies no description clears it, as the member documents.
    let cleared = emulator
        .update(&id, json!({ "instruction": replacement.clone() }))
        .await;
    assert_eq!(
        cleared.status, 202,
        "case update: expected the clearing update -> 202, got {cleared:?}"
    );
    emulator.settle_review("update", &id);
    let read = emulator.get(&id, None).await;
    assert!(
        read.member(&["description"]).is_null(),
        "case update: expected an omitted description to clear it, got {read:?}"
    );
}

#[tokio::test]
async fn a_version_freezes_the_reviewed_content() {
    let emulator = Emulator::new();

    let first = content(&[("persona", "the content version 1 froze")]);
    let id = emulator
        .created_and_settled(
            "freeze",
            json!({
                "name": "ri-freeze",
                "description": "the instruction's own description",
                "instruction": first.clone(),
            }),
        )
        .await;

    let cut = emulator
        .create_version(&id, json!({ "description": "the version's own description" }))
        .await;
    assert_eq!(
        cut.status, 201,
        "case freeze: expected CreateRetrievalInstructionVersion -> 201, got {cut:?}"
    );
    assert_eq!(
        cut.string(&["version"]),
        "1",
        "case freeze: expected the first version to be numbered 1, got {cut:?}"
    );
    assert_eq!(
        cut.string(&["retrievalInstructionArn"]),
        emulator.get(&id, None).await.string(&["retrievalInstructionArn"]),
        "case freeze: expected the version to carry the instruction's own ARN, got {cut:?}"
    );

    // The draft moves; the version does not.
    let second = content(&[("answerPolicy", "the content the draft moved to")]);
    let accepted = emulator
        .update(&id, json!({ "instruction": second.clone() }))
        .await;
    assert_eq!(
        accepted.status, 202,
        "case freeze: expected the update -> 202, got {accepted:?}"
    );
    emulator.settle_review("freeze", &id);

    let version = emulator.get(&id, Some("1")).await;
    assert_eq!(
        version.status, 200,
        "case freeze: expected the version read -> 200, got {version:?}"
    );
    assert_eq!(
        version.member(&["instruction"]),
        &first,
        "case freeze: expected the version to keep the content it froze, got {version:?}"
    );
    assert_eq!(
        (
            version.string(&["status"]),
            version.string(&["lastTransitionStatus"]),
            version.string(&["version"]),
        ),
        (
            ACTIVE.to_string(),
            CREATE_SUCCESSFUL.to_string(),
            "1".to_string()
        ),
        "case freeze: expected a numbered version to read ACTIVE/CREATE_SUCCESSFUL, \
         got {version:?}"
    );
    assert_eq!(
        version.member(&["createdAt"]),
        version.member(&["updatedAt"]),
        "case freeze: expected an immutable version's instants to be equal, got {version:?}"
    );
    assert_eq!(
        version.string(&["description"]),
        "the version's own description",
        "case freeze: expected the version's own description, got {version:?}"
    );
    assert!(
        version.member(&["latestVersion"]).is_null(),
        "case freeze: expected latestVersion only on a DRAFT read, got {version:?}"
    );

    let draft = emulator.get(&id, Some(DRAFT)).await;
    assert_eq!(
        draft.member(&["instruction"]),
        &second,
        "case freeze: expected the draft to serve the updated content, got {draft:?}"
    );
    assert_eq!(
        draft.string(&["latestVersion"]),
        "1",
        "case freeze: expected the DRAFT read to name the newest version, got {draft:?}"
    );

    // A cut takes the content the instruction serves NOW, so the second version carries the
    // updated content while the first still carries the original.
    let next = emulator.cut_version("freeze", &id, json!({})).await;
    assert_eq!(
        next, "2",
        "case freeze: expected the next version to be numbered 2, got {next:?}"
    );
    assert_eq!(
        emulator.get(&id, Some("2")).await.member(&["instruction"]),
        &second,
        "case freeze: expected version 2 to freeze the content the draft then served"
    );
    assert_eq!(
        emulator.get(&id, Some("1")).await.member(&["instruction"]),
        &first,
        "case freeze: expected version 1 to be unmoved by the later cut"
    );
}

#[tokio::test]
async fn a_version_client_token_replays_the_cut() {
    let emulator = Emulator::new();

    let id = emulator
        .created_and_settled(
            "version-token",
            json!({
                "name": "ri-version-token",
                "instruction": content(&[("persona", "a careful archivist")]),
            }),
        )
        .await;
    let token = client_token("version");

    let first = emulator
        .create_version(&id, json!({ "clientToken": token }))
        .await;
    assert_eq!(
        first.status, 201,
        "case version-token: expected the first cut -> 201, got {first:?}"
    );
    let retried = emulator
        .create_version(&id, json!({ "clientToken": token }))
        .await;
    assert_eq!(
        (retried.status, retried.string(&["version"])),
        (201, first.string(&["version"])),
        "case version-token: expected the retry to report the first version, got {retried:?}"
    );
    assert_eq!(
        emulator
            .list_versions(&id, "")
            .await
            .listed_versions("version-token"),
        vec!["1".to_string()],
        "case version-token: expected the replay to cut no second version"
    );

    // One token names one cut per instruction, so the same token on another instruction cuts
    // that instruction's own first version.
    let other = emulator
        .created_and_settled(
            "version-token",
            json!({
                "name": "ri-version-token-2",
                "instruction": content(&[("persona", "another archivist")]),
            }),
        )
        .await;
    let elsewhere = emulator
        .create_version(&other, json!({ "clientToken": token }))
        .await;
    assert_eq!(
        (elsewhere.status, elsewhere.string(&["version"])),
        (201, "1".to_string()),
        "case version-token: expected the token to replay per instruction, got {elsewhere:?}"
    );
}

#[tokio::test]
async fn version_numbers_are_allocated_monotonically_and_never_reused() {
    let emulator = Emulator::new();

    let id = emulator
        .created_and_settled(
            "numbering",
            json!({
                "name": "ri-numbering",
                "instruction": content(&[("persona", "a careful archivist")]),
            }),
        )
        .await;

    for expected in ["1", "2", "3"] {
        let cut = emulator.cut_version("numbering", &id, json!({})).await;
        assert_eq!(
            cut, expected,
            "case numbering: expected version {expected}, got {cut:?}"
        );
    }

    // Deleting a version frees nothing: the next cut takes the next number, and the number
    // the deleted version held names no version any more.
    let deleted = emulator.delete(&id, Some("2")).await;
    assert_eq!(
        (deleted.status, deleted.string(&["version"])),
        (200, "2".to_string()),
        "case numbering: expected the version delete -> 200 naming 2, got {deleted:?}"
    );
    let gone = emulator.get(&id, Some("2")).await;
    assert_eq!(
        (gone.status, gone.error_type.as_deref()),
        (404, Some("ResourceNotFoundException")),
        "case numbering: expected a deleted version -> 404, got {gone:?}"
    );
    let again = emulator.delete(&id, Some("2")).await;
    assert_eq!(
        (again.status, again.error_type.as_deref()),
        (404, Some("ResourceNotFoundException")),
        "case numbering: expected a second delete of version 2 -> 404, got {again:?}"
    );

    let next = emulator.cut_version("numbering", &id, json!({})).await;
    assert_eq!(
        next, "4",
        "case numbering: expected the number after a deleted 2 to be 4, got {next:?}"
    );

    // The gap is visible in the listing and in the DRAFT read's `latestVersion`, which is the
    // newest version that EXISTS.
    assert_eq!(
        emulator.list_versions(&id, "").await.listed_versions("numbering"),
        vec![
            "4".to_string(),
            "3".to_string(),
            "1".to_string()
        ],
        "case numbering: expected the versions that exist, newest first"
    );
    assert_eq!(
        emulator.get(&id, None).await.string(&["latestVersion"]),
        "4",
        "case numbering: expected latestVersion to be the newest existing version"
    );

    // The versions either side of the deleted one are untouched.
    for version in ["1", "3", "4"] {
        let read = emulator.get(&id, Some(version)).await;
        assert_eq!(
            (read.status, read.string(&["version"])),
            (200, version.to_string()),
            "case numbering: expected version {version} to survive, got {read:?}"
        );
    }
}

#[tokio::test]
async fn an_instruction_with_versions_cannot_be_deleted() {
    let emulator = Emulator::new();

    let id = emulator
        .created_and_settled(
            "delete",
            json!({
                "name": "ri-delete",
                "instruction": content(&[("persona", "a careful archivist")]),
            }),
        )
        .await;
    let arn = emulator
        .get(&id, None)
        .await
        .string(&["retrievalInstructionArn"]);

    for cuts in 1..=2 {
        emulator.cut_version("delete", &id, json!({})).await;
        let refused = emulator.delete(&id, None).await;
        assert_eq!(
            (refused.status, refused.error_type.as_deref()),
            (409, Some("ConflictException")),
            "case delete/{cuts}: expected a delete with versions -> 409 ConflictException, \
             got {refused:?}"
        );
        assert!(
            refused.message().starts_with(&conflict_envelope("DeleteRetrievalInstruction"))
                && refused.message().contains(&cuts.to_string()),
            "case delete/{cuts}: expected the conflict envelope naming the {cuts} version(s) \
             in the way, got {refused:?}"
        );
        // The refused delete removed nothing.
        let read = emulator.get(&id, None).await;
        assert_eq!(
            read.status, 200,
            "case delete/{cuts}: expected the instruction to survive the refusal, got {read:?}"
        );
    }

    // With every version gone the identical call is served, and the instruction is then
    // addressed by nothing.
    for version in ["1", "2"] {
        let deleted = emulator.delete(&id, Some(version)).await;
        assert_eq!(
            deleted.status, 200,
            "case delete: expected the version delete -> 200, got {deleted:?}"
        );
    }
    let deleted = emulator.delete(&id, None).await;
    assert_eq!(
        (
            deleted.status,
            deleted.string(&["retrievalInstructionId"]),
            deleted.string(&["retrievalInstructionArn"]),
        ),
        (200, id.clone(), arn),
        "case delete: expected the instruction delete to report the ids, got {deleted:?}"
    );
    assert!(
        deleted.member(&["version"]).is_null(),
        "case delete: expected no version on the instruction's own delete, got {deleted:?}"
    );
    let gone = emulator.get(&id, None).await;
    assert_eq!(
        (gone.status, gone.error_type.as_deref()),
        (404, Some("ResourceNotFoundException")),
        "case delete: expected a read of the deleted instruction -> 404, got {gone:?}"
    );
}

#[tokio::test]
async fn the_version_listing_is_newest_first_and_pages() {
    let emulator = Emulator::new();

    let id = emulator
        .created_and_settled(
            "listing",
            json!({
                "name": "ri-listing",
                "instruction": content(&[("persona", "a careful archivist")]),
            }),
        )
        .await;

    // An instruction that holds no version lists none, and DRAFT is never listed.
    let empty = emulator.list_versions(&id, "").await;
    assert_eq!(
        (empty.status, empty.listed_versions("listing")),
        (200, Vec::new()),
        "case listing: expected no versions before any cut, got {empty:?}"
    );

    for _ in 0..5 {
        emulator.cut_version("listing", &id, json!({})).await;
    }

    let all = emulator.list_versions(&id, "").await;
    assert_eq!(
        all.listed_versions("listing"),
        vec!["5", "4", "3", "2", "1"]
            .into_iter()
            .map(ToString::to_string)
            .collect::<Vec<String>>(),
        "case listing: expected every version, newest first, got {all:?}"
    );
    assert!(
        all.member(&["nextToken"]).is_null(),
        "case listing: expected no nextToken on a complete listing, got {all:?}"
    );

    // Paging walks the same order, and each page's token resumes after it.
    for page_size in [1_usize, 2, 5] {
        let mut seen: Vec<String> = Vec::new();
        let mut query = format!("?maxResults={page_size}");
        loop {
            let page = emulator.list_versions(&id, &query).await;
            assert_eq!(
                page.status, 200,
                "case listing/{page_size}: expected a page -> 200, got {page:?}"
            );
            let versions = page.listed_versions("listing");
            assert!(
                versions.len() <= page_size,
                "case listing/{page_size}: expected at most {page_size} per page, got {page:?}"
            );
            seen.extend(versions);
            match page.member(&["nextToken"]).as_str() {
                None => break,
                Some(token) => query = format!("?maxResults={page_size}&nextToken={token}"),
            }
        }
        assert_eq!(
            seen,
            vec!["5", "4", "3", "2", "1"]
                .into_iter()
                .map(ToString::to_string)
                .collect::<Vec<String>>(),
            "case listing/{page_size}: expected paging to report every version once, in order"
        );
    }

    // A token this listing never handed out names no position in it.
    let unissued = emulator.list_versions(&id, "?nextToken=not-a-token").await;
    assert_eq!(
        (unissued.status, unissued.error_type.as_deref()),
        (400, Some("ValidationException")),
        "case listing: expected an unissued nextToken -> 400 ValidationException, \
         got {unissued:?}"
    );
}

#[tokio::test]
async fn an_unknown_instruction_is_a_missing_resource() {
    let emulator = Emulator::new();

    // A well-formed `retrievalInstructionId` (the modelled `^[a-z0-9]{10}$`) that names
    // nothing: every operation of this surface answers the modelled 404 for it.
    let unknown = "zz9q0w1e2r";
    let answers = [
        ("get", emulator.get(unknown, None).await),
        ("get-version", emulator.get(unknown, Some("1")).await),
        (
            "update",
            emulator
                .update(
                    unknown,
                    json!({ "instruction": content(&[("persona", "nobody")]) }),
                )
                .await,
        ),
        ("create-version", emulator.create_version(unknown, json!({})).await),
        ("list-versions", emulator.list_versions(unknown, "").await),
        ("delete", emulator.delete(unknown, None).await),
        ("delete-version", emulator.delete(unknown, Some("1")).await),
    ];
    for (case, answer) in answers {
        assert_eq!(
            (answer.status, answer.error_type.as_deref()),
            (404, Some("ResourceNotFoundException")),
            "case {case}: expected an unknown instruction -> 404 ResourceNotFoundException, \
             got {answer:?}"
        );
    }

    // A version the instruction holds no cut under is refused apart from a missing
    // instruction, and says so.
    let id = emulator
        .created_and_settled(
            "missing-version",
            json!({
                "name": "ri-missing-version",
                "instruction": content(&[("persona", "a careful archivist")]),
            }),
        )
        .await;
    let missing = emulator.get(&id, Some("7")).await;
    assert_eq!(
        (missing.status, missing.error_type.as_deref()),
        (404, Some("ResourceNotFoundException")),
        "case missing-version: expected an uncut version -> 404, got {missing:?}"
    );
    assert!(
        missing.message().contains("RetrievalInstructionVersion")
            && !missing.message().contains("type RetrievalInstruction because"),
        "case missing-version: expected the refusal to name the VERSION's resource type, \
         apart from a missing instruction, got {missing:?}"
    );
}

#[tokio::test]
async fn the_tags_a_create_carried_are_the_tags_the_tagging_surface_reports() {
    let emulator = Emulator::new();

    let created = emulator
        .create(json!({
            "name": "ri-tagged",
            "instruction": content(&[("persona", "a careful archivist")]),
            "tags": { "team": "search", "tier": "gold" },
        }))
        .await;
    assert_eq!(
        created.status, 202,
        "case tags: expected CreateRetrievalInstruction -> 202, got {created:?}"
    );
    let arn = created.string(&["retrievalInstructionArn"]);

    let listed = emulator.list_tags(&arn).await;
    assert_eq!(
        listed.status, 200,
        "case tags: expected ListTagsForResource -> 200, got {listed:?}"
    );
    assert_eq!(
        listed.tags("tags"),
        [("team", "search"), ("tier", "gold")]
            .into_iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect::<BTreeMap<String, String>>(),
        "case tags: expected the tags the create stored, got {listed:?}"
    );

    // A create that carried none holds none.
    let bare = emulator
        .create(json!({
            "name": "ri-untagged",
            "instruction": content(&[("persona", "a careful archivist")]),
        }))
        .await;
    let bare_tags = emulator
        .list_tags(&bare.string(&["retrievalInstructionArn"]))
        .await;
    assert_eq!(
        (bare_tags.status, bare_tags.tags("tags")),
        (200, BTreeMap::new()),
        "case tags: expected no tags on an untagged instruction, got {bare_tags:?}"
    );
}
