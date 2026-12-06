// SPDX-License-Identifier: CC0-1.0

//! How this service WORDS a `ValidationException`, driven over the real `restJson1` front
//! door on every class of refusal the rules below reach.
//!
//! Status (400) and error code (`ValidationException`) are the framework's and are pinned
//! elsewhere; what this suite spans is the `Message`, over the four renderings that are the
//! service's own rather than any one request's:
//!
//! 1. a constraint broken by a COLLECTION ITSELF (its `@length`) quotes the collection the
//!    request carried, the way a collection reads — a list as `[<element>, …]`, a structure
//!    element as `<ShapeName>(<member>=<value>, …)`, a map element as `{<key>=<value>, …}`,
//!    an empty list as `[]` — rather than a summary of its size;
//! 2. a constraint broken by a list ELEMENT is stated ONCE at the LIST member, quoting that
//!    list and nesting the element shape's WHOLE declared constraint set inside
//!    `Member must satisfy constraint: [ … ]`;
//! 3. an enum refusal lists the value set in the order this service's own front door lists
//!    it — each value's bucket ascending, computed from the value's own string hash — which
//!    for several of its enums is not the model's declaration order;
//! 4. a member breaking both a `@pattern` and a `@length` bound states BOTH clauses inside
//!    the `N validation errors detected` envelope, in the order this service's refusals of
//!    that position are recorded in — whether that expression is one the request boundary
//!    applies itself or one it declares and cannot compile.
//!
//! Each rule is driven over a TABLE spanning its class — every constrained collection of
//! this model under rule 1, both bounds of two element shapes under rule 2, every enum of
//! the refusable members under rule 3 — rather than over the one member a report cited. The
//! bounds and value sets each row names come from
//! `smithy_query(query="shape", shape="com.amazonaws.scheduler#<Shape>")`.

use crate::wire_harness::{
    call, clause, envelope, error_code, error_message, pattern_requirement, scheduler_router,
};

/// The cluster an ECS target names, and the task definition its parameters run.
const CLUSTER: &str = "arn:aws:ecs:eu-west-2:000000000000:cluster/nightly";
const TASK_DEFINITION: &str = "arn:aws:ecs:eu-west-2:000000000000:task-definition/roll-up:1";

/// The IAM role every target below is invoked with.
const ROLE: &str = "arn:aws:iam::000000000000:role/r";

/// The path a clause names the `awsvpcConfiguration` member `member` at: the walk spells a
/// path as the dotted lowerCamel member names from the root of the request.
fn awsvpc_path(member: &str) -> String {
    format!(
        "target.ecsParameters.networkConfiguration.awsvpcConfiguration.{member}"
    )
}

/// A `CreateSchedule` body whose target carries `ecs_parameters`.
fn ecs_body(ecs_parameters: serde_json::Value) -> serde_json::Value {
    let mut parameters = ecs_parameters;
    parameters
        .as_object_mut()
        .expect("the ECS parameters under construction")
        .insert(
            "TaskDefinitionArn".to_string(),
            serde_json::json!(TASK_DEFINITION),
        );
    serde_json::json!({
        "ScheduleExpression": "rate(1 day)",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "Target": { "Arn": CLUSTER, "RoleArn": ROLE, "EcsParameters": parameters }
    })
}

