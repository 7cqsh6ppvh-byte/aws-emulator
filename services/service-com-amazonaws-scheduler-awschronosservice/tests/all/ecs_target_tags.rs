// SPDX-License-Identifier: CC0-1.0

//! The TAGS an ECS target's parameters carry, driven over the real `restJson1` front door on
//! BOTH operations that write a schedule and read back through `GetSchedule`.
//!
//! RULE: EventBridge Scheduler does not hold `EcsParameters$Tags` to the bounds the model's
//! own tagging shapes declare for a schedule GROUP's tags (`Tags` -> `TagMap`, key `TagKey`
//! `@length 1..128`, value `TagValue` `@length 1..256`: `smithy_query(query="shape",
//! shape="com.amazonaws.scheduler#Tags,com.amazonaws.scheduler#TagMap")`). What it holds
//! that member to is its own:
//!
//! * a tag VALUE is held to no length at all — it is stored and read back unchanged, whatever
//!   its length;
//! * a tag KEY may not exceed 128 characters, and a longer one is refused 400
//!   `ValidationException` with the service's own sentence `ECS tag key must not exceed 128
//!   characters.` — fixed text, with no variable part;
//! * how MANY tags the member takes stays its own modelled bound (`@length max 50`), stated
//!   in the clause the boundary states one in.
//!
//! A refused write stores nothing and changes nothing: the create's schedule is reported
//! missing by name, and the update leaves the stored schedule on the tags the last accepted
//! write left on it.
//!
//! The rows span the class rather than the one recorded request: the key's length either side
//! of the cap (and far past it), which tag of the list carries the offending key, the value's
//! length either side of the bound the model's tag shape declares and well past it, a key and
//! a value that are both long, and the number of tags either side of the member's own
//! maximum.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire_harness::{call, clause, envelope, error_code, error_message, scheduler_router};

/// The cluster an ECS target names, and the task definition its parameters run.
const CLUSTER: &str = "arn:aws:ecs:eu-west-2:000000000000:cluster/nightly";
const TASK_DEFINITION: &str = "arn:aws:ecs:eu-west-2:000000000000:task-definition/roll-up:1";

/// The role every target below is invoked with.
const ROLE: &str = "arn:aws:iam::000000000000:role/r";

/// The longest tag key this service takes, in characters.
const KEY_CAP: usize = 128;

/// How many tags the member admits (`EcsParameters$Tags` `@length max 50`).
const TAG_CAP: usize = 50;

/// The member path a clause about those tags names them by.
const TAGS_PATH: &str = "target.ecsParameters.tags";

/// The one sentence this service refuses an over-long tag KEY with.
const KEY_REFUSAL: &str = "ECS tag key must not exceed 128 characters.";

/// One tag, as the member carries one: a map of one key to one value.
fn tag(key: &str, value: &str) -> Value {
    let mut entries = Map::new();
    entries.insert(key.to_string(), Value::String(value.to_string()));
    Value::Object(entries)
}

/// The tags a seeded schedule carries, which a refused update has to leave on it.
fn seeded_tags() -> Value {
    Value::Array(vec![tag("owner", "nightly")])
}

/// A write body whose ECS target carries `tags`.
fn body(tags: &Value) -> Value {
    json!({
        "ScheduleExpression": "rate(1 day)",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "State": "DISABLED",
        "Target": {
            "Arn": CLUSTER,
            "RoleArn": ROLE,
            "EcsParameters": { "TaskDefinitionArn": TASK_DEFINITION, "Tags": tags }
        }
    })
}

/// The tags `GetSchedule` reports for the schedule `name` — an absent member read as the
/// empty list it stands for — or `None` for a schedule this service does not hold.
async fn read_tags(router: &MultiServiceRouter, name: &str) -> Option<Value> {
    let (status, read) = call(router, "GET", &format!("/schedules/{name}"), None).await;
    (status == 200).then(|| match &read["Target"]["EcsParameters"]["Tags"] {
        Value::Null => Value::Array(Vec::new()),
        tags => tags.clone(),
    })
}

/// Seed the schedule every row's update is applied to.
async fn seeded(router: &MultiServiceRouter, name: &str) {
    let (status, answer) = call(
        router,
        "POST",
        &format!("/schedules/{name}"),
        Some(body(&seeded_tags())),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateSchedule {name} must succeed, got {status} {answer}"
    );
}

/// One row: what the tags are, and the sentence a write stating them is refused with (`None`
/// for a row this service stores).
struct Row {
    case: String,
    tags: Value,
    refused_with: Option<String>,
}

/// The tag list as a clause quotes it: `[{<key>=<value>, …}, …]`, the maps in the order the
/// request carried them and each map's entries in key order.
fn rendered_tags(tags: &Value) -> String {
    let rendered: Vec<String> = tags
        .as_array()
        .expect("the tags of a row are a list")
        .iter()
        .map(|tag| {
            let mut entries: Vec<String> = tag
                .as_object()
                .expect("one tag is a map")
                .iter()
                .map(|(key, value)| {
                    format!("{key}={}", value.as_str().expect("a string tag value"))
                })
                .collect();
            entries.sort();
            format!("{{{}}}", entries.join(", "))
        })
        .collect();
    format!("[{}]", rendered.join(", "))
}

