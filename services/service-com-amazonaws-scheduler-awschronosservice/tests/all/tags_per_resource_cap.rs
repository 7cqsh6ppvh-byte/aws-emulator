// SPDX-License-Identifier: CC0-1.0

//! The PER-RESOURCE tag cap of this service, driven over the real `restJson1` front door at
//! every entry point that puts tags on a resource.
//!
//! Two bounds stand over a tag write, and this suite spans the difference between them:
//!
//! 1. the `@length` of the LIST one request sends them in — `TagList` is modelled
//!    `length 0..200` (`smithy_query(query="shape", shape="com.amazonaws.scheduler#TagList")`),
//!    which `CreateScheduleGroup$Tags` and `TagResource$Tags` both target — a modelled
//!    constraint, so it is answered at the request boundary with the counted
//!    `ValidationException` envelope naming the member and the bound, quoting the list the
//!    request carried;
//! 2. the cap on the SET the resource ends up holding, which is the service's own and is
//!    reached only by a request the list bound admits: a request that would leave a
//!    resource holding more than fifty tags is refused 400 `ValidationException` with
//!    "The request exceeds the maximum number of tags allowed per resource." — fixed text,
//!    naming neither the cap nor the resource nor the keys.
//!
//! The rows span the two bounds around their boundary (the cap exactly, one past it, the
//! list maximum, one past that), both entry points, and the two ways a set grows past the
//! cap — one request, or a merge onto a resource that already holds tags. Nothing a refused
//! request named reaches the resource, which the reads after each row assert.

use smithy_server_runtime::MultiServiceRouter;

use crate::wire_harness::{
    call, clause, encode_label, envelope, error_code, error_message, group_arn, list_tags,
    scheduler_router, tags_of, REGION,
};

/// The cap on the tag set ONE resource of this service holds.
const CAP: usize = 50;

/// The `@length` maximum of the list one request sends tags in.
const LIST_MAXIMUM: usize = 200;

/// The sentence a request that would carry a resource past [`CAP`] is refused with.
const CAP_REFUSAL: &str = "The request exceeds the maximum number of tags allowed per resource.";

/// `count` distinct tags, as the wire spells them.
fn tags(count: usize) -> Vec<serde_json::Value> {
    (0..count)
        .map(|index| {
            serde_json::json!({ "Key": format!("key{index:03}"), "Value": format!("value{index:03}") })
        })
        .collect()
}

/// The clause the boundary states for a list of `count` tags past the modelled maximum: the
/// list as a clause quotes it, at `member`, against the bound.
fn list_bound_message(count: usize, member: &str) -> String {
    let rendered: Vec<String> = (0..count)
        .map(|index| format!("Tag(key=key{index:03}, value=value{index:03})"))
        .collect();
    envelope(&[clause(
        &format!("[{}]", rendered.join(", ")),
        member,
        &format!("Member must have length less than or equal to {LIST_MAXIMUM}"),
    )])
}

/// `POST /schedule-groups/{name}` carrying `count` tags.
async fn create_group_with(
    router: &MultiServiceRouter,
    name: &str,
    count: usize,
) -> (u16, serde_json::Value) {
    call(
        router,
        "POST",
        &format!("/schedule-groups/{name}"),
        Some(serde_json::json!({ "Tags": tags(count) })),
    )
    .await
}

/// `POST /tags/{ResourceArn}` carrying `count` tags.
async fn tag_with(
    router: &MultiServiceRouter,
    arn: &str,
    count: usize,
) -> (u16, serde_json::Value) {
    call(
        router,
        "POST",
        &format!("/tags/{}", encode_label(arn)),
        Some(serde_json::json!({ "Tags": tags(count) })),
    )
    .await
}

