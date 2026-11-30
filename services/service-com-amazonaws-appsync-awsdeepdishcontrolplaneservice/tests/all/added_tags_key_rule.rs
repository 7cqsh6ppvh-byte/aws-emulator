// SPDX-License-Identifier: CC0-1.0

//! The tag-KEY rule a resource CREATE applies, end to end over the restJson1 wire.
//!
//! The rule under test, one level above the one request that filed the issue:
//!
//! > A create that carries `tags` judges them as the tags it ADDS, before the resource
//! > exists: a key outside the declared `@length` of the tag map's KEY shape (`TagKey`,
//! > `@length` 1..128, `smithy_query(query="shape", shape="TagMap,TagKey")`) refuses the
//! > call with AppSync's own `BadRequestException` (400) carrying the validation report
//! > over the member AWS names the added tags in — `1 validation error detected: Value
//! > '<the submitted map>' at 'addedTags' failed to satisfy constraint: Map keys must
//! > satisfy constraint: [<the key shape's length requirements>]` — and nothing is
//! > created. A map whose keys are all inside those bounds is served and round-trips.
//!
//! A map's KEYS are the one constraint class the request boundary does not walk (it walks
//! the entry count and the values), so this is the handler's own judgement — the same split
//! the environment-variable keys of this service already take.
//!
//! The rows differ along what the rule generalises over: the OPERATION carrying the map
//! (every operation of this service whose input declares a `TagMap` beside the resource it
//! creates, over both API families and both URI surfaces), WHICH bound the key crosses (the
//! minimum, with the empty key, and the maximum, one character past it and far past it), the
//! entry COUNT, and whether the offending key sits beside well-formed ones. The served rows
//! sit on each published bound of the key length, so a refusal is about the key rather than
//! about the operation.
//!
//! The harness (`call`, `router`, `create_api`, `Answer`) is the error-contract suite's, the
//! Event-API configuration builder the Event-API suite's and the namespace create the
//! channel-namespace suite's — reused rather than copied.

use serde_json::{json, Value};

use crate::channel_namespaces::create_event_api;
use crate::error_contract::{call, router, Answer};
use crate::event_api::event_config;

/// AppSync's own modelled error for a request that is not well formed, and its status:
/// `BadRequestException`, `@httpError(400)`
/// (`smithy_query(query="shape", shape="BadRequestException")`).
const BAD_REQUEST: &str = "BadRequestException";
const BAD_REQUEST_STATUS: u16 = 400;

/// `TagKey`'s published length bounds (`@length` 1..128,
/// `smithy_query(query="shape", shape="TagKey")`), transcribed here rather than read off the
/// service's own constants so a change of bound is caught rather than followed.
const TAG_KEY_MIN_LEN: usize = 1;
const TAG_KEY_MAX_LEN: usize = 128;

/// The member AppSync states a create's tag map in: the tags the call ADDS.
const ADDED_TAGS_MEMBER: &str = "addedTags";

/// The report a refusal states for the map `quoted`: the framework's envelope and clause
/// over the added-tags member, carrying the key shape's whole declared length set in the
/// order the clause recites it.
fn expected_report(quoted: &str) -> String {
    format!(
        "1 validation error detected: Value '{quoted}' at '{ADDED_TAGS_MEMBER}' failed to \
         satisfy constraint: Map keys must satisfy constraint: [Member must have length less \
         than or equal to {TAG_KEY_MAX_LEN}, Member must have length greater than or equal to \
         {TAG_KEY_MIN_LEN}]"
    )
}

/// `pairs` as a clause quotes a map — `{<key>=<value>, …}` in KEY order, which is the order
/// a handler reads the built input's map in.
fn quoted(pairs: &[(String, String)]) -> String {
    let mut ordered = pairs.to_vec();
    ordered.sort_by(|(left, _), (right, _)| left.cmp(right));
    let entries: Vec<String> = ordered
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    format!("{{{}}}", entries.join(", "))
}

/// `pairs` as a JSON tag map.
fn tag_map(pairs: &[(String, String)]) -> Value {
    Value::Object(
        pairs
            .iter()
            .map(|(key, value)| (key.clone(), json!(value)))
            .collect(),
    )
}

/// One tag map a create may carry: what it exercises, and its entries.
struct Map {
    case: &'static str,
    pairs: Vec<(String, String)>,
}

/// A pair, as a row writes one.
fn pair(key: &str, value: &str) -> (String, String) {
    (key.to_string(), value.to_string())
}

/// The REFUSED maps: each carries a key the declared length rules out, at a different bound,
/// entry count and position in the map.
fn refused_maps() -> Vec<Map> {
    let one_past = "k".repeat(TAG_KEY_MAX_LEN + 1);
    let far_past = "k".repeat(TAG_KEY_MAX_LEN * 4);
    vec![
        Map {
            case: "the empty key alone",
            pairs: vec![pair("", "empty-key")],
        },
        Map {
            case: "the empty key beside two well-formed ones",
            pairs: vec![pair("", "none"), pair("stage", "beta"), pair("team", "orders")],
        },
        Map {
            case: "a key one character past the maximum",
            pairs: vec![pair(&one_past, "over")],
        },
        Map {
            case: "a key far past the maximum, beside a well-formed one",
            pairs: vec![pair(&far_past, "over"), pair("stage", "beta")],
        },
    ]
}

