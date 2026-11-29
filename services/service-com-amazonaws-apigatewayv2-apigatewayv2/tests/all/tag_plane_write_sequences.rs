// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the ApiGatewayV2 tag plane driven as a SEQUENCE: a generated
//! run of `TagResource` and `UntagResource` calls on one resource, with the collection both
//! readers report checked after every step.
//!
//! Every case drives the real `restJson1` request path — `MultiServiceRouter::dispatch` over
//! a signed `http::Request` — so what is asserted is the wire behaviour a client sees.
//!
//! The rule these cases assert, one level above the recorded cases that filed the issue:
//!
//! > The tag collection a resource of this service carries is ONE collection, written by
//! > `TagResource` (`POST /v2/tags/{ResourceArn}`, add-or-update: each entry the request
//! > names takes the value it was sent with, every key it does not name keeps the value it
//! > had) and by `UntagResource` (`DELETE /v2/tags/{ResourceArn}`, which takes away exactly
//! > the `tagKeys` it names), and reported by `GetTags`
//! > (`GET /v2/tags/{ResourceArn}`) and by the resource's own reader. So after ANY sequence
//! > of those calls the collection both readers report is the fold of that sequence over the
//! > collection the resource was created with — never a stale value for a key a later write
//! > re-set, and never a collection missing a key a later write added. Both readers REPORT:
//! > reading the collection any number of times leaves it exactly as it was, so a client
//! > that polls for its own write sees the same answer on the first read and on the tenth.
//! > Each of the two writes answers with no content and states the length of it
//! > (`content-length: 0`).
//!
//! This is an INVARIANT (a fold is reproduced by the store, and a read is idempotent), so
//! the cases are generated rather than written out: [`generated_sequences`] draws
//! [`SEQUENCE_CASES`] sequences from [`SEQUENCE_SEED`], varying what the rule generalises
//! over — how many calls the sequence makes, whether each is a write or a removal, how many
//! entries or keys one call carries, whether a key is one the resource already carries (the
//! update half) or one it does not (the add half), the form of a key (ASCII, the separators
//! a tag key may contain, a non-ASCII key, a key at the published 128-character maximum) and
//! the length of a value (the modelled bounds and the recorded 256 characters). Nothing is
//! written to disk and the seed is fixed, so every machine runs the same cases and a failure
//! names the draw that produced it.
//!
//! The recorded units that filed the issue are draws of this space: a write of a
//! 128-character key paired with a 256-character value onto an api created with tags, and a
//! write that re-sets one carried key and adds one new key, each read back afterwards —
//! twice, in the second fixture's case.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call, call_reading_headers, emulator, REGION};
use crate::empty_answer_framing::{content_length, NO_CONTENT_LENGTH};
use crate::path_label::addressed;
use crate::resource_tag_removal::TAGS;

/// The seed the generated sequences are drawn with — the 32 bytes the generator's ChaCha
/// algorithm takes. FIXED, so the suite runs the same cases on every machine, and named in
/// every assertion so a failure says which draw produced it.
const SEQUENCE_SEED: &str = "apigatewayv2-tag-plane-sequence!";

/// How many generated sequences the property runs over. Bounded: each case stands up one api
/// and makes a handful of in-process requests per step, so the suite stays fast.
const SEQUENCE_CASES: usize = 16;

/// The longest generated sequence. A sequence of one call is the recorded case; longer ones
/// are what catch a write that only the FIRST following read sees.
const MAX_STEPS: usize = 5;

/// How many entries one write carries, or how many keys one removal names, at most.
const MAX_ENTRIES: usize = 3;

/// How many times each step's collection is read before the next step runs. More than one,
/// because a read must leave the collection as it was: the recorded client polled its own
/// write and never saw it.
const READS_PER_STEP: usize = 3;

/// The collection every case's api is created with. `team` is also in [`key_pool`], so a
/// generated call naming it exercises the UPDATE half of add-or-update against a value the
/// create stored, and `tier` is a key no generated call can name, so it witnesses that a
/// write leaves the keys it does not name alone.
fn created_tags() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("team".to_string(), "payments".to_string()),
        ("tier".to_string(), "gold".to_string()),
    ])
}

