// SPDX-License-Identifier: CC0-1.0

//! A Savings Plan's tag map, driven against the emulator a customer STARTS: the built
//! binary, on its own port, with request authentication on, reached over TLS with
//! SigV4-signed calls.
//!
//! RULE: a plan's `tags` is exactly the tag set its successful writes placed on it, every
//! key spelled byte for byte as supplied whatever class of key it is, and both readers
//! (`ListTagsForResource`, `DescribeSavingsPlans`) report that one stored map in every
//! state the plan reaches. `TagMap` is `map<TagKey, TagValue>` and neither member carries
//! a length, pattern or other trait (`smithy_query(query="shape",
//! shape="TagMap,TagKey,TagValue")`), so the model restricts tag-key spelling not at all
//! and nothing in it licenses dropping a key; a key class the service would not keep has
//! to be refused at WRITE time with `TagResource`'s modelled `ValidationException` (400)
//! instead of accepted with a 200 and hidden on read.
//!
//! The service crate pins that rule in process on a router it assembles itself
//! (`all/tag_key_round_trip.rs`, `all/plan_tag_map_across_states.rs`). The emulator a
//! client RUNS is a different configuration of the same code — each call arrives over its
//! own TLS connection, carries a credential the process verifies, and is served by one
//! process on its own runtime — so this suite is the one that pins the tag map THERE: a
//! key kept in process and lost on the started emulator is a failure a test reports
//! rather than one only a client reading its own tags sees.
//!
//! The rows span what the rule generalises over: the KEY CLASS written (a plain key, one
//! under the `aws:` prefix AWS reserves elsewhere, the bare prefix, an upper-case
//! spelling of it, colons throughout, an ARN as a key, punctuation, non-ASCII), and each
//! row travels both write paths (the purchase's own `tags` and a later `TagResource`),
//! is read back through both readers, and is removed again. The second test adds the
//! LIFECYCLE dimension, over the states a queued purchase and its cancellation reach.
//!
//! Starting the binary costs what starting the emulator costs, so each test is driven
//! against ONE started emulator, every row on a plan of its own. The call helpers are
//! `pub(crate)` because the sibling suite
//! [`crate::savingsplans_rate_card_on_a_started_emulator`] drives the same service the
//! same way, and a second spelling of them could drift from these.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;

/// This service's SigV4 signing name, which is what routes every call below.
pub(crate) const SIGNING_NAME: &str = "savingsplans";

/// A term a commitment is sold for, in seconds — the unit `durations` is stated in.
pub(crate) const ONE_YEAR: i64 = 31_536_000;

/// The largest page `maxResults` admits, so one search answers with the whole slice its
/// filters select.
pub(crate) const MAX_RESULTS: i64 = 1000;

/// (case, key) — the key classes a caller may use. Every row is written, read back and
/// compared verbatim; none of them is a key the service may rewrite or drop.
const KEYS: [(&str, &str); 8] = [
    ("a plain key", "env"),
    ("the prefix AWS reserves elsewhere", "aws:tag:domain"),
    ("the bare reserved prefix", "aws:"),
    ("the reserved prefix in upper case", "AWS:Owner"),
    ("colons throughout", "a:b:c"),
    ("an ARN as a key", "arn:aws:iam::000000000000:role/App"),
    ("punctuation", "dots.and-dashes_1/slash@at"),
    ("non-ASCII", "équipe:coût"),
];

/// One signed savingsplans call that must answer 200, with its body parsed.
pub(crate) fn call(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    let (status, text) = emulator.call(
        SIGNING_NAME,
        "POST",
        &format!("/{operation}"),
        &[("content-type", "application/json")],
        body.to_string().into_bytes(),
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {operation} {body}, got {status} with \
         {text}; the emulator's log:\n{}",
        emulator.log()
    );
    serde_json::from_str(&text).unwrap_or_else(|error| {
        panic!("case {case:?}: {operation} answered 200 with a body that is not JSON ({error}): {text}")
    })
}

