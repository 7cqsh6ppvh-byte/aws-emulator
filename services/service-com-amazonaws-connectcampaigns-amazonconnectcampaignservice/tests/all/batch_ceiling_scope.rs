// SPDX-License-Identifier: CC0-1.0

//! WHAT the ceiling on a batch run-state read bounds, and what it does NOT, end to end over
//! HTTP.
//!
//! RULE under test: **the maximum this service enforces for a batch member bounds the SIZE
//! of the list the caller submitted and nothing else — a batch up to it is answered in full,
//! one entry per requested id in request order, with neither answer list held to the
//! narrower maximum the output's own documentation prints, while every ELEMENT of an
//! admitted batch is still held to its own modelled constraints and an element outside them
//! is refused HTTP 400 `ValidationException` naming that element's own position, however
//! many ids the batch names.**
//!
//! `tests/all/batch_size_ceiling.rs` pins WHERE that ceiling sits (the sizes answered and
//! the sizes refused, which for `GetCampaignStateBatch$campaignIds` is recorded behaviour —
//! the overlay model this operation's input is declared from, see
//! `smithy-model/LOCAL-ADDITIONS.md`). This suite pins its SCOPE: the two things a widened
//! list bound must not change.
//!
//! The rows span what the rule generalises over: on the answer side, the SIZE of the batch
//! (one past the size the member's documentation prints, a hundred, the ceiling) against how
//! many of its ids RESOLVE (all of them, none, every other one), so each of the two answer
//! lists in turn carries more entries than its own documented maximum; on the element side,
//! WHICH of an element's published constraints is broken (its pattern, its length maximum),
//! WHERE in the batch the broken element sits (first, middle, last) and, again, the SIZE of
//! the batch it sits in — beside the elements at the edge of those constraints, which are
//! admitted.

use serde_json::{json, Value};
use service_com_amazonaws_connectcampaigns_amazonconnectcampaignservice::ops::types::CAMPAIGN_STATE_VALUES;

use super::common::{call, router, Answer, Harness};

/// The region every case here signs for.
const REGION: &str = "us-east-1";

/// The Connect instance every campaign below is created for.
const INSTANCE: &str = "scope-instance";

/// The ids one batch state read may name, as the overlay model this operation's input is
/// declared from carries that member's `@length` maximum (`smithy-model/LOCAL-ADDITIONS.md`).
/// Written out here rather than read back out of the implementation, so this suite pins it.
const CAMPAIGN_IDS_CEILING: usize = 500;

/// The size the batch state read's own input documentation prints for its member, which is
/// not the maximum this service enforces.
const DOCUMENTED_SIZE: usize = 25;

/// The `@length` maximum the model prints for EACH of the two answer lists
/// (`smithy_query(query="shape", shape="GetCampaignStateBatchResponse")` — `@length(min 0,
/// max 25)` on `successfulRequests` and on `failedRequests`). It is a documented number and
/// not a bound the answer is held to: a batch of more ids than this is answered in full
/// rather than truncated or refused.
const DOCUMENTED_ANSWER_SIZE: usize = 25;

/// `CampaignId`'s published length maximum (`@length(min 0, max 256)`, from
/// `smithy_query(query="shape", shape="CampaignId")`), which every ELEMENT of a batch is
/// held to whatever the batch's size.
const MAX_CAMPAIGN_ID_LENGTH: usize = 256;

/// `CampaignId`'s published `@pattern` as a clause quotes it: the model's expression
/// (`^[\S]*$`) without the anchors a whole-value pattern is written with.
const CAMPAIGN_ID_EXPRESSION: &str = "[\\S]*";

/// The `GetCampaignStateBatchFailureCode` a requested id that names no campaign comes back
/// with (`smithy_query(query="shape", shape="GetCampaignStateBatchFailureCode")`).
const RESOURCE_NOT_FOUND: &str = "ResourceNotFound";

/// The sentence a request refused for ONE broken constraint is answered with: the envelope
/// around a clause naming the value half the class states, the member it sits at and the
/// requirement it broke. Written out here rather than read back out of the implementation, so
/// this suite pins the wording.
fn one_error(subject: &str, requirement: &str) -> String {
    format!("1 validation error detected: {subject} failed to satisfy constraint: {requirement}")
}

/// A minimal `CreateCampaign` body: every member the model marks required, and nothing else.
fn create_body(name: &str) -> Value {
    json!({
        "name": name,
        "connectInstanceId": INSTANCE,
        "dialerConfig": {"agentlessDialerConfig": {}},
        "outboundCallConfig": {"connectContactFlowId": "flow-1"},
    })
}

/// One campaign of [`INSTANCE`], handed back as its id.
async fn a_campaign(router: &Harness, name: &str) -> String {
    router.register_connect_instance(REGION, INSTANCE);
    let created = call(router, REGION, "PUT", "/campaigns", &create_body(name)).await;
    assert_eq!(
        created.status, 200,
        "setup \"create campaign {name}\": expected HTTP 200, got {} {}",
        created.status, created.body
    );
    created.body["id"]
        .as_str()
        .unwrap_or_else(|| panic!("setup \"create campaign {name}\": no id in {}", created.body))
        .to_string()
}