/// The key forms a generated call draws from.
///
/// `Tags` is `map<__string, StringWithLengthBetween1And1600>`
/// (`smithy_query(query="shape", shape="Tags")`), so the model bounds no key; what a key may
/// carry is what AWS publishes for a tag key — "a maximum of 128 characters, and can contain
/// only Unicode letters, digits, white space, or these symbols: _ . : / = + - @" — so the
/// pool spans plain ASCII, every one of those symbols, a non-ASCII letter, white space, and
/// a key at the 128-character maximum.
fn key_pool() -> Vec<String> {
    vec![
        "team".to_string(),
        "cost:center/eu".to_string(),
        "Env_1.0=a+b-c@d".to_string(),
        "équipe du jour".to_string(),
        "k".repeat(128),
    ]
}

/// The lengths a generated VALUE is drawn at: the modelled lower bound (1), the modelled
/// upper bound (1600) — both from `StringWithLengthBetween1And1600` — an ordinary short
/// value, and the 256 characters the recorded unit paired with its 128-character key.
const VALUE_LENGTHS: &[usize] = &[1, 7, 256, 1600];

/// One call of a generated sequence.
#[derive(Debug, Clone)]
enum Step {
    /// A `TagResource` carrying these entries. An empty map is a draw too: a write that
    /// names no entry changes nothing.
    Write(BTreeMap<String, String>),
    /// An `UntagResource` naming these keys. At least one, since `TagKeys` is a required
    /// member.
    Remove(Vec<String>),
}

impl Step {
    /// `collection` after this call, folded the way the rule says — add-or-update for a
    /// write, removal of exactly the named keys for a removal. Computed here, from the rule,
    /// rather than read back out of the service.
    fn fold(&self, collection: &mut BTreeMap<String, String>) {
        match self {
            Step::Write(entries) => {
                for (key, value) in entries {
                    collection.insert(key.clone(), value.clone());
                }
            }
            Step::Remove(keys) => {
                for key in keys {
                    collection.remove(key);
                }
            }
        }
    }

    /// How this call reads in an assertion: the operation and what it carries, with a long
    /// value stated by its length rather than spelled out.
    fn described(&self) -> String {
        match self {
            Step::Write(entries) => {
                let described: Vec<String> = entries
                    .iter()
                    .map(|(key, value)| {
                        format!("{key:?} (len {}) = a value of {} chars", key.chars().count(), value.chars().count())
                    })
                    .collect();
                format!("TagResource of [{}]", described.join(", "))
            }
            Step::Remove(keys) => format!("UntagResource of {keys:?}"),
        }
    }
}

/// A value of `length` characters opening with `nonce`, so two draws of the same length are
/// different values and a re-set key's new value cannot be mistaken for its old one.
fn value_of(length: usize, nonce: char) -> String {
    let mut value = String::with_capacity(length);
    value.push(nonce);
    for _ in 1..length {
        value.push('v');
    }
    value
}

/// The characters a generated value opens with — see [`value_of`].
const VALUE_NONCES: &[char] = &['a', 'b', 'c', 'd'];

/// Sequences of one to [`MAX_STEPS`] calls, each a write of zero to [`MAX_ENTRIES`] entries
/// or a removal of one to [`MAX_ENTRIES`] keys, over [`key_pool`] and [`VALUE_LENGTHS`].
fn sequence_strategy() -> impl proptest::strategy::Strategy<Value = Vec<Step>> {
    use proptest::strategy::Strategy;

    let key = proptest::sample::select(key_pool());
    let value = (
        proptest::sample::select(VALUE_LENGTHS),
        proptest::sample::select(VALUE_NONCES),
    )
        .prop_map(|(length, nonce)| value_of(length, nonce));
    let write =
        proptest::collection::btree_map(key.clone(), value, 0..=MAX_ENTRIES).prop_map(Step::Write);
    let remove = proptest::collection::vec(key, 1..=MAX_ENTRIES).prop_map(Step::Remove);
    proptest::collection::vec(proptest::prop_oneof![write, remove], 1..=MAX_STEPS)
}