/// A string member of a JSON object, or `""`.
pub(crate) fn text(value: &Value, name: &str) -> String {
    value
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A list member of a JSON object, or the empty list.
pub(crate) fn list(value: &Value, name: &str) -> Vec<Value> {
    value
        .get(name)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The tag map a reader reported, as `key -> value`.
fn reported(tags: Option<&Value>) -> BTreeMap<String, String> {
    tags.and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(key, value)| (key.clone(), value.as_str().unwrap_or_default().to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// The id of an offering of this plan type, payment option and term.
pub(crate) fn offering(
    emulator: &Started,
    plan_type: &str,
    payment_option: &str,
    duration: i64,
) -> String {
    let case = format!("the {plan_type}/{payment_option}/{duration}s offering");
    let answer = call(
        emulator,
        &case,
        "DescribeSavingsPlansOfferings",
        &json!({
            "planTypes": [plan_type],
            "paymentOptions": [payment_option],
            "durations": [duration],
            "maxResults": MAX_RESULTS,
        }),
    );
    let results = list(&answer, "searchResults");
    assert!(
        !results.is_empty(),
        "case {case:?}: expected an offering to buy, got {answer}"
    );
    text(&results[0], "offeringId")
}

/// Buy an offering, answering with the new plan's id.
pub(crate) fn purchase(emulator: &Started, case: &str, request: &Value) -> String {
    text(
        &call(emulator, case, "CreateSavingsPlan", request),
        "savingsPlanId",
    )
}

/// The plan with this id, as `DescribeSavingsPlans` reports it.
pub(crate) fn plan(emulator: &Started, case: &str, savings_plan_id: &str) -> Value {
    let answer = call(
        emulator,
        case,
        "DescribeSavingsPlans",
        &json!({ "savingsPlanIds": [savings_plan_id] }),
    );
    let plans = list(&answer, "savingsPlans");
    assert_eq!(
        plans.len(),
        1,
        "case {case:?}: expected exactly one plan for {savings_plan_id}, got {plans:?}"
    );
    plans[0].clone()
}

/// Both readers' view of one plan's tag map: what `ListTagsForResource` answers for its
/// ARN, and what `DescribeSavingsPlans` reports on the plan itself.
fn both_readers(
    emulator: &Started,
    case: &str,
    savings_plan_id: &str,
    arn: &str,
) -> [(&'static str, BTreeMap<String, String>); 2] {
    let listed = call(
        emulator,
        case,
        "ListTagsForResource",
        &json!({ "resourceArn": arn }),
    );
    let described = plan(emulator, case, savings_plan_id);
    [
        ("ListTagsForResource", reported(listed.get("tags"))),
        ("DescribeSavingsPlans", reported(described.get("tags"))),
    ]
}

#[test]
fn a_plans_tag_map_is_the_writes_own_on_a_started_emulator() {
    let emulator = Started::start();
    let offering_id = offering(&emulator, "Compute", "All Upfront", ONE_YEAR);

    for (case, key) in KEYS {
        // Write path 1: the purchase itself carries the tag.
        let purchased_id = purchase(
            &emulator,
            case,
            &json!({
                "savingsPlanOfferingId": offering_id,
                "commitment": "0.1",
                "tags": { key: "purchased" },
            }),
        );
        let purchased_arn = text(&plan(&emulator, case, &purchased_id), "savingsPlanArn");
        let want: BTreeMap<String, String> = [(key.to_string(), "purchased".to_string())]
            .into_iter()
            .collect();
        for (reader, tags) in both_readers(&emulator, case, &purchased_id, &purchased_arn) {
            assert_eq!(
                tags, want,
                "case {case:?} ({key:?}) written by CreateSavingsPlan: {reader} must report \
                 exactly {want:?}, got {tags:?}"
            );
        }

        // Write path 2: `TagResource` places the tag on a plan that carries none.
        let tagged_id = purchase(
            &emulator,
            case,
            &json!({
                "savingsPlanOfferingId": offering_id,
                "commitment": "0.1",
            }),
        );
        let tagged_arn = text(&plan(&emulator, case, &tagged_id), "savingsPlanArn");
        call(
            &emulator,
            case,
            "TagResource",
            &json!({ "resourceArn": tagged_arn, "tags": { key: "written" } }),
        );
        let want: BTreeMap<String, String> = [(key.to_string(), "written".to_string())]
            .into_iter()
            .collect();
        for (reader, tags) in both_readers(&emulator, case, &tagged_id, &tagged_arn) {
            assert_eq!(
                tags, want,
                "case {case:?} ({key:?}) written by TagResource: {reader} must report exactly \
                 {want:?}, got {tags:?}"
            );
        }

        // …and the writes are the only thing that decides the map: removing the key
        // leaves the plan with the empty map both readers then report.
        call(
            &emulator,
            case,
            "UntagResource",
            &json!({ "resourceArn": tagged_arn, "tagKeys": [key] }),
        );
        for (reader, tags) in both_readers(&emulator, case, &tagged_id, &tagged_arn) {
            assert!(
                tags.is_empty(),
                "case {case:?} ({key:?}) after UntagResource: {reader} must report an empty \
                 map, got {tags:?}"
            );
        }
    }
}

/// The same rule over the LIFECYCLE a plan queued for a future purchase goes through: a
/// tag map belongs to the resource, so cancelling the queued purchase neither drops a key
/// nor adds one, and the plan a client reads after the cancellation carries the map its
/// writes placed.
#[test]
fn a_cancelled_queued_plan_keeps_its_tag_map_on_a_started_emulator() {
    let emulator = Started::start();
    let offering_id = offering(&emulator, "Compute", "All Upfront", ONE_YEAR);
    let case = "a queued purchase the account cancelled";

    // A purchase dated a day ahead is QUEUED, which is the state a cancellation acts on.
    let tomorrow = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("a clock after 1970")
            .as_secs(),
    )
    .expect("a clock this century")
        + 86_400;
    let savings_plan_id = purchase(
        &emulator,
        case,
        &json!({
            "savingsPlanOfferingId": offering_id,
            "commitment": "0.1",
            "purchaseTime": tomorrow,
            "tags": { "env": "prod" },
        }),
    );
    let arn = text(&plan(&emulator, case, &savings_plan_id), "savingsPlanArn");
    call(
        &emulator,
        case,
        "TagResource",
        &json!({
            "resourceArn": arn,
            "tags": { "aws:tag:domain": "prod", "owner": "billing" },
        }),
    );
    let want: BTreeMap<String, String> = [
        ("aws:tag:domain", "prod"),
        ("env", "prod"),
        ("owner", "billing"),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .collect();
    for (reader, tags) in both_readers(&emulator, case, &savings_plan_id, &arn) {
        assert_eq!(
            tags, want,
            "case {case:?} before the cancellation: {reader} must report exactly {want:?}, \
             got {tags:?}"
        );
    }

    call(
        &emulator,
        case,
        "DeleteQueuedSavingsPlan",
        &json!({ "savingsPlanId": savings_plan_id }),
    );
    let cancelled = plan(&emulator, case, &savings_plan_id);
    assert_eq!(
        text(&cancelled, "state"),
        "queued-deleted",
        "case {case:?}: the cancellation must leave the plan in the cancelled state, got \
         {cancelled}"
    );
    for (reader, tags) in both_readers(&emulator, case, &savings_plan_id, &arn) {
        assert_eq!(
            tags, want,
            "case {case:?} after the cancellation: {reader} must report exactly the map the \
             writes placed {want:?}, got {tags:?}"
        );
    }
}
