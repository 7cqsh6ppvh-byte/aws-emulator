// SPDX-License-Identifier: CC0-1.0

//! `UntagResource` with NO `TagKeys` on the query string, driven over the real `restJson1`
//! front door.
//!
//! RULE: a request whose method and path are the ones an operation of this service binds IS
//! that operation's request. `TagKeys` is `@required` and bound to the query string
//! (`smithy_query(query="operation", operation="UntagResource")`), and a list bound to the
//! query string travels as one parameter per element — so a caller naming no key at all sends
//! no parameter, and the framework's REST route lookup, which selects a candidate route only
//! when its required bindings are present, matches the request to nothing. Such a request is
//! still that operation's: it is refused 400 `ValidationException` with the absent-member
//! sentence naming the member, `1 validation error detected: Value null at 'tagKeys' failed
//! to satisfy constraint: Member must not be null`, and never with the `501 NotImplemented`
//! this emulator reserves for a request nothing serves. Because the refusal is raised before
//! the handler runs, a refused removal takes no tag off.
//!
//! The rows span the shapes "the request carries no `TagKeys`" takes on the wire — no query
//! string at all, an empty one, another parameter, a parameter whose name merely starts with
//! the bound one, several unrelated parameters, and the bound name in the wrong case — because
//! the route lookup compares parameter NAMES. They are driven against two subjects: a group
//! that really carries tags and the built-in `default` group, so what the request addresses
//! never decides the answer.
//!
//! The controls either side matter as much: the SAME route with the parameter supplied serves
//! the removal and takes exactly the keys it names off — including a list at the member's own
//! maximum of 200 keys (`TagKeyList` `@length 0..200`) — and a request that addresses no route
//! of this service keeps the protocol's own routing answer, so the rule cannot turn every
//! unrouted request into a refusal.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire_harness::{
    call, encode_label, error_code, error_message, list_tags, scheduler_router, tags_of,
};

/// The member the refusal names, spelled the way the walk spells a member path.
const TAG_KEYS_MEMBER: &str = "tagKeys";

/// How many keys one removal may name (`TagKeyList` `@length 0..200`).
const TAG_KEYS_CAP: usize = 200;

/// The sentence a request that supplied nothing for the member is refused with: the
/// FRAMEWORK's own, so this suite cannot word it differently from the boundary that raises
/// it.
fn absent_member_sentence() -> String {
    format!(
        "1 validation error detected: Value null at '{TAG_KEYS_MEMBER}' failed to satisfy \
         constraint: Member must not be null"
    )
}

/// The shapes "the request carries no `TagKeys`" takes on the wire, as `(case, query)`.
const ABSENT_QUERIES: &[(&str, &str)] = &[
    ("no query string at all", ""),
    ("an empty query string", "?"),
    ("a query carrying only another parameter", "?ResourceArn=env"),
    (
        "a parameter whose name only starts with the bound one",
        "?TagKeysExtra=env",
    ),
    ("several unrelated parameters", "?first=1&second=2"),
    ("the bound name in another case", "?tagkeys=env"),
];

/// The tags every subject starts from: more than one pair, so a refusal that removed some
/// keys and a removal that removed all of them are both visible.
fn starting_tags() -> Vec<(&'static str, &'static str)> {
    vec![("env", "prod"), ("team", "nightly"), ("owner", "ops")]
}

/// [`starting_tags`] as the map a reader reports.
fn starting_map() -> BTreeMap<String, String> {
    starting_tags()
        .into_iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

/// Put `tags` on the group `arn` carries.
async fn given_tags(router: &MultiServiceRouter, case: &str, arn: &str, tags: &[(&str, &str)]) {
    let tags: Vec<Value> = tags
        .iter()
        .map(|(key, value)| json!({ "Key": key, "Value": value }))
        .collect();
    let (status, answer) = call(
        router,
        "POST",
        &format!("/tags/{}", encode_label(arn)),
        Some(json!({ "Tags": tags })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: seeding the tags, got {status} {answer}"
    );
}

/// Create the schedule group `name` and answer the ARN it reports.
async fn given_group(router: &MultiServiceRouter, name: &str) -> String {
    let (status, answer) = call(router, "POST", &format!("/schedule-groups/{name}"), None).await;
    assert_eq!(
        status, 200,
        "setup: CreateScheduleGroup {name} got {status} {answer}"
    );
    answer["ScheduleGroupArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: no ScheduleGroupArn in {answer}"))
        .to_string()
}

/// The ARN of the built-in `default` group, which no request creates.
async fn default_group_arn(router: &MultiServiceRouter) -> String {
    let (status, answer) = call(router, "GET", "/schedule-groups/default", None).await;
    assert_eq!(
        status, 200,
        "setup: GetScheduleGroup default got {status} {answer}"
    );
    answer["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: no Arn in {answer}"))
        .to_string()
}