/// [`SEQUENCE_CASES`] sequences from [`sequence_strategy`], drawn with [`SEQUENCE_SEED`].
/// Nothing is written to disk: failure persistence is off and the drawn cases are values.
fn generated_sequences() -> Vec<Vec<Step>> {
    use proptest::strategy::{Strategy, ValueTree};
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

    assert_eq!(
        SEQUENCE_SEED.len(),
        32,
        "the generator's seed is 32 bytes, got {}",
        SEQUENCE_SEED.len()
    );
    let mut runner = TestRunner::new_with_rng(
        Config {
            cases: SEQUENCE_CASES as u32,
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, SEQUENCE_SEED.as_bytes()),
    );
    let strategy = sequence_strategy();
    (0..SEQUENCE_CASES)
        .map(|case| {
            strategy
                .new_tree(&mut runner)
                .unwrap_or_else(|error| {
                    panic!("seed {SEQUENCE_SEED:?}: case {case} could not be generated: {error}")
                })
                .current()
        })
        .collect()
}

/// An api created carrying `tags`, answering `(its ARN, its own read URI)`.
async fn tagged_api(
    emulator: &MultiServiceRouter,
    case: &str,
    name: &str,
    tags: &BTreeMap<String, String>,
) -> (String, String) {
    let (status, api) = call(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({ "name": name, "protocolType": "HTTP", "tags": as_json(tags) })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateApi, got {status} {api}"
    );
    let api_id = as_str(&api, "apiId");
    (
        format!("arn:aws:apigateway:{REGION}::/apis/{api_id}"),
        format!("/v2/apis/{api_id}"),
    )
}

/// A tag collection as the wire carries it.
fn as_json(collection: &BTreeMap<String, String>) -> Value {
    Value::Object(
        collection
            .iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            .collect(),
    )
}

/// The collection the resource reports, read BOTH ways and asserted to agree: through
/// `GetTags`, addressed by the very ARN the writes were, and through the resource's own
/// reader — one collection, so a write cannot land in one reader and not the other. A reader
/// that reports no `tags` member at all reports no tags.
async fn reported_tags(
    emulator: &MultiServiceRouter,
    case: &str,
    arn: &str,
    read_uri: &str,
) -> Value {
    let uri = format!("{TAGS}/{}", addressed(arn));
    let (status, body) = call(emulator, "GET", &uri, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetTags at {uri}, got {status} {body}"
    );
    let Some(through_get_tags) = body.get("tags").cloned() else {
        panic!("case {case:?}: expected GetTags to report a tags member, got {body}");
    };

    let (status, body) = call(emulator, "GET", read_uri, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 reading {read_uri} back, got {status} {body}"
    );
    let through_own_reader = body.get("tags").cloned().unwrap_or_else(|| json!({}));
    assert_eq!(
        through_get_tags, through_own_reader,
        "case {case:?}: expected GetTags and the api's own reader to report one collection, \
         got {through_get_tags} and {through_own_reader}"
    );
    through_get_tags
}

/// Perform one generated call against `arn` and assert its answer is the empty, framed one
/// both writes of the tag plane carry: the no-content status, no body at all, and the length
/// of that nothing stated.
async fn perform(emulator: &MultiServiceRouter, case: &str, arn: &str, step: &Step) {
    let (method, uri, body) = match step {
        Step::Write(entries) => (
            "POST",
            format!("{TAGS}/{}", addressed(arn)),
            Some(json!({ "tags": as_json(entries) })),
        ),
        Step::Remove(keys) => {
            let query: Vec<String> = keys
                .iter()
                .map(|key| format!("tagKeys={}", addressed(key)))
                .collect();
            (
                "DELETE",
                format!("{TAGS}/{}?{}", addressed(arn), query.join("&")),
                None,
            )
        }
    };
    let (status, headers, answered) = call_reading_headers(emulator, method, &uri, body).await;
    assert_eq!(
        status, 204,
        "case {case:?}: expected 204 from {}, got {status} {answered}",
        step.described()
    );
    assert_eq!(
        answered,
        Value::Null,
        "case {case:?}: expected {} to answer no body at all, got {answered}",
        step.described()
    );
    assert_eq!(
        content_length(&headers).as_deref(),
        Some(NO_CONTENT_LENGTH),
        "case {case:?}: expected {} to state content-length {NO_CONTENT_LENGTH}, got {:?}",
        step.described(),
        content_length(&headers)
    );
}

