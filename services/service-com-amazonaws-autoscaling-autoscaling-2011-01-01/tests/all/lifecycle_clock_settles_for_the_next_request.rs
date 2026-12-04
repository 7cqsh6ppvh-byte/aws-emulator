// SPDX-License-Identifier: CC0-1.0

//! WHEN a lifecycle move this service has decided becomes observable: on the FIRST read that
//! follows the call that decided it.
//!
//! The rules under test, each asserted over a SET of inputs rather than one recorded case:
//!
//! 1. A move of a group's instance that a CALL decided — a launch the call made, a scale-in
//!    it chose, a termination it was asked for, a park or a release of a member, the
//!    resolution of a lifecycle hook's hold — is settled for every request after that one.
//!    The call that decides the move reports, records and announces the transient state; the
//!    next request reads the move already made, whatever it is and whichever door started it.
//!    No span of this emulator's own stands between the two, so a client that probes before it
//!    sleeps — which is how a client written against the real service polls — never pays an
//!    interval for a move this service had already made. A move the call makes a REQUEST OF
//!    AMAZON EC2 for is the one exception the rule itself states: a termination "simply makes
//!    a termination request. The instances are not terminated immediately", so the group
//!    reports the member leaving and releases it when that termination is over —
//!    a condition the rows below look for rather than a span anything sleeps for.
//! 2. Because of rule 1 a chain of such moves converges at the pace of the client's own
//!    calls: the two scenarios below drive one end to end, each wait answered by the first
//!    read after the call it waits on, and assert the whole functional tail — that an
//!    ABANDONed termination under a `TerminateHookAbandon` retention trigger of `retain`
//!    parks the instance in `Terminating:Retained` while an unretained twin leaves its group
//!    and is shut down at Amazon EC2, that the retained instance counts towards no capacity
//!    (its group holds a replacement in service beside it with the same `DesiredCapacity`)
//!    and keeps running at Amazon EC2, and that only
//!    `TerminateInstanceInAutoScalingGroup` takes it out — running the group's termination
//!    hook again before it does.
//! 3. An instance held by TWO launch hooks stays in the launching wait state when one of them
//!    is completed; re-completing that consumed action is refused HTTP 400 `ValidationError`
//!    with the sentence naming the instance AND the hook, and releases nothing; completing
//!    the OTHER hook's action admits that same instance to service.
//!
//! Every wait here is either a FIRST read — which is the rule — or a poll for a condition
//! another service's clock owes (Amazon EC2 finishing a shutdown it was asked for); nothing
//! sleeps for a span of this service's own.

use smithy_server_runtime::MultiServiceRouter;

use crate::lifecycle_hook_execution::{
    complete, create_group, ec2_state, fixture, held_actions, poll_ec2_state, poll_states,
    poll_until_state_of, put_hook, refusal_of, reported_instances, reported_states, set_capacity,
    ABANDON, CONTINUE, EC2_RUNNING, EC2_TERMINATED, IN_SERVICE, LAUNCHING, PENDING_WAIT,
    TERMINATING, TERMINATING_RETAINED, TERMINATING_WAIT,
};
use crate::support::{list_members, p, query, tag_value};

/// The `LifecycleState` of a member parked out of service, as the model's
/// `com.amazonaws.autoscaling#LifecycleState` enum spells it.
const STANDBY: &str = "Standby";

/// What every `LifecycleState` of a member on its way out of a group starts with, as that
/// same enum spells them (`Terminating`, `Terminating:Wait`, `Terminating:Proceed`).
const LEAVING: &str = "Terminating";

/// What the group must report for the instance one row of rule 1's table moved, on the FIRST
/// read after the call that decided the move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Settled {
    /// This `LifecycleState`: the move is one this service carries out itself, so it is made
    /// when the call that decided it answers.
    State(&'static str),
    /// Nothing at all — the move took the instance out of the group, and no other service's
    /// clock stands between the call and the release.
    OutOfTheGroup,
    /// A member on its way out: the move asked Amazon EC2 to TERMINATE the instance, which
    /// "simply makes a termination request", so the group reports the member leaving until
    /// that termination is over and releases it when it is.
    LeavingUntilItsTerminationIsOver,
}

