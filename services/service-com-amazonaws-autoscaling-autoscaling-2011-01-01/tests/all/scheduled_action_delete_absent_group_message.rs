// SPDX-License-Identifier: CC0-1.0

//! The SENTENCE a delete of a scheduled scaling action naming an Auto Scaling group the
//! account does not hold is refused with, over the awsQuery wire.
//!
//! The rule under test: a scheduled-action delete resolves the group it names before any
//! action name it carries, and a name no group of the account answers to is refused HTTP 400
//! / `ValidationError` carrying the fixed `AutoScalingGroup name not found - ` text over a
//! detail clause these operations leave UNFILLED — so the whole sentence is fixed, travels
//! with the literal `null` behind the separator, and carries no part of the request at all.
//! The group the request named belongs to the request, not to the answer.
//!
//! The batch form refuses the WHOLE call the same way: a group that does not exist is not a
//! per-name failure, so the answer is a refusal rather than a `FailedScheduledActions`
//! envelope, whatever names the call carries.
//!
//! The rows span what the rule generalises over — which of the two deletes asked
//! (`DeleteScheduledAction`, `BatchDeleteScheduledAction`), the shape, the length and the
//! case of the group name, whether that name was never created or deleted a moment ago,
//! whether it collides with a held action's name, and how many action names one call
//! states — rather than one recorded row. Each group name is checked against the member's
//! own constraint (`AutoScalingGroupName` targets `XmlStringMaxLen255`, length 1..255, on
//! both `DeleteScheduledActionType` and `BatchDeleteScheduledActionType`:
//! `smithy_query(query="operation",operation="DeleteScheduledAction,BatchDeleteScheduledAction")`).
//!
//! The expected sentence is written out here rather than read off the code under test — the
//! WORDING is the contract — and every assertion names its case and the value actually
//! reported. Each table stands beside a delete the service SERVES, so no row passes because
//! the operation refuses everything.

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{
    borrowed, list_members, new_engine, p, query, router_with, tag_value, tag_values, xml_unescape,
};

/// The launch source every group in this suite is created from.
const LAUNCH_SOURCE: (&str, &str) = ("LaunchTemplate.LaunchTemplateName", "lt-1");

/// Where every group here places the instances it would launch.
const ZONE: (&str, &str) = ("AvailabilityZones.member.1", "us-west-2a");

/// The instant every action of this suite is scheduled for: one far enough ahead that no case
/// depends on when it would run.
const START_TIME: &str = "2035-06-01T00:00:00Z";

/// The wire error code this service answers a request about a resource it has no record of
/// with: Amazon EC2 Auto Scaling's single generic client-error code.
const VALIDATION_ERROR: &str = "ValidationError";

/// The WHOLE sentence a scheduled-action delete naming a group the account does not hold is
/// refused with: the fixed opening these refusals share, then the separator, then the detail
/// clause left unfilled. No variable part at all.
const ABSENT_GROUP_MESSAGE: &str = "AutoScalingGroup name not found - null";

/// The longest name a request may state a group or an action by: the modelled length bound
/// both `AutoScalingGroupName` and `ScheduledActionName` carry on these two inputs.
const MAX_NAME_LENGTH: usize = 255;

/// The name of the one action every group of this suite is given, so a case can state a group
/// name that collides with it.
const HELD_ACTION: &str = "nightly";

/// Which operation a case deletes through: the two that take named actions out of a group's
/// collection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Via {
    /// `DeleteScheduledAction`, which names the one action it deletes.
    One,
    /// `BatchDeleteScheduledAction`, which names several.
    Batch,
}

/// What one delete answered: its status, its wire error code, its message, and the per-name
/// entries it reported as failed.
struct Answer {
    status: u16,
    code: String,
    message: String,
    failed: Vec<String>,
    body: String,
}

/// A router carrying Amazon EC2 Auto Scaling on one engine, with the group `name` created on
/// it and nothing to launch.
async fn given_group(name: &str) -> MultiServiceRouter {
    let router = router_with(new_engine());
    create_group(&router, name).await;
    router
}

/// Create the group `name` on `router`, sized so it launches nothing.
async fn create_group(router: &MultiServiceRouter, name: &str) {
    let (status, body) = query(
        router,
        "CreateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", name),
            LAUNCH_SOURCE,
            ("MinSize", "0"),
            ("MaxSize", "3"),
            ("DesiredCapacity", "0"),
            ZONE,
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "creating {name:?} must succeed, got {status} with {body:?}"
    );
}