#[tokio::test]
async fn a_create_past_the_per_resource_cap_is_refused_and_mints_nothing() {
    let router = scheduler_router();

    // (case, the tag count, the answer expected). The cap and the list maximum, each at
    // its boundary and one past it.
    let rows: [(&str, usize, Option<String>); 5] = [
        ("no tags at all", 0, None),
        ("the cap exactly", CAP, None),
        (
            "one tag past the cap",
            CAP + 1,
            Some(CAP_REFUSAL.to_string()),
        ),
        (
            "the list maximum, far past the cap",
            LIST_MAXIMUM,
            Some(CAP_REFUSAL.to_string()),
        ),
        (
            "one tag past the list maximum, where the modelled bound answers first",
            LIST_MAXIMUM + 1,
            Some(list_bound_message(LIST_MAXIMUM + 1, "tags")),
        ),
    ];

    for (index, (case, count, refusal)) in rows.into_iter().enumerate() {
        let name = format!("cap-group-{index}");
        let (status, answer) = create_group_with(&router, &name, count).await;
        match refusal {
            None => {
                assert_eq!(
                    (status, answer.get("ScheduleGroupArn").and_then(serde_json::Value::as_str)),
                    (200, Some(group_arn(REGION, &name).as_str())),
                    "case {case:?}: expected the group minted, got {status} {answer}"
                );
                let (status, listed) = list_tags(&router, &group_arn(REGION, &name)).await;
                assert_eq!(
                    (status, tags_of(&listed).len()),
                    (200, count),
                    "case {case:?}: expected the tags the create stated, got {status} {listed}"
                );
            }
            Some(expected) => {
                let message = error_message(&answer);
                assert_eq!(
                    (status, error_code(&answer).as_str(), message.as_str()),
                    (400, "ValidationException", expected.as_str()),
                    "case {case:?}: expected the create refused, got {status} {answer}"
                );
                // A refused create mints nothing, so the name it asked for is still free.
                let (status, read) =
                    call(&router, "GET", &format!("/schedule-groups/{name}"), None).await;
                assert_eq!(
                    (status, error_code(&read).as_str()),
                    (404, "ResourceNotFoundException"),
                    "case {case:?}: a refused create must mint nothing, got {status} {read}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_merge_that_would_carry_a_group_past_the_cap_is_refused_and_stores_nothing() {
    let router = scheduler_router();
    let name = "cap-merge";
    // The group is minted holding one tag under the cap, so the merge below is what
    // crosses it: the cap is on the resulting SET, not on one request's list.
    let (status, answer) = create_group_with(&router, name, CAP - 1).await;
    assert_eq!(
        status, 200,
        "setup: a create one tag under the cap must be accepted, got {status} {answer}"
    );
    let arn = group_arn(REGION, name);

    // One more distinct key lands exactly on the cap...
    let (status, answer) = call(
        &router,
        "POST",
        &format!("/tags/{}", encode_label(&arn)),
        Some(serde_json::json!({ "Tags": [{ "Key": "last", "Value": "held" }] })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the key that lands on the cap\": got {status} {answer}"
    );

    // ...and the next one is past it, whether the request states one key or many, and
    // whether or not it also re-states keys the group already holds.
    for (case, body) in [
        (
            "one new key past the cap",
            serde_json::json!({ "Tags": [{ "Key": "over", "Value": "one too many" }] }),
        ),
        (
            "a new key beside one the group already holds",
            serde_json::json!({ "Tags": [
                { "Key": "key000", "Value": "replaced" },
                { "Key": "over", "Value": "one too many" }
            ] }),
        ),
    ] {
        let (status, answer) = call(
            &router,
            "POST",
            &format!("/tags/{}", encode_label(&arn)),
            Some(body),
        )
        .await;
        let message = error_message(&answer);
        assert_eq!(
            (status, error_code(&answer).as_str(), message.as_str()),
            (400, "ValidationException", CAP_REFUSAL),
            "case {case:?}: expected the merge refused, got {status} {answer}"
        );
    }

    // Nothing the refused merges named reached the group: it still holds exactly the set
    // that was admitted, with the value the admitted writes left.
    let (status, listed) = list_tags(&router, &arn).await;
    let held = tags_of(&listed);
    assert_eq!(
        (
            status,
            held.len(),
            held.get("key000").map(String::as_str),
            held.get("over").map(String::as_str)
        ),
        (200, CAP, Some("value000"), None),
        "expected the admitted set untouched, got {status} {held:?}"
    );

    // A key the group already holds is no new key, so re-tagging it at the cap is
    // admitted and replaces its value.
    let (status, answer) = call(
        &router,
        "POST",
        &format!("/tags/{}", encode_label(&arn)),
        Some(serde_json::json!({ "Tags": [{ "Key": "key000", "Value": "replaced" }] })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"replacing a held key at the cap\": got {status} {answer}"
    );
    let (status, listed) = list_tags(&router, &arn).await;
    let held = tags_of(&listed);
    assert_eq!(
        (status, held.len(), held.get("key000").map(String::as_str)),
        (200, CAP, Some("replaced")),
        "case \"replacing a held key at the cap\": got {status} {held:?}"
    );
}

#[tokio::test]
async fn the_list_bound_is_stated_at_the_member_each_entry_point_sends_it_in() {
    let router = scheduler_router();
    let name = "cap-list-bound";
    let (status, answer) = create_group_with(&router, name, 1).await;
    assert_eq!(
        status, 200,
        "setup: CreateScheduleGroup must succeed, got {status} {answer}"
    );
    let arn = group_arn(REGION, name);

    // The modelled bound belongs to `TagList`, which both entry points target, so both
    // state the same clause — at the member each of them sends the list in.
    let (status, answer) = tag_with(&router, &arn, LIST_MAXIMUM + 1).await;
    let message = error_message(&answer);
    let expected = list_bound_message(LIST_MAXIMUM + 1, "tags");
    assert_eq!(
        (status, error_code(&answer).as_str(), message.as_str()),
        (400, "ValidationException", expected.as_str()),
        "case \"TagResource one past the list maximum\": got {status} {answer}"
    );

    // ...and the group kept the one tag it was minted with.
    let (status, listed) = list_tags(&router, &arn).await;
    assert_eq!(
        (status, tags_of(&listed).len()),
        (200, 1),
        "expected the minted tag alone, got {status} {listed}"
    );
}
