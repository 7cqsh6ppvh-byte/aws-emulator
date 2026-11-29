// SPDX-License-Identifier: CC0-1.0

//! What ONE `DeleteScheduledAction` answers when the Auto Scaling group it names EXISTS but
//! holds no scheduled action under the name it states, over the awsQuery wire.
//!
//! The rule under test: that refusal is HTTP 400 with Amazon EC2 Auto Scaling's single generic
//! client-error code and ONE fixed sentence naming the subject that was not found — the same
//! text however the group came to hold no action of that name, and never carrying the name the
//! request stated, nor any other part of the request, nor a detail clause behind it.
//!
//! This table spans what the rule generalises over that the sibling suites do not: the
//! PROVENANCE of the absent name — a group given no action at all, a name a single put created
//! and either delete took out again, a name the batch put created and the single delete took
//! out, a name an upsert (a second put over the same name) rewrote before the delete took it
//! out, and a name that is a live action of ANOTHER group of the same account. Each row keeps
//! its own positive control, so a blanket refusal of the operation cannot pass. Every expected
//! sentence is written out here rather than taken from the crate, and every assertion names its
//! case and the value actually reported.

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{
    borrowed, list_members, new_engine, p, query, router_with, tag_value, tag_values, xml_unescape,
};

/// The launch source every group in this suite is created from.
const LAUNCH_SOURCE: (&str, &str) = ("LaunchTemplate.LaunchTemplateName", "lt-1");

/// Where every group here places the instances it would launch.
const ZONE: (&str, &str) = ("AvailabilityZones.member.1", "us-west-2a");

/// The instant an action of this suite is first scheduled for: far enough ahead that no case
/// depends on when it would run.
const START_TIME: &str = "2035-06-01T00:00:00Z";

/// The instant an upsert reschedules an action to, so the second put is a real rewrite of the
/// stored action rather than a repeat of the first.
const UPSERT_START_TIME: &str = "2036-07-02T03:04:00Z";

/// The wire error code this service answers a request about a resource it has no record of
/// with: Amazon EC2 Auto Scaling's single generic client-error code.
const VALIDATION_ERROR: &str = "ValidationError";

/// The WHOLE sentence such a refusal carries: fixed text naming the subject that was not
/// found, with no part of the request in it and nothing behind it.
const ABSENT_ACTION_MESSAGE: &str = "Scheduled action name not found";

/// The separator this service puts between a refusal's fixed opening and an operation's own
/// detail clause, where it states one — the sentence under test has NO detail clause, so the
/// separator must not appear in it at all.
const DETAIL_SEPARATOR: &str = " - ";