/// Put the scheduled action `action` on `group`, timed and setting one size.
async fn given_action(router: &MultiServiceRouter, group: &str, action: &str) {
    let params = vec![
        p("AutoScalingGroupName", group),
        p("ScheduledActionName", action),
        p("StartTime", START_TIME),
        p("MinSize", "1"),
    ];
    let (status, body) = query(router, "PutScheduledUpdateGroupAction", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "putting {action:?} on {group:?} must succeed, got {status} with {body:?}"
    );
}

/// Post one delete of `actions` against `group` through `via`, and answer what it reported.
async fn delete(
    router: &MultiServiceRouter,
    group: &str,
    actions: &[&str],
    via: Via,
) -> Answer {
    let (action, params) = match via {
        Via::One => {
            let mut params = vec![p("AutoScalingGroupName", group)];
            for name in actions {
                params.push(p("ScheduledActionName", *name));
            }
            ("DeleteScheduledAction", params)
        }
        Via::Batch => {
            let mut params = vec![p("AutoScalingGroupName", group)];
            for (index, name) in actions.iter().enumerate() {
                params.push(p(
                    &format!("ScheduledActionNames.member.{}", index + 1),
                    *name,
                ));
            }
            ("BatchDeleteScheduledAction", params)
        }
    };
    let (status, body) = query(router, action, &borrowed(&params)).await;
    let failed = list_members(&body, "FailedScheduledActions")
        .into_iter()
        .map(|entry| xml_unescape(&tag_value(entry, "ScheduledActionName")))
        .collect();
    Answer {
        status,
        code: tag_value(&body, "Code"),
        message: xml_unescape(&tag_value(&body, "Message")),
        failed,
        body,
    }
}