/// The SERVED maps: each sits inside the declared bounds, on each published bound of the key
/// length included.
fn served_maps() -> Vec<Map> {
    let shortest = "k".repeat(TAG_KEY_MIN_LEN);
    let longest = "k".repeat(TAG_KEY_MAX_LEN);
    vec![
        Map {
            case: "a key on the shortest length the bound admits",
            pairs: vec![pair(&shortest, "one")],
        },
        Map {
            case: "a key on the longest length the bound admits",
            pairs: vec![pair(&longest, "many")],
        },
        Map {
            case: "several keys, one with an empty value",
            pairs: vec![pair("stage", "beta"), pair("note", "")],
        },
    ]
}

/// One create that carries a `TagMap`: what it is called, where it is served, and the body
/// it takes for a given tag map.
struct Create {
    operation: &'static str,
    method: &'static str,
    path: String,
    /// The body carrying `tags`, given the map and a name no other row of this suite uses.
    body: fn(&str, Value) -> Value,
    /// The member of the answer the created resource is reported under, for a served row;
    /// `None` for a create this suite cannot see through to a 200 (see the served test).
    answered_under: Option<&'static str>,
}

/// A `CreateApi` body: the Event API surface, which carries `tags` beside its `eventConfig`.
fn event_api_body(name: &str, tags: Value) -> Value {
    json!({
        "name": name,
        "eventConfig": event_config(&["API_KEY"], &["API_KEY"], &["API_KEY"], &["API_KEY"], None),
        "tags": tags,
    })
}

/// A `CreateGraphqlApi` body: the v1 control plane's own API create.
fn graphql_api_body(name: &str, tags: Value) -> Value {
    json!({"name": name, "authenticationType": "API_KEY", "tags": tags})
}

/// A `CreateChannelNamespace` body: a resource created UNDER an `Api`.
fn namespace_body(name: &str, tags: Value) -> Value {
    json!({"name": name, "tags": tags})
}

/// A `CreateDomainName` body: the v1 control plane's custom-domain create, whose certificate
/// is read after the tags are judged.
fn domain_name_body(name: &str, tags: Value) -> Value {
    json!({
        "domainName": format!("{name}.example.com"),
        "certificateArn": "arn:aws:acm:us-east-1:000000000000:certificate/added-tags-0001",
        "tags": tags,
    })
}

/// Every create this service serves that carries a `TagMap`. Source: the input shapes that
/// declare the member (`smithy_query(query="operation",
/// operation="CreateApi,CreateGraphqlApi,CreateChannelNamespace,CreateDomainName")`).
fn creates(event_api_id: &str) -> Vec<Create> {
    vec![
        Create {
            operation: "CreateApi",
            method: "POST",
            path: "/v2/apis".to_string(),
            body: event_api_body,
            answered_under: Some("api"),
        },
        Create {
            operation: "CreateGraphqlApi",
            method: "POST",
            path: "/v1/apis".to_string(),
            body: graphql_api_body,
            answered_under: Some("graphqlApi"),
        },
        Create {
            operation: "CreateChannelNamespace",
            method: "POST",
            path: format!("/v2/apis/{event_api_id}/channelNamespaces"),
            body: namespace_body,
            answered_under: Some("channelNamespace"),
        },
        Create {
            operation: "CreateDomainName",
            method: "POST",
            path: "/v1/domainnames".to_string(),
            body: domain_name_body,
            // A custom domain is created only against a certificate this account holds in
            // ACM, which this router does not mount, so the served rows of this create are
            // asserted by the refusal they do NOT take rather than by a 200.
            answered_under: None,
        },
    ]
}

/// A name no other row of this suite uses, drawn from the row's own coordinates: the
/// strictest name shape among the creates below is `Namespace`
/// (`^([A-Za-z0-9](?:[A-Za-z0-9\-]{0,48}[A-Za-z0-9])?)$`,
/// `smithy_query(query="shape", shape="Namespace")`), so the spelling holds letters, digits
/// and hyphens only.
fn unique_name(operation: &str, index: usize) -> String {
    format!("{operation}-tagkey-{index}")
}

/// RULE: a key outside the declared length refuses every create that carries tags, with the
/// added-tags report over the submitted map.
#[tokio::test]
async fn a_tag_key_outside_the_declared_length_refuses_every_create() {
    let router = router();
    let event_api_id = create_event_api(&router, "Api_added_tags", &["API_KEY"]).await;

    for create in creates(&event_api_id) {
        for (index, map) in refused_maps().into_iter().enumerate() {
            let case = format!("{} with {}", create.operation, map.case);
            let name = unique_name(create.operation, index);
            let answer = call(
                &router,
                create.method,
                &create.path,
                Some((create.body)(&name, tag_map(&map.pairs))),
            )
            .await;
            assert_eq!(
                (answer.status, answer.error_type.as_str()),
                (BAD_REQUEST_STATUS, BAD_REQUEST),
                "case {case:?}: expected {BAD_REQUEST_STATUS} {BAD_REQUEST}, got {answer:?}"
            );
            let expected = expected_report(&quoted(&map.pairs));
            assert_eq!(
                answer.message, expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                answer.message
            );
        }
    }
}