/// A router carrying Amazon EC2 Auto Scaling on one engine, with the groups `names` created on
/// it and nothing to launch.
async fn given_groups(names: &[&str]) -> MultiServiceRouter {
    let router = router_with(new_engine());
    for name in names {
        let (status, body) = query(
            &router,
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
    router
}

/// Put the scheduled action `action` on `group` through the single put, timed at `start_time`
/// and setting one size.
async fn put_one(router: &MultiServiceRouter, group: &str, action: &str, start_time: &str) {
    let params = vec![
        p("AutoScalingGroupName", group),
        p("ScheduledActionName", action),
        p("StartTime", start_time),
        p("MinSize", "1"),
    ];
    let (status, body) = query(router, "PutScheduledUpdateGroupAction", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "putting {action:?} on {group:?} must succeed, got {status} with {body:?}"
    );
}

/// Put the scheduled actions `actions` on `group` through the BATCH put, so a case can reach
/// the same collection by the other writer.
async fn put_batch(router: &MultiServiceRouter, group: &str, actions: &[&str]) {
    let mut params = vec![p("AutoScalingGroupName", group)];
    for (index, action) in actions.iter().enumerate() {
        let prefix = format!("ScheduledUpdateGroupActions.member.{}", index + 1);
        params.push(p(&format!("{prefix}.ScheduledActionName"), *action));
        params.push(p(&format!("{prefix}.StartTime"), START_TIME));
        params.push(p(&format!("{prefix}.MinSize"), "1"));
    }
    let (status, body) = query(
        router,
        "BatchPutScheduledUpdateGroupAction",
        &borrowed(&params),
    )
    .await;
    assert_eq!(
        status, 200,
        "putting {actions:?} on {group:?} must succeed, got {status} with {body:?}"
    );
    assert!(
        list_members(&body, "FailedScheduledUpdateGroupActions").is_empty(),
        "putting {actions:?} on {group:?} must store every one of them, got {body}"
    );
}

/// Post one `DeleteScheduledAction` and answer its status, wire error code and message.
async fn delete_one(
    router: &MultiServiceRouter,
    group: &str,
    action: &str,
) -> (u16, String, String) {
    let (status, body) = query(
        router,
        "DeleteScheduledAction",
        &[
            ("AutoScalingGroupName", group),
            ("ScheduledActionName", action),
        ],
    )
    .await;
    (
        status,
        tag_value(&body, "Code"),
        xml_unescape(&tag_value(&body, "Message")),
    )
}

/// Post one `BatchDeleteScheduledAction` over the single name `action` and assert it deleted
/// it, so a case can reach "the action is gone" by the other delete.
async fn delete_batch_one(router: &MultiServiceRouter, case: &str, group: &str, action: &str) {
    let (status, body) = query(
        router,
        "BatchDeleteScheduledAction",
        &[
            ("AutoScalingGroupName", group),
            ("ScheduledActionNames.member.1", action),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the batch delete of {action:?} must be served, got {status} with {body:?}"
    );
    assert!(
        list_members(&body, "FailedScheduledActions").is_empty(),
        "case {case:?}: the batch delete of a held action must report no failure, got {body}"
    );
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

/// How the group came to hold no action under the name the delete then states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Provenance {
    /// The group was given no scheduled action at all, so the name names nothing on it.
    NeverCreated,
    /// The single put created the action and the single delete took it out again.
    PutThenDeleted,
    /// The single put created the action and the BATCH delete took it out.
    PutThenBatchDeleted,
    /// The BATCH put created the action, beside another it keeps, and the single delete took
    /// it out.
    BatchPutThenDeleted,
    /// A second put over the same name rewrote the stored action before the delete took it
    /// out, so the delete removed the UPSERTED action.
    UpsertedThenDeleted,
    /// The name is a live action of ANOTHER group of the same account, so the name exists —
    /// just not under the group the delete names.
    LiveOnAnotherGroup,
}

/// RULE: a `DeleteScheduledAction` on an existing group, naming an action that group holds no
/// record of, is refused with the one fixed sentence — however that name came to name nothing,
/// and with the name itself nowhere in the sentence.
#[tokio::test]
async fn an_absent_action_name_is_refused_with_the_same_fixed_sentence() {
    for provenance in [
        Provenance::NeverCreated,
        Provenance::PutThenDeleted,
        Provenance::PutThenBatchDeleted,
        Provenance::BatchPutThenDeleted,
        Provenance::UpsertedThenDeleted,
        Provenance::LiveOnAnotherGroup,
    ] {
        let case = format!("{provenance:?}");
        // The name the delete under test states. It differs per case only so each case reads
        // on its own; the rule does not generalise over the spelling (the sibling suite spans
        // that), it generalises over how the name came to name nothing.
        let absent = format!("gone-{}", case.to_lowercase());
        // The action the group keeps throughout, so the refusal is about the one name asked
        // for and the group is otherwise untouched.
        let kept = "kept";
        let group = format!("asg-absent-{}", case.to_lowercase());
        let other_group = format!("{group}-other");
        let router = given_groups(&[&group, &other_group]).await;
        put_one(&router, &group, kept, START_TIME).await;

        // Reach the state the case is about, with the positive control inside it: every delete
        // of an action the group DOES hold must be served.
        match provenance {
            Provenance::NeverCreated => {}
            Provenance::PutThenDeleted => {
                put_one(&router, &group, &absent, START_TIME).await;
                let (status, code, message) = delete_one(&router, &group, &absent).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: deleting a held action must be served, got {status} {code:?} \
                     {message:?}"
                );
            }
            Provenance::PutThenBatchDeleted => {
                put_one(&router, &group, &absent, START_TIME).await;
                delete_batch_one(&router, &case, &group, &absent).await;
            }
            Provenance::BatchPutThenDeleted => {
                put_batch(&router, &group, &[&absent, "batch-sibling"]).await;
                let (status, code, message) = delete_one(&router, &group, &absent).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: deleting a batch-created action must be served, got {status} \
                     {code:?} {message:?}"
                );
            }
            Provenance::UpsertedThenDeleted => {
                put_one(&router, &group, &absent, START_TIME).await;
                put_one(&router, &group, &absent, UPSERT_START_TIME).await;
                let (status, code, message) = delete_one(&router, &group, &absent).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: deleting an upserted action must be served, got {status} \
                     {code:?} {message:?}"
                );
            }
            Provenance::LiveOnAnotherGroup => {
                put_one(&router, &other_group, &absent, START_TIME).await;
            }
        }

        // The refusal under test.
        let (status, code, message) = delete_one(&router, &group, &absent).await;
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (400, VALIDATION_ERROR, ABSENT_ACTION_MESSAGE),
            "case {case:?} ({absent:?}): expected the refusal AWS states, got {status} {code:?} \
             {message:?}"
        );
        assert!(
            !message.contains(&absent),
            "case {case:?}: the name asked for must not appear in {message:?}"
        );
        assert!(
            !message.contains(DETAIL_SEPARATOR),
            "case {case:?}: the sentence carries no detail clause, got {message:?}"
        );

        // The refused delete changed nothing: the group still holds exactly what it held, and
        // a name living on another group is still live there.
        let mut expected: Vec<String> = vec![kept.to_string()];
        if provenance == Provenance::BatchPutThenDeleted {
            expected.push("batch-sibling".to_string());
        }
        expected.sort();
        let mut remaining = held(&router, &case, &group).await;
        remaining.sort();
        assert_eq!(
            remaining, expected,
            "case {case:?}: a refused delete must delete nothing, expected {expected:?}"
        );
        if provenance == Provenance::LiveOnAnotherGroup {
            assert_eq!(
                held(&router, &case, &other_group).await,
                vec![absent.clone()],
                "case {case:?}: the action of the other group must be untouched"
            );
        }
    }
}

/// RULE, continued: the sentence does not change with how MANY times the name has already been
/// refused, so an idempotent teardown that repeats the delete reads the same answer every time.
#[tokio::test]
async fn repeating_the_refused_delete_reads_the_same_sentence() {
    let group = "asg-absent-repeated";
    let action = "nightly";
    let router = given_groups(&[group]).await;
    put_one(&router, group, action, START_TIME).await;

    // The positive control: the first delete, of an action the group holds, is served.
    let (status, code, message) = delete_one(&router, group, action).await;
    assert_eq!(
        status, 200,
        "the first delete must be served, got {status} {code:?} {message:?}"
    );

    for attempt in 1..=3 {
        let case = format!("re-delete attempt {attempt}");
        let (status, code, message) = delete_one(&router, group, action).await;
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (400, VALIDATION_ERROR, ABSENT_ACTION_MESSAGE),
            "case {case:?}: expected the same refusal every time, got {status} {code:?} \
             {message:?}"
        );
        assert!(
            held(&router, &case, group).await.is_empty(),
            "case {case:?}: the group must hold no action, got {:?}",
            held(&router, &case, group).await
        );
    }
}