/// The names of the actions `group` still holds, as its own read reports them.
async fn held(router: &MultiServiceRouter, case: &str, group: &str) -> Vec<String> {
    let (status, body) = query(
        router,
        "DescribeScheduledActions",
        &[("AutoScalingGroupName", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the read must succeed, got {status} with {body:?}"
    );
    tag_values(&body, "ScheduledActionName")
        .into_iter()
        .map(|name| xml_unescape(&name))
        .collect()
}

/// The group names this suite asks about, one per thing the rule generalises over: the name's
/// shape, its length against the member's bound, its case against a held group's, and whether
/// it collides with the one action name every group of the suite holds.
fn absent_group_names(held_group: &str) -> Vec<(String, String)> {
    vec![
        (
            "a short name the account was never given".to_string(),
            "asg-ghost".to_string(),
        ),
        (
            "a name differing from a held group's only in case".to_string(),
            held_group.to_uppercase(),
        ),
        (
            "a name carrying spaces and punctuation".to_string(),
            "scale out (peak hours) — tier 1".to_string(),
        ),
        (
            "a name as long as the member allows".to_string(),
            "g".repeat(MAX_NAME_LENGTH),
        ),
        (
            "a name as short as the member allows".to_string(),
            "x".to_string(),
        ),
        (
            "a name equal to the held action's own".to_string(),
            HELD_ACTION.to_string(),
        ),
    ]
}

/// Assert `answer` is the fixed absent-group refusal and says nothing about the request.
fn assert_absent_group_refusal(case: &str, named_group: &str, answer: &Answer) {
    assert_eq!(
        (
            answer.status,
            answer.code.as_str(),
            answer.message.as_str()
        ),
        (400, VALIDATION_ERROR, ABSENT_GROUP_MESSAGE),
        "case {case:?}: expected the fixed absent-group refusal, got {} {:?} {:?} with {}",
        answer.status,
        answer.code,
        answer.message,
        answer.body
    );
    assert!(
        !answer.message.contains(named_group),
        "case {case:?}: the group name asked for must not appear in {:?}",
        answer.message
    );
    assert!(
        answer.failed.is_empty(),
        "case {case:?}: a group that does not exist fails the whole call, not a name of it, \
         got the entries {:?} in {}",
        answer.failed,
        answer.body
    );
}

/// RULE: through either delete, a group the account does not hold is refused with the one
/// fixed sentence — the same text whatever name was asked for, and never echoing it.
#[tokio::test]
async fn either_delete_states_the_absent_group_in_fixed_text() {
    let group = "asg-absent-group-deletes";
    let router = given_group(group).await;
    given_action(&router, group, HELD_ACTION).await;

    for via in [Via::One, Via::Batch] {
        for (row, name) in absent_group_names(group) {
            let case = format!("{via:?}: {row}");
            let answer = delete(&router, &name, &[HELD_ACTION], via).await;
            assert_absent_group_refusal(&case, &name, &answer);
            assert_eq!(
                held(&router, &case, group).await,
                vec![HELD_ACTION.to_string()],
                "case {case:?}: a refused delete must delete nothing"
            );
        }
    }
}

/// RULE, continued: the group is resolved BEFORE any action name, so the sentence is the same
/// whether the names the call carries are held by another group, absent everywhere, or several
/// at once — and the batch form still answers a refusal rather than a per-name envelope.
#[tokio::test]
async fn the_absent_group_is_refused_whatever_names_the_call_carries() {
    let group = "asg-absent-group-precedence";
    let router = given_group(group).await;
    given_action(&router, group, HELD_ACTION).await;
    let absent = "asg-absent-group-precedence-ghost";

    // The longest action name a request may state, from the same modelled bound the group
    // name is held to.
    let longest_action = "a".repeat(MAX_NAME_LENGTH);

    // Each row: the case, the operation, and the action names the call states.
    let rows: Vec<(&str, Via, Vec<String>)> = vec![
        (
            "one name the held group does hold",
            Via::One,
            vec![HELD_ACTION.to_string()],
        ),
        ("one name no group holds", Via::One, vec!["nonesuch".to_string()]),
        (
            "the longest action name the member allows",
            Via::One,
            vec![longest_action.clone()],
        ),
        (
            "one name the held group does hold, in the batch",
            Via::Batch,
            vec![HELD_ACTION.to_string()],
        ),
        (
            "one name no group holds, in the batch",
            Via::Batch,
            vec!["nonesuch".to_string()],
        ),
        (
            "several names, held and absent mixed",
            Via::Batch,
            vec![
                HELD_ACTION.to_string(),
                "nonesuch".to_string(),
                "another-ghost".to_string(),
            ],
        ),
        (
            "the longest action name the member allows, in the batch",
            Via::Batch,
            vec![longest_action],
        ),
    ];

    for (case, via, names) in rows {
        let stated: Vec<&str> = names.iter().map(String::as_str).collect();
        let answer = delete(&router, absent, &stated, via).await;
        assert_absent_group_refusal(case, absent, &answer);
        assert_eq!(
            held(&router, case, group).await,
            vec![HELD_ACTION.to_string()],
            "case {case:?}: the group the account does hold must keep its action"
        );
    }
}

/// RULE, continued: a group is absent as soon as it is gone, so a delete against a group that
/// was deleted a moment ago reads exactly like one against a name the account never held —
/// while the group beside it still serves its own delete, which is the positive control that
/// these operations refuse for the group rather than for everything.
#[tokio::test]
async fn a_group_just_deleted_reads_as_absent_and_the_held_group_still_serves() {
    for via in [Via::One, Via::Batch] {
        let going = format!("asg-going-{via:?}");
        let staying = format!("asg-staying-{via:?}");
        let router = given_group(&going).await;
        create_group(&router, &staying).await;
        for group in [&going, &staying] {
            given_action(&router, group, HELD_ACTION).await;
        }

        let (status, body) = query(
            &router,
            "DeleteAutoScalingGroup",
            &[("AutoScalingGroupName", going.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {via:?}: deleting {going:?} must succeed, got {status} with {body:?}"
        );

        let answer = delete(&router, &going, &[HELD_ACTION], via).await;
        assert_absent_group_refusal(&format!("{via:?}: the group just deleted"), &going, &answer);

        // The positive control: the group the account does still hold serves the very same
        // delete, so the refusal above is about the group being gone.
        let answer = delete(&router, &staying, &[HELD_ACTION], via).await;
        assert_eq!(
            answer.status,
            200,
            "case {via:?}: the held group must serve the delete, got {} {:?} {:?} with {}",
            answer.status,
            answer.code,
            answer.message,
            answer.body
        );
        assert!(
            answer.failed.is_empty(),
            "case {via:?}: deleting a held action must report no failed name, got {:?} in {}",
            answer.failed,
            answer.body
        );
        assert!(
            held(&router, &format!("{via:?}: after the served delete"), &staying)
                .await
                .is_empty(),
            "case {via:?}: the served delete must take the action out of the group"
        );
    }
}
