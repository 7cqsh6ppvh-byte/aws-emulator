// SPDX-License-Identifier: CC0-1.0

//! How this control plane judges the TAG MAP a call carries, asserted end to end over the
//! restJson1 wire.
//!
//! RULE: a tag map is judged as the map the call ADDS (or, for the removal, the list of keys
//! it REMOVES), and each ground is stated in the voice AppSync states it in:
//!
//! * the SIZE of the set a create would leave behind is the service's own sentence naming the
//!   resultant set and the per-resource quota, while a map under the modelled minimum is the
//!   validating layer's report with no value quoted — the voice the `/v2/apis…` surface
//!   answers every constraint in (`crate::state::stated_constraints` carries that reading);
//! * a KEY outside `TagKey`'s declared `@length` is the validation report stated at the
//!   member AppSync names the judged map by — `addedTags` for the map a call adds,
//!   `removedTagKeys` for the list it removes — quoting the whole collection and listing the
//!   key shape's whole declared set, so one offending collection is ONE validation error
//!   however many of its keys got it wrong;
//! * a KEY or a VALUE carrying a character tags may not hold is the TAG GRAMMAR, the one
//!   sentence that states the characters a tag may hold and names neither key nor value;
//! * a VALUE outside `TagValue`'s declared `@length` is the report stated at that same
//!   added-tags member, quoting the whole map and listing the value shape's whole set;
//! * how MANY keys one removal may name is not bounded at all: the call is performed, the
//!   keys the resource holds go and the rest are ignored.
//!
//! The bounds and the alphabets are the model's (`smithy_query(query="shape",
//! shape="TagMap,TagKey,TagValue")` — `TagMap` `@length` 1..50, `TagKey` `@length` 1..128
//! with `@pattern "^(?!aws:)[ a-zA-Z+-=._:/]+$"`, `TagValue` `@length` 0..256 with
//! `@pattern "^[\s\w+-=\.:/@]*$"`), and each row sits on a published bound or one step past
//! it.
//!
//! The tables span what the rule generalises over: the OPERATION carrying the tags (the
//! Event API create, the GraphQL API create, the tagging write, the removal), the GROUND
//! (the set size on both sides, a key's length, a key's characters, a value's length), WHERE
//! the offending entry sits among well-formed ones, and HOW MANY entries got it wrong.
//!
//! The harness is the error-contract suite's `call`/`router`, with the event-API suite's
//! `eventConfig` builder and the tag suites' request helpers.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::error_contract::{call, router, Answer};
use crate::event_api::event_config;
use crate::resource_tags::encode_label;

/// The status and error shape a refusal of a tag map takes: the one client error these
/// operations model (`BadRequestException`, `@httpError` 400).
const BAD_REQUEST: (u16, &str) = (400, "BadRequestException");

/// The error code the validating layer in front of this service answers with, which the
/// `/v2/apis…` surface's own refusals carry.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The status a served tag write and a served removal answer with
/// (`smithy_query(query="operation", operation="TagResource,UntagResource")` — neither
/// models an output member).
const TAG_WRITE_STATUS: u16 = 204;

/// `TagMap`'s modelled bounds: the entries one call may carry.
const TAGS_MIN: usize = 1;
const TAGS_MAX: usize = 50;

/// `TagKey`'s modelled length bounds.
const TAG_KEY_MIN_LEN: usize = 1;
const TAG_KEY_MAX_LEN: usize = 128;

/// `TagValue`'s modelled length bounds.
const TAG_VALUE_MIN_LEN: usize = 0;
const TAG_VALUE_MAX_LEN: usize = 256;

/// AppSync's sentence for a create that would leave the resource past the per-resource tag
/// quota. Written out here rather than read off the service's own helper, so a change of
/// wording is caught rather than followed.
fn quota_refusal() -> String {
    format!("The resultant tag set must not have more than {TAGS_MAX} user tags.")
}

/// The TAG GRAMMAR: the one sentence that states the characters a tag may hold.
const TAG_GRAMMAR: &str = "Tags can only contain letters, numbers, spaces, and the following \
                           special characters: _ . : / = + - @";