/// The Query error code a semantic refusal of a lifecycle-action callback carries.
const VALIDATION_ERROR: &str = "ValidationError";

/// The `TerminateHookAbandon` retention trigger member, and the value that keeps an instance
/// whose termination a hook abandoned — from the model's own
/// `RetentionTriggers$TerminateHookAbandon`: "Set to `retain` to move instances to a retained
/// state."
const RETENTION_TRIGGER: &str = "InstanceLifecyclePolicy.RetentionTriggers.TerminateHookAbandon";
const RETAIN: &str = "retain";

/// What the group reports for each instance it holds, as `(instance id, LifecycleState)`
/// pairs in the order it reports them, read in ONE request.
async fn members(router: &MultiServiceRouter, case: &str, group: &str) -> Vec<(String, String)> {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the group {group:?} must be readable, got {status} with {body:?}"
    );
    list_members(&body, "Instances")
        .into_iter()
        .map(|member| {
            (
                tag_value(member, "InstanceId"),
                tag_value(member, "LifecycleState"),
            )
        })
        .collect()
}

/// The `DesiredCapacity` the group reports.
async fn desired_capacity(router: &MultiServiceRouter, case: &str, group: &str) -> String {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the group {group:?} must be readable, got {status} with {body:?}"
    );
    tag_value(&body, "DesiredCapacity")
}

/// The `LifecycleState` the group reports for `instance_id`, and `None` once it holds the
/// instance no more.
async fn state_of(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    instance_id: &str,
) -> Option<String> {
    members(router, case, group)
        .await
        .into_iter()
        .find(|(id, _)| id == instance_id)
        .map(|(_, state)| state)
}