/// Ask for the run state of `ids` in one call.
async fn batch(router: &Harness, ids: &[String]) -> Answer {
    call(
        router,
        REGION,
        "POST",
        "/campaigns-state",
        &json!({"campaignIds": ids}),
    )
    .await
}

/// `count` ids no campaign is held under, each well formed under `CampaignId`.
fn absent_ids(count: usize) -> Vec<String> {
    (0..count).map(|index| format!("absent-{index}")).collect()
}

/// How many of a batch's ids name a stored campaign.
#[derive(Clone, Copy, Debug)]
enum Resolving {
    /// Every id of the batch, so the whole answer is `successfulRequests`.
    All,
    /// None of them, so the whole answer is `failedRequests`.
    None,
    /// Every other one, so the answer is split between the two lists.
    EveryOther,
}

impl Resolving {
    /// Whether the id at `index` of a batch names a stored campaign.
    fn resolves(self, index: usize) -> bool {
        match self {
            Self::All => true,
            Self::None => false,
            Self::EveryOther => index.is_multiple_of(2),
        }
    }
}

/// A batch of `size` ids, of which the ones [`Resolving`] names are drawn from the stored
/// campaigns `held` and the rest name nothing.
fn ids_for(held: &[String], size: usize, resolving: Resolving) -> Vec<String> {
    (0..size)
        .map(|index| {
            if resolving.resolves(index) {
                held[index % held.len()].clone()
            } else {
                format!("absent-{index}")
            }
        })
        .collect()
}

/// The entries of one of the answer's two lists, in the order served.
fn entries(answer: &Answer, member: &str) -> Vec<Value> {
    answer.body[member].as_array().cloned().unwrap_or_default()
}

/// The `campaignId` of every entry handed in, in order.
fn ids_of(entries: &[Value]) -> Vec<String> {
    entries
        .iter()
        .map(|entry| {
            entry["campaignId"]
                .as_str()
                .unwrap_or_else(|| panic!("expected a campaignId, got {entry}"))
                .to_string()
        })
        .collect()
}

/// The positions of a batch of `size` ids one broken element is placed at: the first, the
/// middle and the last, which for a batch of one are the same position.
fn positions(size: usize) -> Vec<usize> {
    let mut at = vec![0, size / 2, size - 1];
    at.dedup();
    at
}

#[tokio::test]
async fn every_requested_id_is_answered_past_the_documented_answer_size() {
    let router = router();
    let held = vec![
        a_campaign(&router, "scope-one").await,
        a_campaign(&router, "scope-two").await,
        a_campaign(&router, "scope-three").await,
    ];

    // Rows: the batch sizes past the size the member's documentation prints, against how
    // many of their ids resolve — so `successfulRequests` alone, `failedRequests` alone and
    // the two together each come back longer than the maximum the OUTPUT's documentation
    // prints for one list.
    for (case, size, resolving) in [
        (
            "every id resolves, one past the documented size",
            DOCUMENTED_SIZE + 1,
            Resolving::All,
        ),
        (
            "no id resolves, one past the documented size",
            DOCUMENTED_SIZE + 1,
            Resolving::None,
        ),
        ("every other id resolves, a hundred ids", 100, Resolving::EveryOther),
        (
            "every id resolves, at the ceiling",
            CAMPAIGN_IDS_CEILING,
            Resolving::All,
        ),
        (
            "no id resolves, at the ceiling",
            CAMPAIGN_IDS_CEILING,
            Resolving::None,
        ),
    ] {
        let ids = ids_for(&held, size, resolving);
        let answer = batch(&router, &ids).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: a batch up to the ceiling is answered, got {} {}",
            answer.status,
            answer.message()
        );

        let successful = entries(&answer, "successfulRequests");
        let failed = entries(&answer, "failedRequests");
        let expected_successful: Vec<String> =
            ids.iter().filter(|id| held.contains(id)).cloned().collect();
        let expected_failed: Vec<String> =
            ids.iter().filter(|id| !held.contains(id)).cloned().collect();
        assert_eq!(
            ids_of(&successful),
            expected_successful,
            "case {case:?}: expected every resolved id answered in request order"
        );
        assert_eq!(
            ids_of(&failed),
            expected_failed,
            "case {case:?}: expected every unresolved id answered in request order"
        );
        assert_eq!(
            successful.len() + failed.len(),
            ids.len(),
            "case {case:?}: expected one entry per requested id, got {} served and {} failed",
            successful.len(),
            failed.len()
        );
        // The answer is not held to the maximum its own documentation prints: the longer of
        // the two lists carries more entries than that number.
        assert!(
            successful.len().max(failed.len()) > DOCUMENTED_ANSWER_SIZE,
            "case {case:?}: expected an answer list longer than the documented \
             {DOCUMENTED_ANSWER_SIZE}, got {} served and {} failed",
            successful.len(),
            failed.len()
        );

        for entry in &successful {
            // The state is one of the values `CampaignState` carries, so a wrong-but-present
            // state fails the row rather than passing as "some string".
            assert!(
                entry["state"]
                    .as_str()
                    .is_some_and(|state| CAMPAIGN_STATE_VALUES.contains(&state)),
                "case {case:?}: expected a resolved id to carry one of the modelled run \
                 states {CAMPAIGN_STATE_VALUES:?}, got {entry}"
            );
        }
        for entry in &failed {
            let id = entry["campaignId"].as_str().unwrap_or_default();
            assert_eq!(
                entry["failureCode"].as_str(),
                Some(RESOURCE_NOT_FOUND),
                "case {case:?}: expected the per-id failure code, got {entry}"
            );
            assert_eq!(
                entry["failureReason"].as_str(),
                Some(format!("Campaign: {id} doesn't exist").as_str()),
                "case {case:?}: expected the per-id failure reason naming that id, got {entry}"
            );
        }
    }
}