/// The report a refusal states for a KEY outside the key shape's declared `@length`, over
/// the collection `quoted`: `addedTags` for a map a call adds, with the key shape's two
/// length requirements.
fn added_key_report(quoted: &str) -> String {
    format!(
        "1 validation error detected: Value '{quoted}' at 'addedTags' failed to satisfy \
         constraint: Map keys must satisfy constraint: [Member must have length less than or \
         equal to {TAG_KEY_MAX_LEN}, Member must have length greater than or equal to \
         {TAG_KEY_MIN_LEN}]"
    )
}

/// The report a refusal states for a VALUE outside the value shape's declared `@length`,
/// over the map `quoted`.
fn added_value_report(quoted: &str) -> String {
    format!(
        "1 validation error detected: Value '{quoted}' at 'addedTags' failed to satisfy \
         constraint: Map value must satisfy constraint: [Member must have length less than or \
         equal to {TAG_VALUE_MAX_LEN}, Member must have length greater than or equal to \
         {TAG_VALUE_MIN_LEN}]"
    )
}

/// The report a refusal states for a key of the REMOVAL's list outside those bounds, over the
/// list `quoted`.
fn removed_key_report(quoted: &str) -> String {
    format!(
        "1 validation error detected: Value '{quoted}' at 'removedTagKeys' failed to satisfy \
         constraint: Member must satisfy constraint: [Member must have length less than or \
         equal to {TAG_KEY_MAX_LEN}, Member must have length greater than or equal to \
         {TAG_KEY_MIN_LEN}]"
    )
}

/// `count` well-formed tag pairs, keyed `tag<n>` with a value of its own.
fn tags(count: usize) -> Value {
    let mut map = Map::new();
    for index in 0..count {
        map.insert(format!("tag{index}"), json!(format!("value-{index}")));
    }
    Value::Object(map)
}

/// A `CreateApi` body carrying `tags`, well formed in every other member.
fn event_api_body(name: &str, tags: Value) -> Value {
    json!({
        "name": name,
        "tags": tags,
        "eventConfig": event_config(&["API_KEY"], &["API_KEY"], &["API_KEY"], &["API_KEY"], None),
    })
}

/// A `CreateGraphqlApi` body carrying `tags`.
fn graphql_api_body(name: &str, tags: Value) -> Value {
    json!({ "name": name, "authenticationType": "API_KEY", "tags": tags })
}

/// `POST /v2/apis`, the Event API create.
async fn create_event_api(router: &MultiServiceRouter, name: &str, tags: Value) -> Answer {
    call(router, "POST", "/v2/apis", Some(event_api_body(name, tags))).await
}

/// `POST /v1/apis`, the GraphQL API create.
async fn create_graphql_api(router: &MultiServiceRouter, name: &str, tags: Value) -> Answer {
    call(router, "POST", "/v1/apis", Some(graphql_api_body(name, tags))).await
}

/// One GraphQL API this suite tags, as its ARN.
async fn tagged_api(router: &MultiServiceRouter, name: &str) -> String {
    let created = create_graphql_api(router, name, json!({"env": "prod"})).await;
    assert_eq!(
        created.status, 200,
        "case \"seed the API\": expected 200, got {created:?}"
    );
    created.body["graphqlApi"]["arn"]
        .as_str()
        .expect("the created API carries an ARN")
        .to_string()
}

/// `POST /v1/tags/{resourceArn}`, the tag write.
async fn tag_resource(router: &MultiServiceRouter, arn: &str, tags: Value) -> Answer {
    call(
        router,
        "POST",
        &format!("/v1/tags/{}", encode_label(arn)),
        Some(json!({"tags": tags})),
    )
    .await
}

