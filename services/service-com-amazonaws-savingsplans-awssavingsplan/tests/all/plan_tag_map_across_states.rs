// SPDX-License-Identifier: CC0-1.0

//! A plan's tag map is exactly the map its successful writes placed — in every
//! state the plan reaches, and only ever that map.
//!
//! `tags` targets `TagMap`, a `map<TagKey, TagValue>` whose key and value carry
//! no length, pattern or other trait (`smithy_query(query="shape",
//! shape="TagMap,TagKey,TagValue")`), and nothing in the model makes the service
//! a contributor to it. So the tag set a read reports is the account's own: every
//! key a successful write placed comes back spelled byte for byte with its
//! stored value — a key carrying the `aws:` prefix AWS reserves elsewhere
//! included — and NO key the writes never placed is ever reported, least of all
//! a reserved-prefix one the service would have to invent.
//!
//! What these suites add to the key-spelling rows in
//! [`crate::tag_key_round_trip`] and the write-sequence rows in
//! [`crate::zz_probe`] is the PLAN-STATE dimension: a purchase queued for the
//! future, one whose queued purchase was cancelled, one awaiting payment, one
//! returned and one whose term is over. A tag map belongs to the resource, not
//! to its lifecycle, so moving a plan between states neither drops a key nor
//! adds one — and an untagged plan reports an EMPTY map in every one of those
//! states, however often it is read.
//!
//! Everything goes through the same `MultiServiceRouter` the emulator boots,
//! reusing the harness in [`crate::savings_plans_lifecycle`].

use std::collections::BTreeMap;

use serde_json::{json, Value};
use service_com_amazonaws_savingsplans_awssavingsplan::state;

use crate::savings_plans_lifecycle::{text, Emulator, ONE_YEAR};

/// Now, in whole seconds since the epoch: what a `purchaseTime` carries.
fn now_seconds() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("a clock after 1970")
            .as_secs(),
    )
    .expect("a clock this century")
}

/// What the account does to the plan after its tags are settled, to bring it
/// into the state a row reads it in.
#[derive(Debug, Clone, Copy)]
enum ThenWhat {
    /// Nothing: the state the purchase itself put the plan in is the one read.
    Nothing,
    /// Cancel the queued purchase (`DeleteQueuedSavingsPlan`).
    Cancel,
    /// Return the plan (`ReturnSavingsPlan`).
    Return,
}