/// `DELETE /tags/{ResourceArn}` naming `keys`, one parameter per key.
async fn untag(router: &MultiServiceRouter, arn: &str, keys: &[String]) -> (u16, Value) {
    let query: Vec<String> = keys
        .iter()
        .map(|key| format!("TagKeys={}", encode_label(key)))
        .collect();
    let separator = if query.is_empty() { "" } else { "?" };
    let uri = format!(
        "/tags/{}{separator}{}",
        encode_label(arn),
        query.join("&")
    );
    call(router, "DELETE", &uri, None).await
}

#[tokio::test]
async fn a_removal_naming_no_tag_key_is_refused_as_a_bad_request() {
    let router = scheduler_router();
    let group = given_group(&router, "untag-keys").await;
    let default = default_group_arn(&router).await;
    for (case, arn) in [("a created group", &group), ("the default group", &default)] {
        given_tags(&router, case, arn, &starting_tags()).await;
    }

    for (subject, arn) in [("a created group", &group), ("the default group", &default)] {
        for (row, query) in ABSENT_QUERIES {
            let case = format!("{subject} / {row}");
            let uri = format!("/tags/{}{query}", encode_label(arn));
            let (status, answer) = call(&router, "DELETE", &uri, None).await;
            assert_eq!(
                (status, error_code(&answer).as_str()),
                (400, "ValidationException"),
                "case {case:?} (DELETE {uri}): a removal naming no key is the modelled client \
                 refusal, got {status} {answer}"
            );
            assert_eq!(
                error_message(&answer),
                absent_member_sentence(),
                "case {case:?}: expected {:?}, got {:?}",
                absent_member_sentence(),
                error_message(&answer)
            );

            // Refused before the handler ran, so every stored pair is still there.
            let (_, read) = list_tags(&router, arn).await;
            assert_eq!(
                tags_of(&read),
                starting_map(),
                "case {case:?}: a refused removal must leave the stored set alone, got {read}"
            );
        }

        // The control: the SAME route with the parameter supplied serves the removal and
        // takes exactly the key it names off — so the refusals above report a bad request,
        // not a missing route.
        let case = format!("{subject} / the parameter supplied");
        let removed = "env".to_string();
        let (status, answer) = untag(&router, arn, std::slice::from_ref(&removed)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the route is implemented and serves the removal, got {status} \
             {answer}"
        );
        let mut want = starting_map();
        want.remove(&removed);
        let (_, read) = list_tags(&router, arn).await;
        assert_eq!(
            tags_of(&read),
            want,
            "case {case:?}: the removal must take exactly the key it names off, got {read}"
        );
    }
}

#[tokio::test]
async fn a_removal_at_the_members_maximum_removes_exactly_the_keys_it_names() {
    let router = scheduler_router();
    let arn = given_group(&router, "untag-keys-cap").await;

    // What the group HOLDS is bounded by this service's per-resource tag cap
    // (`tests/all/tags_per_resource_cap.rs`), so the keys the removal names are mostly keys
    // the group does not hold — which is the point: a removal names keys, and only the ones
    // held go away.
    let held: Vec<(String, String)> = (0..40)
        .map(|index| (format!("k{index}"), format!("v{index}")))
        .chain([("kept".to_string(), "value".to_string())])
        .collect();
    let seeded: Vec<(&str, &str)> = held
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    given_tags(&router, "the maximum removal", &arn, &seeded).await;

    let named: Vec<String> = (0..TAG_KEYS_CAP).map(|index| format!("k{index}")).collect();
    let (status, answer) = untag(&router, &arn, &named).await;
    assert_eq!(
        status, 200,
        "case \"a removal naming the maximum number of keys\": expected it served, got \
         {status} {answer}"
    );
    let (_, read) = list_tags(&router, &arn).await;
    assert_eq!(
        tags_of(&read),
        BTreeMap::from([("kept".to_string(), "value".to_string())]),
        "case \"a removal naming the maximum number of keys\": expected exactly the named \
         keys removed, got {read}"
    );
}

#[tokio::test]
async fn a_request_addressing_no_route_of_this_service_keeps_the_protocols_routing_answer() {
    let router = scheduler_router();
    let arn = given_group(&router, "untag-keys-routing").await;
    let tags = format!("/tags/{}", encode_label(&arn));

    // (case, method, target): every row addresses no modelled route of this service — a path
    // no route matches, the tagging collection with no label, a segment past the route's
    // path, and a method no route of that path has.
    for (case, method, target) in [
        (
            "a path no route of this service matches",
            "GET",
            "/nothing-here".to_string(),
        ),
        ("the tagging path with no resource", "DELETE", "/tags".to_string()),
        (
            "a segment past the tagging route's path",
            "DELETE",
            format!("{tags}/extra"),
        ),
        ("a method the tagging route does not have", "PATCH", tags.clone()),
    ] {
        let (status, answer) = call(&router, method, &target, None).await;
        assert_eq!(
            (status, error_code(&answer).as_str()),
            (501, "NotImplemented"),
            "case {case:?} ({method} {target}): a request naming no modelled operation keeps \
             the protocol's routing answer, got {status} {answer}"
        );
    }
}