/// `DELETE /v1/tags/{resourceArn}?tagKeys=…`, the removal: `tagKeys` is an `@httpQuery`
/// list, so one parameter is sent per key.
async fn untag_resource(router: &MultiServiceRouter, arn: &str, keys: &[String]) -> Answer {
    let query: Vec<String> = keys
        .iter()
        .map(|key| format!("tagKeys={}", encode_label(key)))
        .collect();
    call(
        router,
        "DELETE",
        &format!("/v1/tags/{}?{}", encode_label(arn), query.join("&")),
        None,
    )
    .await
}

/// `GET /v1/tags/{resourceArn}`, the tag listing.
async fn list_tags(router: &MultiServiceRouter, arn: &str) -> Answer {
    call(router, "GET", &format!("/v1/tags/{}", encode_label(arn)), None).await
}

/// RULE: the SIZE of the tag set a create would leave behind is stated in the service's own
/// sentence past the quota, and as the validating layer's report under the minimum — and a
/// map ON the quota is served, so both rows are about the bound.
#[tokio::test]
async fn a_tag_set_outside_the_modelled_bounds_states_the_quota_and_the_report() {
    let router = router();

    for (case, count) in [
        (format!("one tag past the quota of {TAGS_MAX}"), TAGS_MAX + 1),
        ("far past the quota".to_string(), TAGS_MAX * 3),
    ] {
        let answer = create_event_api(&router, "Events_over_tagged", tags(count)).await;
        assert_eq!(
            (
                answer.status,
                answer.error_type.as_str(),
                answer.message.as_str()
            ),
            (BAD_REQUEST.0, BAD_REQUEST.1, quota_refusal().as_str()),
            "case {case:?}: expected {} {} {:?}, got {answer:?}",
            BAD_REQUEST.0,
            BAD_REQUEST.1,
            quota_refusal()
        );
    }

    // A map holding NO entry is under the modelled minimum, which that surface states as the
    // validating layer's report — the member named, the requirement stated, no value quoted.
    let answer = create_event_api(&router, "Events_untagged_map", json!({})).await;
    let expected = format!(
        "1 validation error detected: Value at 'tags' failed to satisfy constraint: Member \
         must have length greater than or equal to {TAGS_MIN}"
    );
    assert_eq!(
        (
            answer.status,
            answer.error_type.as_str(),
            answer.message.as_str()
        ),
        (BAD_REQUEST.0, VALIDATION_EXCEPTION, expected.as_str()),
        "case \"an empty tag map\": expected {} {VALIDATION_EXCEPTION} {expected:?}, got \
         {answer:?}",
        BAD_REQUEST.0
    );

    // A map ON the quota is served and the resource carries every tag it named.
    let served = create_event_api(&router, "Events_at_the_quota", tags(TAGS_MAX)).await;
    assert_eq!(
        served.status, 200,
        "case \"a map on the quota\": expected the create to be served, got {served:?}"
    );
    assert_eq!(
        served.body["api"]["tags"],
        tags(TAGS_MAX),
        "case \"a map on the quota\": expected every tag stored, got {:?}",
        served.body["api"]["tags"]
    );
}