#[tokio::test]
async fn the_tag_plane_reports_the_fold_of_every_generated_write_sequence() {
    let emulator = emulator();

    // One api created beside every case's, never written to: a sequence must reach the one
    // record its ARN names and no other.
    let created = created_tags();
    let (sibling_arn, sibling_read_uri) =
        tagged_api(&emulator, "the untouched sibling", "sequence-sibling", &created).await;

    // What the generated set actually exercised, so a draw that collapsed onto one kind of
    // call cannot pass this as a property.
    let mut writes = 0_usize;
    let mut removals = 0_usize;
    let mut updates_of_a_carried_key = 0_usize;
    let mut additions_of_a_new_key = 0_usize;
    let mut removals_of_a_carried_key = 0_usize;

    for (case, steps) in generated_sequences().into_iter().enumerate() {
        let label = format!("seed {SEQUENCE_SEED:?} case {case}");
        let (arn, read_uri) = tagged_api(
            &emulator,
            &label,
            &format!("sequence-case-{case}"),
            &created,
        )
        .await;

        // The create's own collection, before any generated call runs.
        assert_eq!(
            reported_tags(&emulator, &label, &arn, &read_uri).await,
            as_json(&created),
            "{label}: expected the collection the api was created with before the sequence"
        );

        let mut expected = created.clone();
        for (index, step) in steps.iter().enumerate() {
            let case = format!("{label} step {index} ({})", step.described());
            match step {
                Step::Write(entries) => {
                    writes += 1;
                    for key in entries.keys() {
                        if expected.contains_key(key) {
                            updates_of_a_carried_key += 1;
                        } else {
                            additions_of_a_new_key += 1;
                        }
                    }
                }
                Step::Remove(keys) => {
                    removals += 1;
                    removals_of_a_carried_key +=
                        keys.iter().filter(|key| expected.contains_key(*key)).count();
                }
            }
            step.fold(&mut expected);

            perform(&emulator, &case, &arn, step).await;

            // The fold, reported by both readers — and reported the same way every time it
            // is asked for, because a read of the collection leaves it as it was.
            for read in 0..READS_PER_STEP {
                assert_eq!(
                    reported_tags(&emulator, &case, &arn, &read_uri).await,
                    as_json(&expected),
                    "{case}, read {read}: expected the fold of the sequence so far"
                );
            }
        }
    }

    // The sibling carries exactly what it was created with: not one generated call reached
    // a record its ARN did not name.
    assert_eq!(
        reported_tags(
            &emulator,
            "the untouched sibling",
            &sibling_arn,
            &sibling_read_uri
        )
        .await,
        as_json(&created),
        "seed {SEQUENCE_SEED:?}: expected the sibling api's collection to be untouched"
    );

    // The generated set spans both calls and, within a write, both halves of add-or-update.
    assert!(
        writes > 0 && removals > 0,
        "seed {SEQUENCE_SEED:?}: expected the generated sequences to span both writes of the \
         tag plane, got {writes} write(s) and {removals} removal(s)"
    );
    assert!(
        updates_of_a_carried_key > 0,
        "seed {SEQUENCE_SEED:?}: expected a generated write to re-set a key the resource \
         already carried, got {updates_of_a_carried_key}"
    );
    assert!(
        additions_of_a_new_key > 0,
        "seed {SEQUENCE_SEED:?}: expected a generated write to add a key the resource did \
         not carry, got {additions_of_a_new_key}"
    );
    assert!(
        removals_of_a_carried_key > 0,
        "seed {SEQUENCE_SEED:?}: expected a generated removal to name a key the resource \
         carried, got {removals_of_a_carried_key}"
    );
}
