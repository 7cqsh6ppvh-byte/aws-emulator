// SPDX-License-Identifier: CC0-1.0

//! What a write REFUSED for a broken collection bound leaves behind: nothing.
//!
//! The counted `ValidationException` a broken bound is worded with is spanned in
//! `tests/all/validation_message_rendering.rs`; what this suite adds is the other half of
//! that refusal — the STATE after it. A request the boundary refuses never reaches a
//! handler, so the resource it named was never minted: the reader of that resource answers
//! the same `ResourceNotFoundException` it answered before the call, the listing does not
//! carry it, and the name is still free for a request the bounds admit.
//!
//! The rows span the collections of this model a write can put a value in — the two lists of
//! structures a schedule's ECS target carries, the list of maps it carries, the list of
//! strings inside its network configuration, and the schedule-group tag list — each one
//! entry past the `@length` maximum its own shape declares
//! (`smithy_query(query="shape", shape="com.amazonaws.scheduler#PlacementStrategies")` and
//! the sibling shapes), rather than only the collection a report cited.

use serde_json::{json, Value};

use crate::wire_harness::{call, error_code, group_arn, scheduler_router, REGION};

/// The cluster an ECS target names, and the task definition its parameters run.
const CLUSTER: &str = "arn:aws:ecs:eu-west-2:000000000000:cluster/nightly";
const TASK_DEFINITION: &str = "arn:aws:ecs:eu-west-2:000000000000:task-definition/roll-up:1";

/// The execution role every target below is invoked with.
const ROLE: &str = "arn:aws:iam::000000000000:role/r";

/// A `CreateSchedule` body whose ECS target carries `ecs_parameters`.
fn ecs_body(ecs_parameters: Value) -> Value {
    let mut parameters = ecs_parameters;
    parameters
        .as_object_mut()
        .expect("the ECS parameters under construction")
        .insert("TaskDefinitionArn".to_string(), json!(TASK_DEFINITION));
    json!({
        "ScheduleExpression": "rate(1 day)",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "State": "DISABLED",
        "Target": { "Arn": CLUSTER, "RoleArn": ROLE, "EcsParameters": parameters }
    })
}

/// One row: the case, the ECS parameters one entry past a declared maximum.
fn over_long_ecs_blocks() -> Vec<(&'static str, Value)> {
    let strategies: Vec<Value> = (0..6)
        .map(|index| json!({ "type": "spread", "field": format!("f{index}") }))
        .collect();
    let constraints: Vec<Value> = (0..11)
        .map(|index| json!({ "type": "memberOf", "expression": format!("attribute:a=={index}") }))
        .collect();
    let task_tags: Vec<Value> = (0..51)
        .map(|index| json!({ format!("key{index:02}"): format!("value{index:02}") }))
        .collect();
    let subnets: Vec<Value> = (0..17)
        .map(|index| json!(format!("subnet-{index:02}")))
        .collect();
    vec![
        (
            "six placement strategies, one past the maximum of five",
            json!({ "PlacementStrategy": strategies }),
        ),
        (
            "eleven placement constraints, one past the maximum of ten",
            json!({ "PlacementConstraints": constraints }),
        ),
        (
            "fifty-one task tags, one past the maximum of fifty",
            json!({ "Tags": task_tags }),
        ),
        (
            "seventeen subnets, one past the maximum of sixteen",
            json!({
                "NetworkConfiguration": { "awsvpcConfiguration": { "Subnets": subnets } }
            }),
        ),
    ]
}

#[tokio::test]
async fn a_schedule_refused_for_a_collection_bound_is_not_created() {
    let router = scheduler_router();

    for (index, (case, parameters)) in over_long_ecs_blocks().into_iter().enumerate() {
        let name = format!("over-bound-{index}");
        let (status, answer) = call(
            &router,
            "POST",
            &format!("/schedules/{name}"),
            Some(ecs_body(parameters)),
        )
        .await;
        assert_eq!(
            (status, error_code(&answer).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected the write refused, got {status} {answer}"
        );

        // The schedule the refused write named was never minted.
        let (status, read) = call(&router, "GET", &format!("/schedules/{name}"), None).await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a refused write must create nothing, got {status} {read}"
        );
    }

    // ...and the group it would have landed in lists none of them.
    let (status, listed) = call(&router, "GET", "/schedules", None).await;
    let names: Vec<&str> = listed["Schedules"]
        .as_array()
        .unwrap_or_else(|| panic!("no Schedules list in {listed}"))
        .iter()
        .filter_map(|summary| summary["Name"].as_str())
        .collect();
    assert_eq!(
        (status, names.as_slice()),
        (200, [].as_slice()),
        "expected no schedule listed at all, got {status} {listed}"
    );
}

#[tokio::test]
async fn a_schedule_group_refused_for_its_tag_list_bound_is_not_created() {
    let router = scheduler_router();
    let name = "over-tagged";
    // `TagList` is modelled `length 0..200`, so 201 entries is one past the maximum.
    let tags: Vec<Value> = (0..201)
        .map(|index| json!({ "Key": format!("key{index:03}"), "Value": format!("v{index:03}") }))
        .collect();
    let (status, answer) = call(
        &router,
        "POST",
        &format!("/schedule-groups/{name}"),
        Some(json!({ "Tags": tags })),
    )
    .await;
    assert_eq!(
        (status, error_code(&answer).as_str()),
        (400, "ValidationException"),
        "case \"201 tags, one past the maximum\": expected the write refused, got \
         {status} {answer}"
    );

    // Neither the group's reader nor its listing carries it, and its ARN resolves to
    // nothing.
    let (status, read) = call(&router, "GET", &format!("/schedule-groups/{name}"), None).await;
    assert_eq!(
        (status, error_code(&read).as_str()),
        (404, "ResourceNotFoundException"),
        "expected the group never minted, got {status} {read}"
    );
    let (status, listed) = call(
        &router,
        "GET",
        &format!("/schedule-groups?NamePrefix={name}"),
        None,
    )
    .await;
    assert_eq!(
        (
            status,
            listed["ScheduleGroups"].as_array().map(Vec::len).unwrap_or_default()
        ),
        (200, 0),
        "expected the listing to carry no such group, got {status} {listed}"
    );
    let (status, tagged) = crate::wire_harness::list_tags(&router, &group_arn(REGION, name)).await;
    assert_eq!(
        (status, error_code(&tagged).as_str()),
        (404, "ResourceNotFoundException"),
        "expected the group's ARN to resolve to nothing, got {status} {tagged}"
    );
}