/// RULE: a tag KEY or VALUE carrying a character tags may not hold is refused with the TAG
/// GRAMMAR — the characters a tag may hold, and nothing of the request — on every operation
/// that carries tags, and nothing is created or written.
///
/// The rows differ along WHICH character outside the alphabet the text carries and where it
/// sits, and along whether the offending text is a key or a value.
#[tokio::test]
async fn a_tag_outside_the_permitted_characters_states_the_tag_grammar() {
    let router = router();
    let arn = tagged_api(&router, "Api_tag_grammar").await;

    let outside: &[(&str, &str)] = &[
        ("a hash", "cost#centre"),
        ("an asterisk", "bad*key"),
        ("an exclamation mark", "bad!key"),
        ("a non-ASCII letter", "café"),
        ("an emoji", "team🎉"),
    ];

    // The characters outside the set a tag VALUE may hold: `TagValue`'s expression admits
    // every word character, so a letter of any script is inside it and only punctuation the
    // expression names nowhere is outside.
    let outside_a_value: &[(&str, &str)] = &[
        ("a hash", "#research"),
        ("an asterisk", "resea*rch"),
        ("an exclamation mark", "research!"),
    ];

    for (case, text) in outside {
        // The text as a KEY, on each operation that carries a tag map or a key list.
        let answers: Vec<(&str, Answer)> = vec![
            (
                "CreateApi",
                create_event_api(
                    &router,
                    "Events_tag_grammar",
                    json!({ *text: "research" }),
                )
                .await,
            ),
            (
                "CreateGraphqlApi",
                create_graphql_api(
                    &router,
                    "Api_tag_grammar_create",
                    json!({ *text: "research" }),
                )
                .await,
            ),
            (
                "TagResource",
                tag_resource(&router, &arn, json!({ *text: "research" })).await,
            ),
            (
                "UntagResource",
                untag_resource(&router, &arn, &[(*text).to_string()]).await,
            ),
        ];
        for (operation, answer) in answers {
            let case = format!("{operation} with a key holding {case}");
            assert_eq!(
                (
                    answer.status,
                    answer.error_type.as_str(),
                    answer.message.as_str()
                ),
                (BAD_REQUEST.0, BAD_REQUEST.1, TAG_GRAMMAR),
                "case {case:?}: expected {} {} {TAG_GRAMMAR:?}, got {answer:?}",
                BAD_REQUEST.0,
                BAD_REQUEST.1
            );
            assert!(
                !answer.message.contains(text),
                "case {case:?}: expected the grammar to name nothing of the request, got \
                 {answer:?}"
            );
        }
    }

    // The same text as a VALUE takes the same sentence: the grammar is one rule about one
    // alphabet, wherever the offending text reached the service.
    for (case, text) in outside_a_value {
        let answer = tag_resource(&router, &arn, json!({ "stage": *text })).await;
        assert_eq!(
            (
                answer.status,
                answer.error_type.as_str(),
                answer.message.as_str()
            ),
            (BAD_REQUEST.0, BAD_REQUEST.1, TAG_GRAMMAR),
            "case \"a value holding {case}\": expected the tag grammar, got {answer:?}"
        );
    }

    // Nothing above changed what the API holds.
    let listed = list_tags(&router, &arn).await;
    assert_eq!(
        listed.body["tags"],
        json!({"env": "prod"}),
        "case \"a refused tag write\": expected the stored tags unchanged, got {listed:?}"
    );
}

