// SPDX-License-Identifier: CC0-1.0

//! The VALUE half of a constraint clause stated about a COLLECTION member.
//!
//! The rule under test, over the whole class of collection members rather than one
//! recorded request: when a request breaks the `@length` bound the model declares on
//! a LIST or a MAP member, the clause states the collection the request carried —
//! a list as `[<element>, …]` and a map as `{<key>=<value>, …}` — in the same place a
//! clause about a scalar member states the scalar. Nothing about the clause is
//! otherwise this service's: the envelope (`<n> validation error(s) detected: `), the
//! lowerCamel member path and the requirement half
//! (`Member must have length less than or equal to <max>` /
//! `… greater than or equal to <min>`) are the framework's own, and the bounds are the
//! model's.
//!
//! What it is NOT: the count summary the framework's validating walk keeps for a value
//! it has no text rendering of (`<n> items`, `<n> entries`). That is wire text no
//! caller ever sent, so a client, a test or a support tool reading the message cannot
//! tell WHICH value was rejected.
//!
//! The rows differ along the collection's KIND (a list of scalars, a list of
//! structures, a map), along where the request carries it (a JSON body member, a
//! repeated query parameter), along the bound that was broken (the declared minimum
//! and the declared maximum), along the operation, and along the size of the
//! collection (empty, 51 and 101 elements) — the recorded case, 51 application
//! identifiers, is one row. Every bound is the model's own
//! (`smithy_query(query="shape", shape="Identifiers,LocationConfigurations,Tags,TagKeyList,LocationsList")`:
//! `Identifiers` 1..50, `LocationConfigurations` 1..100, `Tags` 1..50, `TagKeyList`
//! 0..50, `LocationsList` 1..100).

use serde_json::{json, Value};

use super::stream_workflow::{as_label, call, emulator, ACCOUNT, REGION};

/// The wire error code of this service's input-validation refusal.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// A `ResourceArn` the tagging operations accept: the `Arn` shape is modelled
/// `length 1..128, pattern ^arn:aws:gameliftstreams:([^:\n]*):([0-9]{12}):([^:\n]*)$`,
/// and a value that does not match that pattern is this API's `BadRequestException`
/// rather than a constraint clause.
fn tagged_resource() -> String {
    format!("arn:aws:gameliftstreams:{REGION}:{ACCOUNT}:application/a-1")
}

/// `elements` as an AWS constraint clause quotes a list.
fn as_list(elements: &[String]) -> String {
    format!("[{}]", elements.join(", "))
}

/// `entries` as an AWS constraint clause quotes a map, in key order.
fn as_map(entries: &[(String, String)]) -> String {
    let mut ordered: Vec<&(String, String)> = entries.iter().collect();
    ordered.sort_by(|left, right| left.0.cmp(&right.0));
    let rendered: Vec<String> = ordered
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    format!("{{{}}}", rendered.join(", "))
}

/// The requirement half of a clause about a collection below its declared minimum.
fn at_least(min: usize) -> String {
    format!("Member must have length greater than or equal to {min}")
}

/// The requirement half of a clause about a collection above its declared maximum.
fn at_most(max: usize) -> String {
    format!("Member must have length less than or equal to {max}")
}

/// `count` well-formed application identifiers (`Identifier`: `length 1..128, pattern
/// ^(^[a-zA-Z0-9-]+$)|(^arn:…$)$`), so the only rule the request breaks is the list's
/// own bound.
fn application_ids(count: usize) -> Vec<String> {
    (0..count).map(|at| format!("a-{at:08}")).collect()
}

/// `count` tag keys (`TagKey`: `length 1..128`).
fn tag_keys(count: usize) -> Vec<String> {
    (0..count).map(|at| format!("tag-{at:03}")).collect()
}

/// `count` location names (`LocationsList`'s member is an unconstrained string).
fn location_names(count: usize) -> Vec<String> {
    (0..count).map(|at| format!("loc-{at:03}")).collect()
}