/// The `Message` of the refusal `body` on `uri` is answered with, asserting the status and
/// code every row of this suite shares.
async fn refusal_message(case: &str, uri: &str, body: serde_json::Value) -> String {
    let router = scheduler_router();
    let (status, answer) = call(&router, "POST", uri, Some(body)).await;
    assert_eq!(
        (status, error_code(&answer).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected a 400 ValidationException, got {status} {answer}"
    );
    error_message(&answer)
}

/// The envelope AWS states one broken constraint in, over `clause`: the shared envelope
/// ([`crate::wire_harness::envelope`]) over the single clause this suite's rows state.
fn one_error(clause: &str) -> String {
    envelope(&[clause.to_string()])
}

#[tokio::test]
async fn a_collection_over_its_bound_quotes_the_collection_the_request_carried() {
    // (case, uri, body, the member path, the collection as the clause quotes it, the
    // requirement). One row per constrained collection this model declares that a request
    // can put a value in: a list of structures, a list of maps, a list of strings, and the
    // one bound that is a MINIMUM.
    let mut rows: Vec<(String, String, serde_json::Value, String, String, String)> = Vec::new();

    // `PlacementStrategies`: @length max 5, element `PlacementStrategy(type, field)`.
    let strategies: Vec<serde_json::Value> = (0..6)
        .map(|index| serde_json::json!({ "type": "spread", "field": format!("f{index}") }))
        .collect();
    let rendered: Vec<String> = (0..6)
        .map(|index| format!("PlacementStrategy(type=spread, field=f{index})"))
        .collect();
    rows.push((
        "six placement strategies, one past the maximum of five".to_string(),
        "/schedules/over-strategies".to_string(),
        ecs_body(serde_json::json!({ "PlacementStrategy": strategies })),
        "target.ecsParameters.placementStrategy".to_string(),
        format!("[{}]", rendered.join(", ")),
        "Member must have length less than or equal to 5".to_string(),
    ));

    // `PlacementConstraints`: @length max 10, element `PlacementConstraint(type, expression)`.
    let constraints: Vec<serde_json::Value> = (0..11)
        .map(|index| {
            serde_json::json!({ "type": "memberOf", "expression": format!("attribute:a=={index}") })
        })
        .collect();
    let rendered: Vec<String> = (0..11)
        .map(|index| format!("PlacementConstraint(type=memberOf, expression=attribute:a=={index})"))
        .collect();
    rows.push((
        "eleven placement constraints, one past the maximum of ten".to_string(),
        "/schedules/over-constraints".to_string(),
        ecs_body(serde_json::json!({ "PlacementConstraints": constraints })),
        "target.ecsParameters.placementConstraints".to_string(),
        format!("[{}]", rendered.join(", ")),
        "Member must have length less than or equal to 10".to_string(),
    ));

    // `Tags` (the ECS task tags): @length 0..50, element `TagMap`, a MAP.
    let task_tags: Vec<serde_json::Value> = (0..51)
        .map(|index| serde_json::json!({ format!("key{index:02}"): format!("value{index:02}") }))
        .collect();
    let rendered: Vec<String> = (0..51)
        .map(|index| format!("{{key{index:02}=value{index:02}}}"))
        .collect();
    rows.push((
        "fifty-one ECS task tags, one past the maximum of fifty".to_string(),
        "/schedules/over-task-tags".to_string(),
        ecs_body(serde_json::json!({ "Tags": task_tags })),
        "target.ecsParameters.tags".to_string(),
        format!("[{}]", rendered.join(", ")),
        "Member must have length less than or equal to 50".to_string(),
    ));

    // `CapacityProviderStrategy`: @length max 6, element
    // `CapacityProviderStrategyItem(capacityProvider, weight, base)` — a collection no
    // report cited, under the same rule.
    let providers: Vec<serde_json::Value> = (0..7)
        .map(|index| {
            serde_json::json!({
                "capacityProvider": format!("cp{index}"),
                "weight": 1,
                "base": 0
            })
        })
        .collect();
    let rendered: Vec<String> = (0..7)
        .map(|index| {
            format!("CapacityProviderStrategyItem(capacityProvider=cp{index}, weight=1, base=0)")
        })
        .collect();
    rows.push((
        "seven capacity provider strategies, one past the maximum of six".to_string(),
        "/schedules/over-providers".to_string(),
        ecs_body(serde_json::json!({ "CapacityProviderStrategy": providers })),
        "target.ecsParameters.capacityProviderStrategy".to_string(),
        format!("[{}]", rendered.join(", ")),
        "Member must have length less than or equal to 6".to_string(),
    ));

    // `Subnets`: @length 1..16, element a plain string — rendered as the bare entries.
    let subnets: Vec<serde_json::Value> = (0..17)
        .map(|index| serde_json::json!(format!("subnet-{index:02}")))
        .collect();
    let rendered: Vec<String> = (0..17).map(|index| format!("subnet-{index:02}")).collect();
    rows.push((
        "seventeen subnets, one past the maximum of sixteen".to_string(),
        "/schedules/over-subnets".to_string(),
        ecs_body(serde_json::json!({
            "NetworkConfiguration": { "awsvpcConfiguration": { "Subnets": subnets } }
        })),
        awsvpc_path("subnets"),
        format!("[{}]", rendered.join(", ")),
        "Member must have length less than or equal to 16".to_string(),
    ));

    // `SecurityGroups`: @length 1..5 — the bound that is a MINIMUM, where the collection
    // the clause quotes is the empty list.
    rows.push((
        "no security groups at all, one under the minimum of one".to_string(),
        "/schedules/no-security-groups".to_string(),
        ecs_body(serde_json::json!({
            "NetworkConfiguration": {
                "awsvpcConfiguration": { "Subnets": ["subnet-00"], "SecurityGroups": [] }
            }
        })),
        awsvpc_path("securityGroups"),
        "[]".to_string(),
        "Member must have length greater than or equal to 1".to_string(),
    ));

    for (case, uri, body, path, quoted, requirement) in rows {
        let message = refusal_message(&case, &uri, body).await;
        let expected = one_error(&clause(&quoted, &path, &requirement));
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_schedule_groups_tag_list_over_its_bound_quotes_the_tags_submitted() {
    // `TagList`: @length 0..200, element `Tag(key, value)`, both members @required. The
    // largest collection this model declares, so the clause quotes 201 rendered structures.
    let tags: Vec<serde_json::Value> = (0..201)
        .map(|index| {
            serde_json::json!({ "Key": format!("key{index:03}"), "Value": format!("value{index:03}") })
        })
        .collect();
    let rendered: Vec<String> = (0..201)
        .map(|index| format!("Tag(key=key{index:03}, value=value{index:03})"))
        .collect();

    let case = "two hundred and one schedule-group tags, one past the maximum of two hundred";
    let message = refusal_message(
        case,
        "/schedule-groups/over-tagged",
        serde_json::json!({ "Tags": tags }),
    )
    .await;
    let expected = one_error(&clause(
        &format!("[{}]", rendered.join(", ")),
        "tags",
        "Member must have length less than or equal to 200",
    ));
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );
}

#[tokio::test]
async fn a_list_element_is_refused_at_the_list_with_the_whole_element_constraint_set() {
    /// The set `TagKey` declares as a clause nests it: @length 1..128.
    const TAG_KEY_SET: &str = "Member must satisfy constraint: [Member must have length less \
                               than or equal to 128, Member must have length greater than or \
                               equal to 1]";
    /// The set `SecurityGroup` and `Subnet` declare: @length 1..1000.
    const ENTRY_SET: &str = "Member must satisfy constraint: [Member must have length less than \
                             or equal to 1000, Member must have length greater than or equal \
                             to 1]";

    let router = scheduler_router();
    let group = "element-refusals";
    let (status, answer) = call(
        &router,
        "POST",
        &format!("/schedule-groups/{group}"),
        Some(serde_json::json!({ "Tags": [{ "Key": "tier", "Value": "gold" }] })),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateScheduleGroup must succeed, got {status} {answer}"
    );
    let arn = crate::wire_harness::group_arn(crate::wire_harness::REGION, group);

    // (case, the tag keys submitted, the list as the clause quotes it). Both bounds of
    // `TagKey`, over a list that also carries a key the model admits.
    let over_long = "k".repeat(129);
    let tag_key_rows: [(&str, Vec<&str>, String); 3] = [
        (
            "a 129-character key beside an admitted one",
            vec!["tier", over_long.as_str()],
            format!("[tier, {over_long}]"),
        ),
        (
            "an empty key, one under the minimum",
            vec![""],
            "[]".to_string(),
        ),
        (
            "an empty key beside an admitted one",
            vec!["tier", ""],
            "[tier, ]".to_string(),
        ),
    ];

    for (case, keys, quoted) in tag_key_rows {
        let query: Vec<String> = keys
            .iter()
            .map(|key| format!("TagKeys={}", crate::wire_harness::encode_label(key)))
            .collect();
        let (status, answer) = call(
            &router,
            "DELETE",
            &format!(
                "/tags/{}?{}",
                crate::wire_harness::encode_label(&arn),
                query.join("&")
            ),
            None,
        )
        .await;
        assert_eq!(
            (status, error_code(&answer).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected a 400 ValidationException, got {status} {answer}"
        );
        let expected = one_error(&clause(&quoted, "tagKeys", TAG_KEY_SET));
        let message = error_message(&answer);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }

    // The same rule on the two nested lists of constrained strings an ECS target carries:
    // (case, uri, body, member path, the list as the clause quotes it).
    let long_entry = "s".repeat(1001);
    let element_rows: Vec<(String, String, serde_json::Value, String, String)> = vec![
        (
            "an empty security group entry".to_string(),
            "/schedules/empty-security-group".to_string(),
            ecs_body(serde_json::json!({
                "NetworkConfiguration": {
                    "awsvpcConfiguration": { "Subnets": ["subnet-00"], "SecurityGroups": [""] }
                }
            })),
            awsvpc_path("securityGroups"),
            "[]".to_string(),
        ),
        (
            "a 1001-character subnet entry beside an admitted one".to_string(),
            "/schedules/long-subnet".to_string(),
            ecs_body(serde_json::json!({
                "NetworkConfiguration": {
                    "awsvpcConfiguration": { "Subnets": ["subnet-00", long_entry.clone()] }
                }
            })),
            awsvpc_path("subnets"),
            format!("[subnet-00, {long_entry}]"),
        ),
    ];

    for (case, uri, body, path, quoted) in element_rows {
        let message = refusal_message(&case, &uri, body).await;
        let expected = one_error(&clause(&quoted, &path, ENTRY_SET));
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn an_enum_refusal_lists_the_value_set_in_the_order_the_service_lists_it() {
    // (case, uri, body, member path, the rejected value, the value set as the clause lists
    // it). One row per enum a refusable member of this service targets: the four whose
    // served order is not the model's, and the two whose order IS the model's.
    let rows: Vec<(&str, &str, serde_json::Value, String, &str, &str)> = vec![
        (
            "a placement strategy type outside the enum",
            "/schedules/bad-strategy-type",
            ecs_body(serde_json::json!({
                "PlacementStrategy": [{ "type": "least" }]
            })),
            "target.ecsParameters.placementStrategy.1.member.type".to_string(),
            "least",
            "binpack, random, spread",
        ),
        (
            "a launch type outside the enum",
            "/schedules/bad-launch-type",
            ecs_body(serde_json::json!({ "LaunchType": "FARGATE_SPOT" })),
            "target.ecsParameters.launchType".to_string(),
            "FARGATE_SPOT",
            "FARGATE, EXTERNAL, EC2",
        ),
        (
            "a placement constraint type outside the enum",
            "/schedules/bad-constraint-type",
            ecs_body(serde_json::json!({
                "PlacementConstraints": [{ "type": "spread" }]
            })),
            "target.ecsParameters.placementConstraints.1.member.type".to_string(),
            "spread",
            "memberOf, distinctInstance",
        ),
        (
            "a flexible time window mode outside the enum",
            "/schedules/bad-window-mode",
            serde_json::json!({
                "ScheduleExpression": "rate(1 day)",
                "FlexibleTimeWindow": { "Mode": "off" },
                "Target": { "Arn": CLUSTER, "RoleArn": ROLE }
            }),
            "flexibleTimeWindow.mode".to_string(),
            "off",
            "FLEXIBLE, OFF",
        ),
        (
            "an action after completion outside the enum",
            "/schedules/bad-action",
            serde_json::json!({
                "ScheduleExpression": "rate(1 day)",
                "FlexibleTimeWindow": { "Mode": "OFF" },
                "ActionAfterCompletion": "ARCHIVE",
                "Target": { "Arn": CLUSTER, "RoleArn": ROLE }
            }),
            "actionAfterCompletion".to_string(),
            "ARCHIVE",
            "DELETE, NONE",
        ),
        (
            "a schedule state outside the enum, whose set is the model's own order",
            "/schedules/bad-state",
            serde_json::json!({
                "ScheduleExpression": "rate(1 day)",
                "FlexibleTimeWindow": { "Mode": "OFF" },
                "State": "PAUSED",
                "Target": { "Arn": CLUSTER, "RoleArn": ROLE }
            }),
            "state".to_string(),
            "PAUSED",
            "ENABLED, DISABLED",
        ),
        (
            "a public-address setting outside the enum, whose set is the model's own order",
            "/schedules/bad-assign-public-ip",
            ecs_body(serde_json::json!({
                "NetworkConfiguration": {
                    "awsvpcConfiguration": {
                        "Subnets": ["subnet-00"],
                        "AssignPublicIp": "YES"
                    }
                }
            })),
            awsvpc_path("assignPublicIp"),
            "YES",
            "ENABLED, DISABLED",
        ),
    ];

    for (case, uri, body, path, value, set) in rows {
        let message = refusal_message(case, uri, body).await;
        let expected = one_error(&clause(
            value,
            &path,
            &format!("Member must satisfy enum value set: [{set}]"),
        ));
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_member_breaking_a_pattern_and_a_bound_states_both_clauses_in_the_recorded_order() {
    /// The expression `ClientToken` declares (@length 1..64, @pattern `^[a-zA-Z0-9-_]+$`),
    /// as this service publishes it.
    const TOKEN_PATTERN: &str = "[a-zA-Z0-9-_]+";

    // (case, the token submitted, the other requirement it broke).
    let over_long = "!".repeat(65);
    let rows: [(&str, &str, &str); 2] = [
        (
            "an empty client token, which is under the minimum and matches no character run",
            "",
            "Member must have length greater than or equal to 1",
        ),
        (
            "a 65-character token of characters the expression admits none of",
            over_long.as_str(),
            "Member must have length less than or equal to 64",
        ),
    ];

    for (case, token, bound) in rows {
        let message = refusal_message(
            case,
            "/schedules/bad-client-token",
            serde_json::json!({
                "ScheduleExpression": "rate(1 day)",
                "FlexibleTimeWindow": { "Mode": "OFF" },
                "ClientToken": token,
                "Target": { "Arn": CLUSTER, "RoleArn": ROLE }
            }),
        )
        .await;
        // `CreateSchedule`'s own `clientToken` is the one position of this service whose two
        // clauses are recorded expression-first; the orders of the whole class are spanned in
        // `tests/all/recorded_clause_order.rs`.
        let expected = envelope(&[
            clause(token, "clientToken", &pattern_requirement(TOKEN_PATTERN)),
            clause(token, "clientToken", bound),
        ]);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}