/// RULE: a KEY outside the key shape's declared `@length` is stated as the report at the
/// member AppSync names the judged collection by, quoting the whole collection — ONE
/// validation error however many keys got it wrong. The tag WRITE words that same ground in
/// its own sentence, which names the key and its bounds.
///
/// The rows differ along the bound crossed (the empty key, one character past the maximum,
/// far past it), the OPERATION (a create's map, the removal's list), how many entries the
/// collection holds and where the offending key sits in it.
#[tokio::test]
async fn a_tag_key_outside_the_declared_length_states_the_collection_report() {
    let router = router();
    let arn = tagged_api(&router, "Api_tag_key_length").await;
    let one_past = "k".repeat(TAG_KEY_MAX_LEN + 1);
    let far_past = "k".repeat(TAG_KEY_MAX_LEN * 3);

    // A create's map, quoted in key order: (case, the map, the map as a clause quotes it).
    let created: Vec<(String, Value, String)> = vec![
        (
            "a key one character past the maximum".to_string(),
            json!({ one_past.clone(): "v" }),
            format!("{{{one_past}=v}}"),
        ),
        (
            "a key far past the maximum".to_string(),
            json!({ far_past.clone(): "v" }),
            format!("{{{far_past}=v}}"),
        ),
        (
            "an offending key beside a well-formed one".to_string(),
            json!({ one_past.clone(): "v", "stage": "beta" }),
            format!("{{{one_past}=v, stage=beta}}"),
        ),
        (
            "the empty key".to_string(),
            json!({ "": "none" }),
            "{=none}".to_string(),
        ),
    ];
    for (case, map, quoted) in &created {
        let expected = added_key_report(quoted);
        for (operation, answer) in [
            (
                "CreateApi",
                create_event_api(&router, "Events_key_length", map.clone()).await,
            ),
            (
                "CreateGraphqlApi",
                create_graphql_api(&router, "Api_key_length", map.clone()).await,
            ),
        ] {
            let case = format!("{operation} with {case}");
            assert_eq!(
                (answer.status, answer.message.as_str()),
                (BAD_REQUEST.0, expected.as_str()),
                "case {case:?}: expected {} {expected:?}, got {answer:?}",
                BAD_REQUEST.0
            );
        }

        // The tag WRITE states the same ground in the sentence that surface words it with,
        // which names the key and its bounds rather than quoting the map.
        let answer = tag_resource(&router, &arn, map.clone()).await;
        assert_eq!(
            (answer.status, answer.error_type.as_str()),
            BAD_REQUEST,
            "case \"TagResource with {case}\": expected {} {}, got {answer:?}",
            BAD_REQUEST.0,
            BAD_REQUEST.1
        );
        assert!(
            answer.message.starts_with("Invalid tag key "),
            "case \"TagResource with {case}\": expected the surface's own sentence for a key \
             outside the bounds, got {answer:?}"
        );
    }

    // The removal's list, quoted in the order the request listed it.
    let removed: Vec<(&str, Vec<String>, String)> = vec![
        (
            "a key one character past the maximum",
            vec![one_past.clone()],
            format!("[{one_past}]"),
        ),
        (
            "an offending key after a well-formed one",
            vec!["env".to_string(), one_past.clone()],
            format!("[env, {one_past}]"),
        ),
        (
            "two offending keys, which are still one validation error",
            vec![one_past.clone(), far_past.clone()],
            format!("[{one_past}, {far_past}]"),
        ),
    ];
    for (case, keys, quoted) in &removed {
        let expected = removed_key_report(quoted);
        let answer = untag_resource(&router, &arn, keys).await;
        assert_eq!(
            (
                answer.status,
                answer.error_type.as_str(),
                answer.message.as_str()
            ),
            (BAD_REQUEST.0, BAD_REQUEST.1, expected.as_str()),
            "case \"UntagResource with {case}\": expected {} {} {expected:?}, got {answer:?}",
            BAD_REQUEST.0,
            BAD_REQUEST.1
        );
    }

    // A key ON the maximum is served through both, so the rows above are about the bound.
    let longest = "k".repeat(TAG_KEY_MAX_LEN);
    let written = tag_resource(&router, &arn, json!({ longest.clone(): "v" })).await;
    assert_eq!(
        written.status, TAG_WRITE_STATUS,
        "case \"a key on the maximum\": expected the write to be served, got {written:?}"
    );
    let removed = untag_resource(&router, &arn, &[longest]).await;
    assert_eq!(
        removed.status, TAG_WRITE_STATUS,
        "case \"a key on the maximum\": expected the removal to be served, got {removed:?}"
    );
}