#[tokio::test]
async fn an_element_outside_its_own_constraints_is_refused_whatever_the_batch_size() {
    let router = router();
    let held = a_campaign(&router, "scope-element").await;

    // Rows: each published constraint of a batch ELEMENT, broken one element at a time.
    let broken: Vec<(&str, String, String)> = vec![
        (
            "an id carrying whitespace",
            "not an id".to_string(),
            format!("Member must satisfy regular expression pattern: {CAMPAIGN_ID_EXPRESSION}"),
        ),
        (
            "an id one character past its length maximum",
            "x".repeat(MAX_CAMPAIGN_ID_LENGTH + 1),
            format!("Member must have length less than or equal to {MAX_CAMPAIGN_ID_LENGTH}"),
        ),
    ];

    for (broken_case, value, requirement) in &broken {
        // Rows: the batch sizes a broken element can sit in — one id, one past the size the
        // member's documentation prints, and the ceiling itself — and, in each, the first,
        // middle and last position.
        for size in [1, DOCUMENTED_SIZE + 1, CAMPAIGN_IDS_CEILING] {
            for position in positions(size) {
                let mut ids = absent_ids(size);
                ids[position] = value.clone();
                let case =
                    format!("{broken_case} at position {} of a batch of {size}", position + 1);
                let refused = batch(&router, &ids).await;
                assert_eq!(
                    refused.status, 400,
                    "case {case:?}: an element outside its constraints is refused, got {} {}",
                    refused.status,
                    refused.message()
                );
                assert!(
                    refused.error_code.ends_with("ValidationException"),
                    "case {case:?}: expected ValidationException, got {:?}",
                    refused.error_code
                );
                // The clause states the position the element sits at, 1-based, as the member
                // path — and no value. Which half a clause of THIS service states is
                // recorded behaviour of its own, asserted over the constraint classes in
                // `tests/all/input_constraint_refusals.rs`: a scalar member's own value is
                // never stated, whatever its type or the class it broke, and a COLLECTION
                // member's value is, because a list has a rendering of its own. An element
                // of a list is a scalar at its own path, so it takes the first of those two
                // forms; the list's own clause is the one that quotes a value, and the list
                // is inside its bounds in every row here.
                assert_eq!(
                    refused.message(),
                    one_error(
                        &format!("Value at 'campaignIds.{}.member'", position + 1),
                        requirement
                    ),
                    "case {case:?}: expected the clause to name that element's own position, \
                     got {}",
                    refused.message()
                );
                assert!(
                    refused.body.get("successfulRequests").is_none()
                        && refused.body.get("failedRequests").is_none(),
                    "case {case:?}: a refused batch answers no state at all, got {}",
                    refused.body
                );
            }
        }
    }

    // And an element AT the edge of those constraints is admitted, whatever the batch's
    // size: `CampaignId` publishes a minimum of zero and a maximum of 256, and its pattern
    // admits the empty string.
    for (case, value) in [
        (
            "an id at its length maximum",
            "x".repeat(MAX_CAMPAIGN_ID_LENGTH),
        ),
        ("an empty id", String::new()),
    ] {
        let mut ids = absent_ids(DOCUMENTED_SIZE + 1);
        ids[DOCUMENTED_SIZE] = value;
        let answer = batch(&router, &ids).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: an element inside its constraints is admitted, got {} {}",
            answer.status,
            answer.message()
        );
        assert_eq!(
            ids_of(&entries(&answer, "failedRequests")),
            ids,
            "case {case:?}: expected every requested id answered, got {}",
            answer.body
        );
    }

    // Nothing was spent on the refusals: the stored campaign still reads back.
    let after = batch(&router, std::slice::from_ref(&held)).await;
    assert_eq!(
        ids_of(&entries(&after, "successfulRequests")),
        vec![held],
        "case \"the stored campaign after every refusal\": expected it to read back, got {}",
        after.body
    );
}