/// The rows: the whole class, built here so the long keys and values are not written out
/// character by character.
fn rows() -> Vec<Row> {
    let long_key = "k".repeat(KEY_CAP + 1);
    let mut rows = vec![
        Row {
            case: "no tags at all".to_string(),
            tags: Value::Array(Vec::new()),
            refused_with: None,
        },
        Row {
            case: "a key one short of the cap".to_string(),
            tags: Value::Array(vec![tag(&"k".repeat(KEY_CAP - 1), "team-a")]),
            refused_with: None,
        },
        Row {
            case: "a key at the cap".to_string(),
            tags: Value::Array(vec![tag(&"k".repeat(KEY_CAP), "team-a")]),
            refused_with: None,
        },
        Row {
            case: "a key one past the cap".to_string(),
            tags: Value::Array(vec![tag(&long_key, "team-a")]),
            refused_with: Some(KEY_REFUSAL.to_string()),
        },
        Row {
            case: "a key far past the cap".to_string(),
            tags: Value::Array(vec![tag(&"k".repeat(KEY_CAP * 8), "team-a")]),
            refused_with: Some(KEY_REFUSAL.to_string()),
        },
        Row {
            case: "a later tag of the list carrying the long key".to_string(),
            tags: Value::Array(vec![tag("costcentre", "cc-1"), tag(&long_key, "team-a")]),
            refused_with: Some(KEY_REFUSAL.to_string()),
        },
        Row {
            case: "a long key beside a long value".to_string(),
            tags: Value::Array(vec![tag(&long_key, &"v".repeat(257))]),
            refused_with: Some(KEY_REFUSAL.to_string()),
        },
    ];

    // A tag VALUE is held to no length at all: the lengths either side of the bound the
    // model's `TagValue` declares, and well past it.
    for length in [1_usize, 255, 256, 257, 1024, 4096] {
        rows.push(Row {
            case: format!("a value of {length} characters"),
            tags: Value::Array(vec![tag("costcentre", &"v".repeat(length))]),
            refused_with: None,
        });
    }

    // How MANY tags: the member's own modelled bound, either side of its maximum.
    for count in [TAG_CAP - 1, TAG_CAP, TAG_CAP + 1] {
        let tags = Value::Array(
            (0..count)
                .map(|index| tag(&format!("k{index}"), "v"))
                .collect(),
        );
        let refused_with = (count > TAG_CAP).then(|| {
            envelope(&[clause(
                &rendered_tags(&tags),
                TAGS_PATH,
                &format!("Member must have length less than or equal to {TAG_CAP}"),
            )])
        });
        rows.push(Row {
            case: format!("{count} tags"),
            tags,
            refused_with,
        });
    }
    rows
}

#[tokio::test]
async fn an_ecs_targets_task_tags_are_held_to_what_this_service_takes() {
    let router = scheduler_router();
    let held = "held.ecs-tags";
    seeded(&router, held).await;

    for (index, row) in rows().iter().enumerate() {
        let Row {
            case,
            tags,
            refused_with,
        } = row;
        let name = format!("ecs-tags-{index}");

        let (status, answer) = call(
            &router,
            "POST",
            &format!("/schedules/{name}"),
            Some(body(tags)),
        )
        .await;
        match refused_with {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: CreateSchedule must store it, got {status} {answer}"
                );
                // Read back through the implemented reader: every tag comes back exactly as
                // it was written, whatever the value's length.
                let read = read_tags(&router, &name).await;
                assert_eq!(
                    read.as_ref(),
                    Some(tags),
                    "case {case:?}: expected the tags read back unchanged, got {read:?}"
                );
            }
            Some(sentence) => {
                assert_eq!(
                    (status, error_code(&answer).as_str()),
                    (400, "ValidationException"),
                    "case {case:?}: CreateSchedule must refuse it 400 ValidationException, \
                     got {status} {answer}"
                );
                assert_eq!(
                    error_message(&answer),
                    *sentence,
                    "case {case:?}: expected {sentence:?}, got {:?}",
                    error_message(&answer)
                );
                let (read_status, read) =
                    call(&router, "GET", &format!("/schedules/{name}"), None).await;
                assert_eq!(
                    (read_status, error_code(&read).as_str()),
                    (404, "ResourceNotFoundException"),
                    "case {case:?}: a refused create stores nothing, got {read_status} {read}"
                );
            }
        }

        // The same rule on the other write path, against a schedule that already holds tags.
        let (status, answer) =
            call(&router, "PUT", &format!("/schedules/{held}"), Some(body(tags))).await;
        match refused_with {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: UpdateSchedule must apply it, got {status} {answer}"
                );
                let read = read_tags(&router, held).await;
                assert_eq!(
                    read.as_ref(),
                    Some(tags),
                    "case {case:?}: expected the update applied, got {read:?}"
                );
                // Put the held schedule back where the next row expects to find it.
                let (status, answer) = call(
                    &router,
                    "PUT",
                    &format!("/schedules/{held}"),
                    Some(body(&seeded_tags())),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: restoring the held schedule, got {status} {answer}"
                );
            }
            Some(sentence) => {
                assert_eq!(
                    (status, error_code(&answer).as_str()),
                    (400, "ValidationException"),
                    "case {case:?}: UpdateSchedule must refuse it 400 ValidationException, \
                     got {status} {answer}"
                );
                assert_eq!(
                    error_message(&answer),
                    *sentence,
                    "case {case:?}: expected the same sentence from the update, got {:?}",
                    error_message(&answer)
                );
                let read = read_tags(&router, held).await;
                assert_eq!(
                    read.as_ref(),
                    Some(&seeded_tags()),
                    "case {case:?}: a refused update changes nothing, got {read:?}"
                );
            }
        }
    }
}