/// RULE: a tag VALUE outside the value shape's declared `@length` is stated as the report at
/// the added-tags member, quoting the whole map the call carried and listing the value
/// shape's whole declared set — and a value ON the maximum round-trips.
///
/// The rows differ along the OPERATION carrying the map, how many entries it holds and where
/// the offending value sits.
#[tokio::test]
async fn a_tag_value_outside_the_declared_length_states_the_added_tags_report() {
    let router = router();
    let arn = tagged_api(&router, "Api_tag_value_length").await;
    let over_long = "v".repeat(TAG_VALUE_MAX_LEN + 1);

    let rows: Vec<(String, Value, String)> = vec![
        (
            "one entry whose value is one character past the maximum".to_string(),
            json!({ "stage": over_long.clone() }),
            format!("{{stage={over_long}}}"),
        ),
        (
            "an offending value beside a well-formed entry".to_string(),
            json!({ "stage": over_long.clone(), "team": "orders" }),
            format!("{{stage={over_long}, team=orders}}"),
        ),
    ];
    for (case, map, quoted) in &rows {
        let expected = added_value_report(quoted);
        for (operation, answer) in [
            (
                "CreateApi",
                create_event_api(&router, "Events_value_length", map.clone()).await,
            ),
            (
                "TagResource",
                tag_resource(&router, &arn, map.clone()).await,
            ),
        ] {
            let case = format!("{operation} with {case}");
            assert_eq!(
                (
                    answer.status,
                    answer.error_type.as_str(),
                    answer.message.as_str()
                ),
                (BAD_REQUEST.0, BAD_REQUEST.1, expected.as_str()),
                "case {case:?}: expected {} {} {expected:?}, got {answer:?}",
                BAD_REQUEST.0,
                BAD_REQUEST.1
            );
        }
    }

    // A value ON the maximum, and the empty value the minimum admits, round-trip.
    let longest = "v".repeat(TAG_VALUE_MAX_LEN);
    let written = tag_resource(
        &router,
        &arn,
        json!({ "stage": longest.clone(), "note": "" }),
    )
    .await;
    assert_eq!(
        written.status, TAG_WRITE_STATUS,
        "case \"a value on each published bound\": expected the write to be served, got \
         {written:?}"
    );
    let listed = list_tags(&router, &arn).await;
    assert_eq!(
        (
            listed.body["tags"]["stage"].as_str(),
            listed.body["tags"]["note"].as_str()
        ),
        (Some(longest.as_str()), Some("")),
        "case \"a value on each published bound\": expected both to round-trip, got {listed:?}"
    );
}

/// RULE: how MANY keys one removal names is not bounded — the call is performed, the keys the
/// resource holds go and the rest are ignored — while a removal naming NO key at all states
/// the member the model requires.
///
/// The row names more keys than the modelled list admits AND more than one resource can
/// hold, against a resource carrying the quota's worth of tags.
#[tokio::test]
async fn a_removal_naming_more_keys_than_the_list_admits_is_performed() {
    let router = router();
    let created = create_event_api(&router, "Events_bulk_untag", tags(TAGS_MAX)).await;
    assert_eq!(
        created.status, 200,
        "case \"seed the API\": expected 200, got {created:?}"
    );
    let arn = created.body["api"]["apiArn"]
        .as_str()
        .expect("the created API carries an ARN")
        .to_string();

    // Every key the resource holds, and one more it does not.
    let mut keys: Vec<String> = (0..TAGS_MAX).map(|index| format!("tag{index}")).collect();
    keys.push("never-held".to_string());
    assert!(
        keys.len() > TAGS_MAX,
        "case \"the removal's key list\": expected more keys than the modelled maximum of \
         {TAGS_MAX}, got {}",
        keys.len()
    );

    let removed = untag_resource(&router, &arn, &keys).await;
    assert_eq!(
        removed.status, TAG_WRITE_STATUS,
        "case \"a removal naming {} keys\": expected {TAG_WRITE_STATUS}, got {removed:?}",
        keys.len()
    );
    let listed = list_tags(&router, &arn).await;
    assert_eq!(
        listed.body["tags"],
        json!({}),
        "case \"a removal naming every key held\": expected the resource to hold none, got \
         {listed:?}"
    );

    // A removal naming ONE key the resource does not hold is performed too: what the call
    // states is that the named keys are gone afterwards, so the tags it does hold stay.
    let written = tag_resource(&router, &arn, json!({"env": "prod"})).await;
    assert_eq!(
        written.status, TAG_WRITE_STATUS,
        "case \"re-tag the API\": expected the write to be served, got {written:?}"
    );
    let absent = untag_resource(&router, &arn, &["never-held".to_string()]).await;
    assert_eq!(
        absent.status, TAG_WRITE_STATUS,
        "case \"a removal naming a key the resource does not hold\": expected \
         {TAG_WRITE_STATUS}, got {absent:?}"
    );
    let listed = list_tags(&router, &arn).await;
    assert_eq!(
        listed.body["tags"],
        json!({"env": "prod"}),
        "case \"a removal naming a key the resource does not hold\": expected the stored tags \
         unchanged, got {listed:?}"
    );
}