/// The tag map a reader reports, as `key -> value`.
fn reported(tags: &Value) -> BTreeMap<String, String> {
    tags.as_object()
        .map(|map| {
            map.iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        value.as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The key the PURCHASE carries, and the keys a later `TagResource` adds: the
/// two paths a tag reaches a plan by, exercised in every row. The reserved
/// prefixes are keys like any other — `TagKey` constrains nothing.
const PURCHASE_KEY: &str = "aws:tag:domain";
const PURCHASE_VALUE: &str = "payments";
const WRITTEN: [(&str, &str); 3] = [
    ("env", "prod"),
    ("aws:", "the bare reserved prefix"),
    ("AWS:Owner", "billing"),
];

/// (case, seconds from now the purchase is dated, what the account does next,
/// the state the plan is in when its tags are read.)
///
/// The rows span the states a plan can be in, which is what the rule
/// generalises over; each offset is the one the state machine reaches that state
/// from, so no row waits for a transition.
const STATES: [(&str, i64, ThenWhat, &str); 5] = [
    (
        "a purchase queued for tomorrow",
        86_400,
        ThenWhat::Nothing,
        state::STATE_QUEUED,
    ),
    (
        "a queued purchase the account cancelled",
        7 * 86_400,
        ThenWhat::Cancel,
        state::STATE_QUEUED_DELETED,
    ),
    (
        "a purchase dated now, payment not settled",
        0,
        ThenWhat::Nothing,
        state::STATE_PAYMENT_PENDING,
    ),
    (
        "a purchase the account returned",
        0,
        ThenWhat::Return,
        state::STATE_RETURNED,
    ),
    (
        "a purchase whose term is over",
        -2 * 365 * 86_400,
        ThenWhat::Nothing,
        state::STATE_RETIRED,
    ),
];

/// Buy a plan dated `offset` seconds from now, carrying `tags`, and answer with
/// its id and ARN.
async fn purchase(emulator: &Emulator, offering_id: &str, offset: i64, tags: Value) -> (String, String) {
    let savings_plan_id = emulator
        .purchase(json!({
            "savingsPlanOfferingId": offering_id,
            "commitment": "0.1",
            "purchaseTime": now_seconds() + offset,
            "tags": tags,
        }))
        .await;
    let arn = text(&emulator.plan(&savings_plan_id).await, "savingsPlanArn");
    (savings_plan_id, arn)
}

/// Drive the plan through `then_what`, asserting the call was accepted.
async fn drive(emulator: &Emulator, case: &str, savings_plan_id: &str, then_what: ThenWhat) {
    let operation = match then_what {
        ThenWhat::Nothing => return,
        ThenWhat::Cancel => "DeleteQueuedSavingsPlan",
        ThenWhat::Return => "ReturnSavingsPlan",
    };
    let answer = emulator
        .call(operation, json!({ "savingsPlanId": savings_plan_id }))
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: {operation} must be accepted, got {} {:?}",
        answer.status, answer.body
    );
}

#[tokio::test]
async fn a_plans_tag_map_is_the_writes_own_in_every_state() {
    let emulator = Emulator::new();
    let offering_id = text(
        &emulator.offering("Compute", "No Upfront", ONE_YEAR).await,
        "offeringId",
    );

    // Everything the two writes placed, which is what every reader must report.
    let mut want: BTreeMap<String, String> = WRITTEN
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect();
    want.insert(PURCHASE_KEY.to_string(), PURCHASE_VALUE.to_string());

    for (case, offset, then_what, expected_state) in STATES {
        let (savings_plan_id, arn) = purchase(
            &emulator,
            &offering_id,
            offset,
            json!({ PURCHASE_KEY: PURCHASE_VALUE }),
        )
        .await;

        let written = emulator
            .call(
                "TagResource",
                json!({
                    "resourceArn": arn,
                    "tags": WRITTEN
                        .iter()
                        .map(|(key, value)| ((*key).to_string(), json!(value)))
                        .collect::<serde_json::Map<String, Value>>(),
                }),
            )
            .await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: TagResource must accept every key, got {} {:?}",
            written.status, written.body
        );

        drive(&emulator, case, &savings_plan_id, then_what).await;

        let plan = emulator.plan(&savings_plan_id).await;
        let observed_state = text(&plan, "state");
        assert_eq!(
            observed_state, expected_state,
            "case {case:?}: expected the plan to be read in state {expected_state:?}, got \
             {observed_state:?}"
        );

        let listed = emulator
            .call("ListTagsForResource", json!({ "resourceArn": arn }))
            .await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: ListTagsForResource must answer the stored map, got {} {:?}",
            listed.status, listed.body
        );
        for (reader, tags) in [
            ("ListTagsForResource", reported(listed.get("tags"))),
            (
                "DescribeSavingsPlans",
                reported(plan.get("tags").unwrap_or(&Value::Null)),
            ),
        ] {
            assert_eq!(
                tags, want,
                "case {case:?} read through {reader} in state {expected_state:?}: expected \
                 exactly the map the writes placed {want:?}, got {tags:?}"
            );
        }
    }
}

/// A plan no write ever placed a tag on reports an EMPTY map — in every state,
/// and on every read.
///
/// This is the other half of the same rule: the tag set is the account's own, so
/// a key no caller wrote is not the service's to add, and a read reports the
/// stored map without becoming a write.
#[tokio::test]
async fn an_untagged_plan_reports_an_empty_tag_map_however_often_it_is_read() {
    let emulator = Emulator::new();
    let offering_id = text(
        &emulator.offering("Compute", "No Upfront", ONE_YEAR).await,
        "offeringId",
    );
    let empty: BTreeMap<String, String> = BTreeMap::new();

    for (case, offset, then_what, expected_state) in STATES {
        let (savings_plan_id, arn) =
            purchase(&emulator, &offering_id, offset, json!({})).await;
        drive(&emulator, case, &savings_plan_id, then_what).await;

        // Read twice: the second read sees what the first left behind, so a read
        // that invented or consumed a tag shows up here.
        for round in 1..=2 {
            let listed = emulator
                .call("ListTagsForResource", json!({ "resourceArn": arn }))
                .await;
            assert_eq!(
                listed.status, 200,
                "case {case:?} read {round}: expected 200, got {} {:?}",
                listed.status, listed.body
            );
            let plan = emulator.plan(&savings_plan_id).await;
            for (reader, tags) in [
                ("ListTagsForResource", reported(listed.get("tags"))),
                (
                    "DescribeSavingsPlans",
                    reported(plan.get("tags").unwrap_or(&Value::Null)),
                ),
            ] {
                assert_eq!(
                    tags, empty,
                    "case {case:?} read {round} through {reader} in state {expected_state:?}: a \
                     plan nothing tagged has an empty map, got {tags:?}"
                );
            }
        }
    }
}