/// RULE: the refused create wrote NOTHING — no API, no channel namespace and no custom
/// domain is left behind, so the listings report only the fixture.
#[tokio::test]
async fn a_refused_create_leaves_no_resource_behind() {
    let router = router();
    let event_api_id = create_event_api(&router, "Api_added_tags_state", &["API_KEY"]).await;

    for create in creates(&event_api_id) {
        for (index, map) in refused_maps().into_iter().enumerate() {
            let name = unique_name(create.operation, index);
            let answer = call(
                &router,
                create.method,
                &create.path,
                Some((create.body)(&name, tag_map(&map.pairs))),
            )
            .await;
            assert_eq!(
                answer.status, BAD_REQUEST_STATUS,
                "case {} with {}: expected the row to be refused, got {answer:?}",
                create.operation, map.case
            );
        }
    }

    // (the listing, the member the listed resources arrive under, how many the fixture left)
    let listings: Vec<(String, &str, usize)> = vec![
        ("/v2/apis".to_string(), "apis", 1),
        ("/v1/apis".to_string(), "graphqlApis", 0),
        (
            format!("/v2/apis/{event_api_id}/channelNamespaces"),
            "channelNamespaces",
            0,
        ),
        ("/v1/domainnames".to_string(), "domainNameConfigs", 0),
    ];
    for (path, member, expected) in listings {
        let listed = call(&router, "GET", &path, None).await;
        assert_eq!(
            listed.status, 200,
            "case the listing {path:?}: expected 200, got {listed:?}"
        );
        let held = listed.body[member]
            .as_array()
            .map(Vec::len)
            .unwrap_or_default();
        assert_eq!(
            held, expected,
            "case the listing {path:?}: expected {expected} resources after the refused \
             creates, got {listed:?}"
        );
    }
}

/// RULE's other half: a map whose keys are all inside the declared bounds — each published
/// bound included — is served and round-trips, so the rows above are refused for the key
/// rather than for the operation. The one create whose success needs a certificate this
/// router cannot resolve is asserted by the refusal it does NOT take.
#[tokio::test]
async fn a_tag_key_inside_the_declared_length_round_trips() {
    let router = router();
    let event_api_id = create_event_api(&router, "Api_added_tags_served", &["API_KEY"]).await;

    for create in creates(&event_api_id) {
        for (index, map) in served_maps().into_iter().enumerate() {
            let case = format!("{} with {}", create.operation, map.case);
            let name = unique_name(create.operation, 100 + index);
            let answer = call(
                &router,
                create.method,
                &create.path,
                Some((create.body)(&name, tag_map(&map.pairs))),
            )
            .await;
            match create.answered_under {
                Some(member) => {
                    assert_eq!(
                        answer.status, 200,
                        "case {case:?}: expected the create to be served, got {answer:?}"
                    );
                    assert_eq!(
                        answer.body[member]["tags"],
                        tag_map(&map.pairs),
                        "case {case:?}: expected the tags to be reported back, got {answer:?}"
                    );
                }
                None => assert_ne!(
                    answer.message,
                    expected_report(&quoted(&map.pairs)),
                    "case {case:?}: expected no added-tags refusal, got {answer:?}"
                ),
            }
        }
    }
}

/// RULE's edge: the TAGGING surface keeps its own sentence for a key it refuses — the key
/// rule of a create is the create's, so adding this report did not change the answer
/// `TagResource` gives for the same key.
#[tokio::test]
async fn the_tagging_surface_keeps_its_own_sentence_for_a_refused_key() {
    let router = router();
    let created = call(
        &router,
        "POST",
        "/v1/apis",
        Some(json!({"name": "Api_added_tags_edge", "authenticationType": "API_KEY"})),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case \"fixture\": expected CreateGraphqlApi 200, got {created:?}"
    );
    let arn = created.body["graphqlApi"]["arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    let answer: Answer = call(
        &router,
        "POST",
        &format!("/v1/tags/{}", crate::resource_tags::encode_label(&arn)),
        Some(json!({"tags": {"": "empty-key"}})),
    )
    .await;
    assert_eq!(
        (answer.status, answer.error_type.as_str()),
        (BAD_REQUEST_STATUS, BAD_REQUEST),
        "case \"TagResource with the empty key\": expected {BAD_REQUEST_STATUS} \
         {BAD_REQUEST}, got {answer:?}"
    );
    assert!(
        !answer.message.contains(ADDED_TAGS_MEMBER),
        "case \"TagResource with the empty key\": expected the tagging surface's own \
         sentence, got {answer:?}"
    );
}
