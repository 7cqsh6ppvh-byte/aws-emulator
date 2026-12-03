// SPDX-License-Identifier: CC0-1.0

//! The clause a refusal states for a constraint one of a LIST's ELEMENTS broke, driven
//! over this service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! The rule under test: a constraint declared on a list's ELEMENT shape is reported at the
//! LIST member the request carried — quoting the whole list as a list renders
//! (`[<element>, …]`) and stating the element shape's WHOLE declared set, nested inside
//! `Member must satisfy constraint: [ … ]` — rather than once per offending position. So
//! one offending list is ONE validation error, whichever of the element shape's bounds it
//! broke and however many of its elements broke one.
//!
//! The member this model declares such a list at is `UntagResource$tagKeys`, whose element
//! shape is `TagKey` (`@length` 1..128:
//! `smithy_query(query="shape",shape="TagKeyList,TagKey")`).
//!
//! The rows span what the rule generalises over: which end of the element bound is broken
//! (the maximum and the minimum), how far past it the element is, WHICH position in the
//! list offends (the first, a middle one, the last), how many of them offend, and how many
//! elements the list carries — plus the control rows: a list every element of which is
//! inside the bound is served, and the bounds themselves are admitted.
//!
//! The harness (`Emulator`, `error_code`) is the one `state_machine_lifecycle` builds;
//! `tests/all/main.rs` is this binary's crate root, so it is reached through
//! `crate::state_machine_lifecycle`.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{create_machine, error_code, Emulator, HELLO_DEFINITION};

/// The modelled bounds of `TagKey`, the element shape of `UntagResource$tagKeys`.
const MIN_TAG_KEY: usize = 1;
/// See [`MIN_TAG_KEY`].
const MAX_TAG_KEY: usize = 128;

/// The whole message a refusal of `keys` states: one clause, at the list member, quoting
/// the list the request carried and listing the element shape's declared set.
fn expected_message(keys: &[String]) -> String {
    format!(
        "1 validation error detected: Value '[{}]' at 'tagKeys' failed to satisfy constraint: \
         Member must satisfy constraint: [Member must have length less than or equal to \
         {MAX_TAG_KEY}, Member must have length greater than or equal to {MIN_TAG_KEY}]",
        keys.join(", ")
    )
}

/// A key of `characters` characters.
fn key(characters: usize) -> String {
    "k".repeat(characters)
}

/// A constraint one tag key broke is stated at the list, over the list the request sent.
#[tokio::test]
async fn a_tag_key_outside_its_bound_is_reported_at_the_list() {
    let emulator = Emulator::new();
    let machine = create_machine(&emulator, "tag-key-clause", HELLO_DEFINITION).await;

    // (case, the keys the request sends)
    let rows: Vec<(&str, Vec<String>)> = vec![
        ("one key one character past the maximum", vec![key(MAX_TAG_KEY + 1)]),
        ("one key far past the maximum", vec![key(MAX_TAG_KEY + 1_024)]),
        ("one key under the minimum", vec![String::new()]),
        (
            "the FIRST of three keys past the maximum",
            vec![key(MAX_TAG_KEY + 1), key(4), key(8)],
        ),
        (
            "a MIDDLE key past the maximum",
            vec![key(4), key(MAX_TAG_KEY + 1), key(8)],
        ),
        (
            "the LAST key under the minimum",
            vec![key(4), key(8), String::new()],
        ),
        (
            // TWO offending elements, and one clause: the member is named once however
            // many of its elements were reported.
            "two keys outside the bound at once",
            vec![key(MAX_TAG_KEY + 1), key(MAX_TAG_KEY + 2)],
        ),
        (
            "one offending key among the ends of the bound",
            vec![key(MIN_TAG_KEY), key(MAX_TAG_KEY), String::new()],
        ),
    ];

    for (case, keys) in rows {
        let expected = expected_message(&keys);
        let (status, answer) = emulator
            .call(
                "UntagResource",
                &json!({ "resourceArn": &machine, "tagKeys": &keys }),
            )
            .await;
        assert_eq!(
            (status, error_code(&answer).as_str(), answer.get("message").and_then(Value::as_str)),
            (400, "ValidationException", Some(expected.as_str())),
            "case {case:?}: expected {expected:?}, got {status} with {answer:?}"
        );
    }
}

/// Every element inside the bound is served, both ends of the bound included — which is
/// what makes the clause above about the bound rather than about untagging.
#[tokio::test]
async fn a_list_of_keys_inside_the_bound_is_served() {
    let emulator = Emulator::new();
    let machine = create_machine(&emulator, "tag-key-admitted", HELLO_DEFINITION).await;
    emulator
        .ok(
            "TagResource",
            &json!({
                "resourceArn": &machine,
                "tags": [
                    { "key": key(MIN_TAG_KEY), "value": "v" },
                    { "key": key(MAX_TAG_KEY), "value": "v" },
                ],
            }),
        )
        .await;

    for (case, keys) in [
        ("both ends of the element bound", vec![key(MIN_TAG_KEY), key(MAX_TAG_KEY)]),
        ("a key one inside the maximum", vec![key(MAX_TAG_KEY - 1)]),
    ] {
        let (status, answer) = emulator
            .call(
                "UntagResource",
                &json!({ "resourceArn": &machine, "tagKeys": &keys }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the keys inside the bound to be served, got {status} with \
             {answer:?}"
        );
    }

    let listed = emulator
        .ok("ListTagsForResource", &json!({ "resourceArn": &machine }))
        .await;
    let held = listed
        .get("tags")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        held.is_empty(),
        "expected both keys to have been removed, got {held:?}"
    );
}