/// Post one `TerminateInstanceInAutoScalingGroup` naming `instance_id`, which must be
/// accepted.
async fn terminate(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
    should_decrement: bool,
) {
    let (status, body) = query(
        router,
        "TerminateInstanceInAutoScalingGroup",
        &[
            ("InstanceId", instance_id),
            (
                "ShouldDecrementDesiredCapacity",
                if should_decrement { "true" } else { "false" },
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: terminating {instance_id} must be accepted, got {status} with {body:?}"
    );
}

/// The token of the one hold the group has taken, under the hook `hook` when it is named.
fn one_token(
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    case: &str,
    group: &str,
    hook: Option<&str>,
) -> String {
    let held = held_actions(engine, group);
    let mut matching = held
        .iter()
        .filter(|(_, hook_name, _)| hook.is_none_or(|wanted| hook_name == wanted));
    let token = matching
        .next()
        .map(|(_, _, token)| token.clone())
        .unwrap_or_else(|| {
            panic!("case {case:?}: the group {group:?} must hold an action, got {held:?}")
        });
    assert!(
        matching.next().is_none(),
        "case {case:?}: exactly one action must match, got {held:?}"
    );
    token
}

/// WHICH move one row of rule 1's table decides, and what the group must report for the
/// instance it moved on the FIRST read after the call that decided it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decided {
    /// The launch a create made, with capacity asked for in the create itself.
    LaunchByCreate,
    /// The launch a `SetDesiredCapacity` made.
    LaunchByCapacityChange,
    /// The scale-in a `SetDesiredCapacity` chose.
    ScaleIn,
    /// A termination a caller named, which the group replaces.
    TerminationByCaller,
    /// `EnterStandby`, which parks the member.
    Park,
    /// `ExitStandby`, which brings a parked member back.
    Release,
    /// `DetachInstances`, which takes the member out of the group without terminating it.
    Detach,
    /// A launch hook's hold, released with `CONTINUE`.
    LaunchHoldContinued,
    /// A launch hook's hold, released with `ABANDON`: the instance never comes into service.
    LaunchHoldAbandoned,
    /// A termination hook's hold, released with `CONTINUE`.
    TerminationHoldContinued,
    /// A termination hook's hold, released with `ABANDON` under a group that RETAINS such an
    /// instance.
    TerminationHoldAbandonedUnderRetain,
}

/// RULE 1: whatever move of an instance a call decides, the FIRST read after that call
/// reports it made — and a move the call makes a REQUEST OF ANOTHER SERVICE for is reported
/// under way, with the group settling it when that service's clock has.
///
/// The rows differ along what the rule generalises over: the DOOR that decides the move
/// (`CreateAutoScalingGroup`, `SetDesiredCapacity`, `TerminateInstanceInAutoScalingGroup`,
/// `EnterStandby`, `ExitStandby`, `DetachInstances`, `CompleteLifecycleAction`), the
/// DIRECTION it takes the instance (into service, out of service, out of the group, parked,
/// retained) and, for the hook rows, the RESULT the callback carried. Each row issues the
/// deciding call and then exactly ONE read, which is the rule — and a row whose move is a
/// TERMINATION then looks again for the release Amazon EC2's own clock owes, because "the
/// instances are not terminated immediately"
/// (`smithy_query(query="doc",shape="TerminateInstanceInAutoScalingGroup")`).
#[tokio::test]
async fn every_decided_instance_move_is_settled_for_the_first_read() {
    let rows: &[(&str, Decided, Settled)] = &[
        (
            "a launch the create made",
            Decided::LaunchByCreate,
            Settled::State(IN_SERVICE),
        ),
        (
            "a launch a capacity change made",
            Decided::LaunchByCapacityChange,
            Settled::State(IN_SERVICE),
        ),
        (
            "a scale-in a capacity change chose",
            Decided::ScaleIn,
            Settled::LeavingUntilItsTerminationIsOver,
        ),
        (
            "a termination a caller named",
            Decided::TerminationByCaller,
            Settled::LeavingUntilItsTerminationIsOver,
        ),
        ("a member a caller parked", Decided::Park, Settled::State(STANDBY)),
        (
            "a parked member a caller released",
            Decided::Release,
            Settled::State(IN_SERVICE),
        ),
        (
            "a member a caller detached",
            Decided::Detach,
            Settled::OutOfTheGroup,
        ),
        (
            "a launch hold released with CONTINUE",
            Decided::LaunchHoldContinued,
            Settled::State(IN_SERVICE),
        ),
        (
            "a launch hold released with ABANDON",
            Decided::LaunchHoldAbandoned,
            Settled::LeavingUntilItsTerminationIsOver,
        ),
        (
            "a termination hold released with CONTINUE",
            Decided::TerminationHoldContinued,
            Settled::LeavingUntilItsTerminationIsOver,
        ),
        (
            "a termination hold released with ABANDON under retain",
            Decided::TerminationHoldAbandonedUnderRetain,
            Settled::State(TERMINATING_RETAINED),
        ),
    ];

    for (index, (case, decided, expected)) in rows.iter().enumerate() {
        let (router, engine, subnet) = fixture().await;
        let group = format!("asg-settles-{index}");
        let hook = "hold";
        // The group each row drives, and the instance whose move the row is about. Every
        // setup here ends with the group settled, so the only unsettled move is the one the
        // deciding call below makes.
        let subject = match decided {
            Decided::LaunchByCreate => {
                create_group(&router, case, &group, &subnet, 1, &[]).await;
                None
            }
            Decided::LaunchByCapacityChange => {
                create_group(&router, case, &group, &subnet, 0, &[]).await;
                set_capacity(&router, case, &group, 2).await;
                None
            }
            Decided::ScaleIn => {
                create_group(&router, case, &group, &subnet, 2, &[]).await;
                poll_states(&router, case, &group, IN_SERVICE, 2).await;
                set_capacity(&router, case, &group, 1).await;
                // WHICH of the two the group's termination policy picked is not this rule's
                // subject: what the read after the call must show is the group holding the
                // capacity it was set to, with nothing still on its way out.
                None
            }
            Decided::TerminationByCaller => {
                create_group(&router, case, &group, &subnet, 1, &[]).await;
                let held = poll_states(&router, case, &group, IN_SERVICE, 1).await;
                let chosen = held.first().cloned().expect("one member");
                terminate(&router, case, &chosen, false).await;
                Some(chosen)
            }
            Decided::Park => {
                create_group(&router, case, &group, &subnet, 1, &[]).await;
                let held = poll_states(&router, case, &group, IN_SERVICE, 1).await;
                let chosen = held.first().cloned().expect("one member");
                let (status, body) = query(
                    &router,
                    "EnterStandby",
                    &[
                        ("AutoScalingGroupName", group.as_str()),
                        ("InstanceIds.member.1", chosen.as_str()),
                        ("ShouldDecrementDesiredCapacity", "true"),
                    ],
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: EnterStandby must be accepted, got {status} with {body:?}"
                );
                Some(chosen)
            }
            Decided::Release => {
                create_group(&router, case, &group, &subnet, 1, &[]).await;
                let held = poll_states(&router, case, &group, IN_SERVICE, 1).await;
                let chosen = held.first().cloned().expect("one member");
                let (status, body) = query(
                    &router,
                    "EnterStandby",
                    &[
                        ("AutoScalingGroupName", group.as_str()),
                        ("InstanceIds.member.1", chosen.as_str()),
                        ("ShouldDecrementDesiredCapacity", "true"),
                    ],
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: EnterStandby must be accepted, got {status} with {body:?}"
                );
                poll_states(&router, case, &group, STANDBY, 1).await;
                let (status, body) = query(
                    &router,
                    "ExitStandby",
                    &[
                        ("AutoScalingGroupName", group.as_str()),
                        ("InstanceIds.member.1", chosen.as_str()),
                    ],
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: ExitStandby must be accepted, got {status} with {body:?}"
                );
                Some(chosen)
            }
            Decided::Detach => {
                create_group(&router, case, &group, &subnet, 1, &[]).await;
                let held = poll_states(&router, case, &group, IN_SERVICE, 1).await;
                let chosen = held.first().cloned().expect("one member");
                let (status, body) = query(
                    &router,
                    "DetachInstances",
                    &[
                        ("AutoScalingGroupName", group.as_str()),
                        ("InstanceIds.member.1", chosen.as_str()),
                        ("ShouldDecrementDesiredCapacity", "true"),
                    ],
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: DetachInstances must be accepted, got {status} with {body:?}"
                );
                Some(chosen)
            }
            Decided::LaunchHoldContinued | Decided::LaunchHoldAbandoned => {
                create_group(&router, case, &group, &subnet, 0, &[]).await;
                put_hook(&router, case, &group, hook, LAUNCHING, CONTINUE).await;
                set_capacity(&router, case, &group, 1).await;
                let held = poll_states(&router, case, &group, PENDING_WAIT, 1).await;
                let chosen = held.first().cloned().expect("one held member");
                let token = one_token(&engine, case, &group, None);
                let result = if *decided == Decided::LaunchHoldContinued {
                    CONTINUE
                } else {
                    ABANDON
                };
                complete(
                    &router,
                    case,
                    &group,
                    hook,
                    &[
                        ("LifecycleActionToken", token.as_str()),
                        ("LifecycleActionResult", result),
                    ],
                )
                .await;
                Some(chosen)
            }
            Decided::TerminationHoldContinued
            | Decided::TerminationHoldAbandonedUnderRetain => {
                let retention: Vec<(String, String)> =
                    if *decided == Decided::TerminationHoldAbandonedUnderRetain {
                        vec![p(RETENTION_TRIGGER, RETAIN)]
                    } else {
                        Vec::new()
                    };
                create_group(&router, case, &group, &subnet, 1, &retention).await;
                let held = poll_states(&router, case, &group, IN_SERVICE, 1).await;
                let chosen = held.first().cloned().expect("one member");
                put_hook(&router, case, &group, hook, TERMINATING, ABANDON).await;
                terminate(&router, case, &chosen, true).await;
                assert_eq!(
                    state_of(&router, case, &group, &chosen).await.as_deref(),
                    Some(TERMINATING_WAIT),
                    "case {case:?}: the termination hook must hold {chosen} on the first read \
                     after the termination"
                );
                let token = one_token(&engine, case, &group, None);
                let result = if *decided == Decided::TerminationHoldContinued {
                    CONTINUE
                } else {
                    ABANDON
                };
                complete(
                    &router,
                    case,
                    &group,
                    hook,
                    &[
                        ("LifecycleActionToken", token.as_str()),
                        ("LifecycleActionResult", result),
                    ],
                )
                .await;
                Some(chosen)
            }
        };

        // ONE read, straight after the deciding call.
        let reported = members(&router, case, &group).await;
        match (subject, expected) {
            // A row about ONE instance: the group reports it in the state the move left it
            // in, or holds it no more.
            (Some(instance_id), Settled::State(state)) => assert!(
                reported
                    .iter()
                    .any(|(id, held)| id == &instance_id && held == state),
                "case {case:?}: expected {instance_id} reported {state:?} on the first read \
                 after the call that decided the move, got {reported:?}"
            ),
            (Some(instance_id), Settled::OutOfTheGroup) => assert!(
                reported.iter().all(|(id, _)| id != &instance_id),
                "case {case:?}: expected {instance_id} out of the group on the first read \
                 after the call that decided the move, got {reported:?}"
            ),
            // A row whose move asked Amazon EC2 to terminate the instance: the group reports
            // the member leaving on the first read, and releases it once Amazon EC2 has
            // ended it — a condition this looks for, since no Auto Scaling call drives that
            // clock.
            (Some(instance_id), Settled::LeavingUntilItsTerminationIsOver) => {
                assert!(
                    reported
                        .iter()
                        .any(|(id, held)| id == &instance_id && held.starts_with(LEAVING)),
                    "case {case:?}: expected {instance_id} reported leaving the group on the \
                     first read after the call that decided the move, got {reported:?}"
                );
                poll_until_state_of(&router, case, &group, &instance_id, None).await;
            }
            // A row about a LAUNCH, whose instance ids the call itself answers with none of:
            // every instance the group reports is the one the launch placed.
            (None, Settled::State(state)) => {
                assert!(
                    !reported.is_empty(),
                    "case {case:?}: the launch must have placed an instance, got {reported:?}"
                );
                assert!(
                    reported.iter().all(|(_, held)| held == state),
                    "case {case:?}: expected every launched instance reported {state:?} on the \
                     first read after the launch, got {reported:?}"
                );
            }
            // The SCALE-IN row, whose instance the call names none of either: the member the
            // group chose is reported leaving beside the one that stayed, and the group holds
            // the capacity it was set to once that termination is over.
            (None, Settled::LeavingUntilItsTerminationIsOver) => {
                assert!(
                    reported.iter().any(|(_, held)| held.starts_with(LEAVING)),
                    "case {case:?}: expected the member the scale-in chose reported leaving on \
                     the first read after it, got {reported:?}"
                );
                poll_states(&router, case, &group, IN_SERVICE, 1).await;
            }
            (None, Settled::OutOfTheGroup) => {
                unreachable!("a row the call names no instance of states the state it settles in")
            }
        }
    }
}

/// RULE 2: the hook-abandon retention scenario, driven end to end, every wait on this
/// service's own state answered by the FIRST read after the call it waits on.
///
/// Two identical groups, each with a termination hook defaulting to `ABANDON`; the subject
/// additionally carries the `TerminateHookAbandon` retention trigger set to `retain`. The
/// control is what tells the trigger's effect apart from the ordinary termination: the same
/// abandon on the same step shuts the control's instance down.
#[tokio::test]
async fn the_hook_abandon_retention_scenario_converges_on_first_reads() {
    let case = "an abandoned termination under retain, beside an unretained twin";
    let (router, engine, subnet) = fixture().await;
    let hook = "teardown";
    let subject = "asg-retained-subject";
    let control = "asg-retained-control";

    create_group(&router, case, subject, &subnet, 1, &[p(RETENTION_TRIGGER, RETAIN)]).await;
    create_group(&router, case, control, &subnet, 1, &[]).await;
    // The launch each create made is in service for the read that follows it.
    let subject_member = members(&router, case, subject).await;
    assert_eq!(
        subject_member
            .iter()
            .map(|(_, state)| state.clone())
            .collect::<Vec<String>>(),
        vec![IN_SERVICE.to_string()],
        "case {case:?}: the subject group's launch must be in service on the first read, got \
         {subject_member:?}"
    );
    let control_member = members(&router, case, control).await;
    assert_eq!(
        control_member
            .iter()
            .map(|(_, state)| state.clone())
            .collect::<Vec<String>>(),
        vec![IN_SERVICE.to_string()],
        "case {case:?}: the control group's launch must be in service on the first read, got \
         {control_member:?}"
    );
    let subject_instance = subject_member[0].0.clone();
    let control_instance = control_member[0].0.clone();

    put_hook(&router, case, subject, hook, TERMINATING, ABANDON).await;
    put_hook(&router, case, control, hook, TERMINATING, ABANDON).await;

    // Take each member out WITHOUT decrementing the capacity, so each group launches a
    // replacement for the capacity the instance its hook now holds was providing.
    for (group, instance_id) in [
        (subject, &subject_instance),
        (control, &control_instance),
    ] {
        terminate(&router, case, instance_id, false).await;
        let reported = members(&router, case, group).await;
        assert!(
            reported
                .iter()
                .any(|(id, state)| id == instance_id && state == TERMINATING_WAIT),
            "case {case:?}: the group {group} must report {instance_id} {TERMINATING_WAIT:?} on \
             the first read after the termination, got {reported:?}"
        );
        assert_eq!(
            reported
                .iter()
                .filter(|(_, state)| state == IN_SERVICE)
                .count(),
            1,
            "case {case:?}: the group {group} must hold the replacement its capacity owes in \
             service, got {reported:?}"
        );
    }

    // Abandon both holds. The trigger is the only difference between the two groups.
    for group in [subject, control] {
        let token = one_token(&engine, case, group, Some(hook));
        complete(
            &router,
            case,
            group,
            hook,
            &[
                ("LifecycleActionToken", token.as_str()),
                ("LifecycleActionResult", ABANDON),
            ],
        )
        .await;
    }

    // The subject's instance is RETAINED on the first read after its own completion, and
    // Amazon EC2 keeps running it: the termination the hook abandoned did not happen.
    let reported = members(&router, case, subject).await;
    assert!(
        reported
            .iter()
            .any(|(id, state)| id == &subject_instance && state == TERMINATING_RETAINED),
        "case {case:?}: expected {subject_instance} {TERMINATING_RETAINED:?} on the first read \
         after the abandon, got {reported:?}"
    );
    let state = ec2_state(&router, case, &subject_instance).await;
    assert_eq!(
        state, EC2_RUNNING,
        "case {case:?}: Amazon EC2 must keep running the retained {subject_instance}, got \
         {state:?}"
    );
    // It counts towards no capacity: the group holds the replacement in service beside it and
    // its desired capacity has not moved.
    assert_eq!(
        reported
            .iter()
            .filter(|(_, state)| state == IN_SERVICE)
            .count(),
        1,
        "case {case:?}: the retained instance counts towards no capacity, so the group holds a \
         replacement in service beside it, got {reported:?}"
    );
    assert_eq!(
        desired_capacity(&router, case, subject).await,
        "1",
        "case {case:?}: a retained instance moves no capacity"
    );

    // The control's twin is on its way out on the first read after ITS completion, leaves
    // the group once that termination is over, and Amazon EC2 shuts it down on that service's
    // own clock.
    let reported = members(&router, case, control).await;
    assert!(
        reported
            .iter()
            .any(|(id, state)| id == &control_instance && state.starts_with(LEAVING)),
        "case {case:?}: expected {control_instance} leaving the control group on the first read \
         after the abandon, got {reported:?}"
    );
    assert_eq!(
        reported
            .iter()
            .filter(|(_, state)| state == IN_SERVICE)
            .count(),
        1,
        "case {case:?}: the control group holds its replacement in service, got {reported:?}"
    );
    poll_until_state_of(&router, case, control, &control_instance, None).await;
    poll_ec2_state(&router, case, &control_instance, EC2_TERMINATED).await;

    // Only `TerminateInstanceInAutoScalingGroup` takes the retained instance out — and the
    // termination it starts is held by the group's hook again.
    terminate(&router, case, &subject_instance, false).await;
    assert_eq!(
        state_of(&router, case, subject, &subject_instance)
            .await
            .as_deref(),
        Some(TERMINATING_WAIT),
        "case {case:?}: the hook must hold the retained instance's own termination on the first \
         read after it"
    );
    let token = one_token(&engine, case, subject, Some(hook));
    complete(
        &router,
        case,
        subject,
        hook,
        &[
            ("LifecycleActionToken", token.as_str()),
            ("LifecycleActionResult", CONTINUE),
        ],
    )
    .await;
    let reported = members(&router, case, subject).await;
    assert!(
        reported
            .iter()
            .any(|(id, state)| id == &subject_instance && state.starts_with(LEAVING)),
        "case {case:?}: expected {subject_instance} leaving the group on the first read after \
         the completion that carried its termination through, got {reported:?}"
    );
    // And out of the group once that termination is over, leaving exactly one instance in
    // service.
    poll_until_state_of(&router, case, subject, &subject_instance, None).await;
    let reported = members(&router, case, subject).await;
    assert_eq!(
        reported
            .iter()
            .map(|(_, state)| state.clone())
            .collect::<Vec<String>>(),
        vec![IN_SERVICE.to_string()],
        "case {case:?}: exactly one instance is left in service, got {reported:?}"
    );
    poll_ec2_state(&router, case, &subject_instance, EC2_TERMINATED).await;
}

/// RULE 3: an instance two launch hooks hold stays in the launching wait state until BOTH
/// actions are resolved, re-completing a consumed action is refused naming the instance and
/// the hook, and that refusal releases nothing.
#[tokio::test]
async fn an_instance_two_launch_hooks_hold_waits_for_both_completions() {
    let case = "two launching hooks on one group";
    let (router, engine, subnet) = fixture().await;
    let group = "asg-two-launch-hooks";
    let (first, second) = ("hold-a", "hold-b");
    create_group(&router, case, group, &subnet, 0, &[]).await;
    put_hook(&router, case, group, first, LAUNCHING, CONTINUE).await;
    put_hook(&router, case, group, second, LAUNCHING, CONTINUE).await;

    set_capacity(&router, case, group, 1).await;
    // The hold the launch took is observable on the FIRST read after the capacity change.
    let reported = members(&router, case, group).await;
    assert_eq!(
        reported
            .iter()
            .map(|(_, state)| state.clone())
            .collect::<Vec<String>>(),
        vec![PENDING_WAIT.to_string()],
        "case {case:?}: expected exactly one instance {PENDING_WAIT:?} on the first read after \
         the capacity change, got {reported:?}"
    );
    let instance_id = reported[0].0.clone();
    // One hold per hook, both against that instance.
    let held = held_actions(&engine, group);
    let mut hooks: Vec<String> = held
        .iter()
        .map(|(_, hook_name, _)| hook_name.clone())
        .collect();
    hooks.sort_unstable();
    assert_eq!(
        hooks,
        vec![first.to_string(), second.to_string()],
        "case {case:?}: each hook must hold its own action, got {held:?}"
    );

    // The first hook's action, completed by INSTANCE: the other hook is still holding the
    // instance, so the wait goes on.
    let complete_first: [(&str, &str); 2] = [
        ("InstanceId", instance_id.as_str()),
        ("LifecycleActionResult", CONTINUE),
    ];
    complete(&router, case, group, first, &complete_first).await;
    assert_eq!(
        state_of(&router, case, group, &instance_id).await.as_deref(),
        Some(PENDING_WAIT),
        "case {case:?}: an instance another hook still holds stays in the launching wait state"
    );
    let still_held = held_actions(&engine, group);
    assert_eq!(
        still_held
            .iter()
            .map(|(_, hook_name, _)| hook_name.clone())
            .collect::<Vec<String>>(),
        vec![second.to_string()],
        "case {case:?}: the completed hook holds nothing and the other still does, got \
         {still_held:?}"
    );

    // The SAME call again: the action it addresses is consumed, so it is refused naming the
    // instance and the hook — and it releases nothing.
    let mut params: Vec<(&str, &str)> = vec![
        ("AutoScalingGroupName", group),
        ("LifecycleHookName", first),
    ];
    params.extend_from_slice(&complete_first);
    let (status, body) = query(&router, "CompleteLifecycleAction", &params).await;
    assert_eq!(
        status, 400,
        "case {case:?}: re-completing a consumed action must be refused, got {status} with \
         {body:?}"
    );
    let (code, message) = refusal_of(&body);
    assert_eq!(
        (code.as_str(), message.as_str()),
        (
            VALIDATION_ERROR,
            format!(
                "No active Lifecycle Action found with instance ID {instance_id} and HookName \
                 {first}"
            )
            .as_str()
        ),
        "case {case:?}: expected the sentence naming the instance and the hook, got {body:?}"
    );
    assert_eq!(
        state_of(&router, case, group, &instance_id).await.as_deref(),
        Some(PENDING_WAIT),
        "case {case:?}: the refused callback must release nothing"
    );
    assert_eq!(
        held_actions(&engine, group),
        still_held,
        "case {case:?}: the refused callback must leave the hold the group does carry exactly \
         as it was"
    );

    // The other hook's action, completed: the SAME instance is admitted to service on the
    // first read after it, and Amazon EC2 is running it.
    complete(
        &router,
        case,
        group,
        second,
        &[
            ("InstanceId", instance_id.as_str()),
            ("LifecycleActionResult", CONTINUE),
        ],
    )
    .await;
    let reported = members(&router, case, group).await;
    assert_eq!(
        reported,
        vec![(instance_id.clone(), IN_SERVICE.to_string())],
        "case {case:?}: completing the last hold must admit {instance_id} on the first read \
         after it, got {reported:?}"
    );
    assert!(
        held_actions(&engine, group).is_empty(),
        "case {case:?}: no hold is left on an admitted instance"
    );
    let state = ec2_state(&router, case, &instance_id).await;
    assert_eq!(
        state, EC2_RUNNING,
        "case {case:?}: Amazon EC2 must report the admitted instance {EC2_RUNNING:?}, got \
         {state:?}"
    );
    // And nothing of the chain above was left unsettled: the states a later read reports are
    // the same ones.
    let states = reported_states(&router, case, group).await;
    assert_eq!(
        states,
        vec![IN_SERVICE.to_string()],
        "case {case:?}: a later read reports the same settled state, got {states:?}"
    );
    let instances = reported_instances(&router, case, group).await;
    assert_eq!(
        instances,
        vec![instance_id],
        "case {case:?}: and the same instance, got {instances:?}"
    );
}
