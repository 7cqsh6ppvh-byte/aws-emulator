// SPDX-License-Identifier: CC0-1.0

//! A read of a plan's tags reports EXACTLY the map its writes placed.
//!
//! `TagMap` constrains neither key nor value, so the stored tag set is the one
//! the account asked for: every key a successful write placed comes back spelled
//! byte for byte as supplied, a key a write removed is gone, and — the rule this
//! suite adds to the key-spelling ones in [`crate::tag_key_round_trip`] — NO key
//! the writes never placed is ever reported. A service that answered a read with
//! a tag of its own would be reporting state no caller asked for, which is the
//! same defect as dropping one.
//!
//! The rows are write SEQUENCES over one plan — the purchase's own tags, a write
//! that adds keys, a write that overwrites a value, a removal — each read back
//! through both `ListTagsForResource` and `DescribeSavingsPlans`, so neither
//! reader can drift from the stored map.
//!
//! Everything goes through the same `MultiServiceRouter` the emulator boots,
//! reusing the harness in [`crate::savings_plans_lifecycle`].

use std::collections::BTreeMap;

use serde_json::{json, Value};
use service_com_amazonaws_savingsplans_awssavingsplan::state;

use crate::savings_plans_lifecycle::{text, Emulator, ONE_YEAR};

/// One step of a write sequence.
enum Write {
    /// `TagResource` with these pairs.
    Tag(&'static [(&'static str, &'static str)]),
    /// `UntagResource` with these keys.
    Untag(&'static [&'static str]),
}

/// The tag map a reader reports for the plan, as `key -> value`.
fn reported(answer: &Value) -> BTreeMap<String, String> {
    answer
        .as_object()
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

/// One row of the table below: a write sequence over one plan and the tag map
/// every reader must report after it.
type TagCase = (
    &'static str,
    Value,
    &'static [Write],
    &'static [(&'static str, &'static str)],
);

#[tokio::test]
async fn a_read_reports_exactly_the_tag_map_the_writes_placed() {
    let emulator = Emulator::new();
    let offering = text(
        &emulator.offering("Compute", "No Upfront", ONE_YEAR).await,
        "offeringId",
    );

    // (case, the plan's own tags at purchase, the writes that follow, the map
    // every reader must then report).
    let cases: [TagCase; 6] = [
        (
            "a purchase that carries no tag at all",
            json!({}),
            &[],
            &[],
        ),
        (
            "the purchase's own tags and nothing since",
            json!({ "env": "prod", "owner": "billing" }),
            &[],
            &[("env", "prod"), ("owner", "billing")],
        ),
        (
            "a write that adds a key, including the prefix AWS reserves elsewhere",
            json!({ "env": "prod" }),
            &[Write::Tag(&[
                ("aws:tag:domain", "payments"),
                ("équipe", "coût"),
            ])],
            &[
                ("aws:tag:domain", "payments"),
                ("env", "prod"),
                ("équipe", "coût"),
            ],
        ),
        (
            "a write that overwrites a value",
            json!({ "env": "staging" }),
            &[Write::Tag(&[("env", "prod")])],
            &[("env", "prod")],
        ),
        (
            "a removal, which takes only the key it names",
            json!({ "env": "prod", "owner": "billing" }),
            &[Write::Untag(&["owner", "a key the plan never carried"])],
            &[("env", "prod")],
        ),
        (
            "a removal of the reserved-prefix key a write had placed",
            json!({}),
            &[
                Write::Tag(&[("aws:tag:domain", "payments"), ("env", "prod")]),
                Write::Untag(&["aws:tag:domain"]),
            ],
            &[("env", "prod")],
        ),
    ];

    for (case, purchase_tags, writes, expected) in cases {
        let savings_plan_id = emulator
            .purchase(json!({
                "savingsPlanOfferingId": offering,
                "commitment": "0.1",
                "tags": purchase_tags,
            }))
            .await;
        let arn = text(&emulator.plan(&savings_plan_id).await, "savingsPlanArn");
        for write in writes {
            let (operation, request) = match write {
                Write::Tag(pairs) => (
                    "TagResource",
                    json!({
                        "resourceArn": arn,
                        "tags": pairs
                            .iter()
                            .map(|(key, value)| ((*key).to_string(), json!(value)))
                            .collect::<serde_json::Map<String, Value>>(),
                    }),
                ),
                Write::Untag(keys) => (
                    "UntagResource",
                    json!({ "resourceArn": arn, "tagKeys": keys }),
                ),
            };
            let answer = emulator.call(operation, request.clone()).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: {operation} {request} must be accepted, got {} {:?}",
                answer.status, answer.body
            );
        }

        let want: BTreeMap<String, String> = expected
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        let listed = emulator
            .call("ListTagsForResource", json!({ "resourceArn": arn }))
            .await;
        let described = emulator.plan(&savings_plan_id).await;
        for (reader, tags) in [
            ("ListTagsForResource", reported(listed.get("tags"))),
            (
                "DescribeSavingsPlans",
                reported(described.get("tags").unwrap_or(&Value::Null)),
            ),
        ] {
            assert_eq!(
                tags, want,
                "case {case:?}: {reader} must report exactly the stored map — no key a write did \
                 not place and none it did — got {tags:?}"
            );
        }
    }
}