/// `values` as a repeated query parameter, the form restJson1 binds an `@httpQuery`
/// list in.
fn repeated(parameter: &str, values: &[String]) -> String {
    values
        .iter()
        .map(|value| format!("{parameter}={value}"))
        .collect::<Vec<String>>()
        .join("&")
}

/// Assert one answer is a 400 `ValidationException` and return the modelled `Message`
/// it carries.
fn validation_message(case: &str, status: u16, body: &Value) -> String {
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400, got {status} {body}"
    );
    assert_eq!(
        body.get("__type").and_then(Value::as_str),
        Some(VALIDATION_EXCEPTION),
        "case {case:?}: expected a {VALIDATION_EXCEPTION} body, got {body}"
    );
    body.get("Message")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: no modelled Message member in {body}"))
        .to_string()
}

/// One collection clause: the case name, the request, and the member path, the
/// collection as the clause must quote it, and the requirement it must state.
type Row = (String, &'static str, String, Option<Value>, &'static str, String, String);

#[tokio::test]
async fn a_collection_length_clause_quotes_the_collection_that_was_sent() {
    let router = emulator();
    let resource = as_label(&tagged_resource());

    let over_the_identifier_maximum = application_ids(51);
    let over_the_tag_key_maximum = tag_keys(51);
    let over_the_location_maximum = location_names(101);
    let over_the_tag_maximum: Vec<(String, String)> = tag_keys(51)
        .into_iter()
        .map(|key| {
            let value = format!("{key}-value");
            (key, value)
        })
        .collect();
    let tags_over_the_maximum: Value = Value::Object(
        over_the_tag_maximum
            .iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            .collect(),
    );

    let rows: Vec<Row> = vec![
        // ---- a body list of scalars, over the maximum: the recorded case ----
        (
            "AssociateApplications one application identifier past the maximum".to_string(),
            "POST",
            "/streamgroups/sg-1/associations".to_string(),
            Some(json!({"ApplicationIdentifiers": over_the_identifier_maximum.clone()})),
            "applicationIdentifiers",
            as_list(&over_the_identifier_maximum),
            at_most(50),
        ),
        (
            "AssociateApplications with an empty application identifier list".to_string(),
            "POST",
            "/streamgroups/sg-1/associations".to_string(),
            Some(json!({"ApplicationIdentifiers": []})),
            "applicationIdentifiers",
            "[]".to_string(),
            at_least(1),
        ),
        // ---- the same list on the mirror operation, under the minimum ----
        (
            "DisassociateApplications with an empty application identifier list".to_string(),
            "POST",
            "/streamgroups/sg-1/disassociations".to_string(),
            Some(json!({"ApplicationIdentifiers": []})),
            "applicationIdentifiers",
            "[]".to_string(),
            at_least(1),
        ),
        (
            "DisassociateApplications one application identifier past the maximum".to_string(),
            "POST",
            "/streamgroups/sg-1/disassociations".to_string(),
            Some(json!({"ApplicationIdentifiers": over_the_identifier_maximum.clone()})),
            "applicationIdentifiers",
            as_list(&over_the_identifier_maximum),
            at_most(50),
        ),
        // ---- a body list of STRUCTURES, under the minimum ----
        (
            "AddStreamGroupLocations with an empty location configuration list".to_string(),
            "POST",
            "/streamgroups/sg-1/locations".to_string(),
            Some(json!({"LocationConfigurations": []})),
            "locationConfigurations",
            "[]".to_string(),
            at_least(1),
        ),
        (
            "CreateStreamGroup with an empty location configuration list".to_string(),
            "POST",
            "/streamgroups".to_string(),
            Some(json!({
                "Description": "empty-locations",
                "StreamClass": "gen5n_ultra",
                "LocationConfigurations": [],
            })),
            "locationConfigurations",
            "[]".to_string(),
            at_least(1),
        ),
        // ---- a body MAP, at both bounds ----
        (
            "TagResource with an empty tag map".to_string(),
            "POST",
            format!("/tags/{resource}"),
            Some(json!({"Tags": {}})),
            "tags",
            "{}".to_string(),
            at_least(1),
        ),
        (
            "TagResource one tag past the maximum".to_string(),
            "POST",
            format!("/tags/{resource}"),
            Some(json!({"Tags": tags_over_the_maximum})),
            "tags",
            as_map(&over_the_tag_maximum),
            at_most(50),
        ),
        // ---- a QUERY-bound list, over the maximum ----
        (
            "UntagResource one tag key past the maximum".to_string(),
            "DELETE",
            format!(
                "/tags/{resource}?{}",
                repeated("tagKeys", &over_the_tag_key_maximum)
            ),
            None,
            "tagKeys",
            as_list(&over_the_tag_key_maximum),
            at_most(50),
        ),
        (
            "RemoveStreamGroupLocations one location past the maximum".to_string(),
            "DELETE",
            format!(
                "/streamgroups/sg-1/locations?{}",
                repeated("locations", &over_the_location_maximum)
            ),
            None,
            "locations",
            as_list(&over_the_location_maximum),
            at_most(100),
        ),
    ];

    for (case, method, path, body, member, collection, requirement) in &rows {
        let (status, got) = call(&router, method, path, body.clone()).await;
        let message = validation_message(case, status, &got);
        let expected = format!(
            "1 validation error detected: Value '{collection}' at '{member}' failed to \
             satisfy constraint: {requirement}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected the clause to quote the collection that was sent, got \
             {message:?}"
        );
        assert!(
            !message.contains(" items'") && !message.contains(" entries'"),
            "case {case:?}: a count summary is text no caller sent, got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_list_of_structures_past_its_maximum_is_quoted_whole() {
    let router = emulator();
    // One element past `LocationConfigurations`' declared maximum of 100, each a
    // modelled structure rather than a scalar: the clause quotes the collection, so
    // every element the request carried is in it.
    let configurations: Vec<Value> = (0..101)
        .map(|at| json!({"LocationName": format!("loc-{at:03}"), "AlwaysOnCapacity": 1}))
        .collect();
    let case = "AddStreamGroupLocations one location configuration past the maximum";

    let (status, got) = call(
        &router,
        "POST",
        "/streamgroups/sg-1/locations",
        Some(json!({"LocationConfigurations": configurations})),
    )
    .await;
    let message = validation_message(case, status, &got);

    assert!(
        message.starts_with("1 validation error detected: Value '["),
        "case {case:?}: expected the clause to open by quoting the list, got {message:?}"
    );
    assert!(
        message.ends_with(&format!(
            "' at 'locationConfigurations' failed to satisfy constraint: {}",
            at_most(100)
        )),
        "case {case:?}: expected the member path and the declared maximum, got {message:?}"
    );
    assert_eq!(
        message.matches("locationName=loc-").count(),
        101,
        "case {case:?}: every element sent is part of the quoted list, got {message:?}"
    );
    assert!(
        !message.contains("101 items"),
        "case {case:?}: a count summary is text no caller sent, got {message:?}"
    );
}

#[tokio::test]
async fn a_collection_within_its_bounds_states_no_clause_about_itself() {
    let router = emulator();
    // The other side of the same rule: a collection at the edge of its declared
    // bounds breaks nothing, so the request is served (or refused for a reason of its
    // own) rather than answered with a length clause. 50 identifiers is the maximum
    // `Identifiers` admits and 100 locations the maximum `LocationsList` does.
    let at_the_identifier_maximum = application_ids(50);
    let at_the_location_maximum = location_names(100);

    let (status, got) = call(
        &router,
        "POST",
        "/streamgroups/sg-1/associations",
        Some(json!({"ApplicationIdentifiers": at_the_identifier_maximum})),
    )
    .await;
    assert_ne!(
        status, 400,
        "case \"AssociateApplications at the maximum\": the list is within its bound, got \
         {status} {got}"
    );

    let (status, got) = call(
        &router,
        "DELETE",
        &format!(
            "/streamgroups/sg-1/locations?{}",
            repeated("locations", &at_the_location_maximum)
        ),
        None,
    )
    .await;
    assert_ne!(
        status, 400,
        "case \"RemoveStreamGroupLocations at the maximum\": the list is within its bound, \
         got {status} {got}"
    );
}