/// The write path keeps every key it accepts, so the only tag set a read can
/// report is one the writes built: a key the service would not keep has to be
/// REFUSED, with the write's own modelled `ValidationException` (400).
///
/// The rows sit on the bound the service enforces and one character past it, so
/// the refusal is the length rule's and nothing else is refused: the reserved
/// prefix, punctuation and non-ASCII keys are all accepted above.
#[tokio::test]
async fn a_tag_the_service_will_not_keep_is_refused_rather_than_dropped() {
    let emulator = Emulator::new();
    let offering = text(
        &emulator.offering("Compute", "No Upfront", ONE_YEAR).await,
        "offeringId",
    );
    let savings_plan_id = emulator
        .purchase(json!({
            "savingsPlanOfferingId": offering,
            "commitment": "0.1",
        }))
        .await;
    let arn = text(&emulator.plan(&savings_plan_id).await, "savingsPlanArn");

    // (case, key, value, the status TagResource must answer with). Each row uses
    // its own key, so a refusal is read against a key no earlier row stored.
    let cases: [(&str, String, String, u16); 4] = [
        (
            "the longest key the service accepts",
            "k".repeat(state::MAX_TAG_KEY_CHARS),
            "v".to_string(),
            200,
        ),
        (
            "one character past the key bound",
            "k".repeat(state::MAX_TAG_KEY_CHARS + 1),
            "v".to_string(),
            400,
        ),
        (
            "the longest value the service accepts",
            "longest-value".to_string(),
            "v".repeat(state::MAX_TAG_VALUE_CHARS),
            200,
        ),
        (
            "one character past the value bound",
            "over-long-value".to_string(),
            "v".repeat(state::MAX_TAG_VALUE_CHARS + 1),
            400,
        ),
    ];

    for (case, key, value, expected) in cases {
        let answer = emulator
            .call(
                "TagResource",
                json!({ "resourceArn": arn, "tags": { key.clone(): value.clone() } }),
            )
            .await;
        assert_eq!(
            answer.status, expected,
            "case {case:?}: expected {expected}, got {} {:?}",
            answer.status, answer.body
        );
        let listed_answer = emulator
            .call("ListTagsForResource", json!({ "resourceArn": arn }))
            .await;
        let listed = reported(listed_answer.get("tags"));
        let stored = listed.get(&key).cloned();
        if expected == 200 {
            assert_eq!(
                stored,
                Some(value.clone()),
                "case {case:?}: an accepted write is kept, got {stored:?}"
            );
        } else {
            assert_eq!(
                answer.code, "ValidationException",
                "case {case:?}: a refused write answers with the modelled error, got {:?}",
                answer.code
            );
            assert_eq!(
                stored, None,
                "case {case:?}: a refused write stores nothing, got {stored:?}"
            );
        }
    }
}
