// SPDX-License-Identifier: CC0-1.0

//! A LAUNCHING lifecycle hook stored by the call that FOLLOWS a capacity change, which is the
//! order the service's own documentation lays the sequence out in: change the capacity, add the
//! hook, then do the custom work while the instance sits in the wait state ("Create a launch
//! template or launch configuration with a user data script that runs while an instance is in a
//! wait state due to a lifecycle hook. … If you need more time, record the lifecycle action
//! heartbeat to keep the instance in a wait state using the RecordLifecycleActionHeartbeat API
//! call. If you finish before the timeout period ends, send a callback by using the
//! CompleteLifecycleAction API call",
//! `smithy_query(query="operation",operation="PutLifecycleHook")`).
//!
//! The rules under test, each asserted over a SET of inputs rather than one recorded case:
//!
//! 1. A hook stored for the launching transition is in front of every launch of its group that
//!    the real service would still be PROVISIONING — the launches the group made inside
//!    `LAUNCH_HOOK_CATCH`, whether it still reports them `Pending` or has already admitted them
//!    to service, this emulator having done that provisioning work inside the call. So a hook
//!    stored by the call after a capacity change holds every instance that change launched,
//!    whichever call made the change, however many instances it placed, and however many calls
//!    the client made in between; one stored after that window holds nothing and leaves the
//!    group's members in service. Nothing in the first rows drives the clock: the hold has to
//!    be reachable at the pace a client actually runs.
//! 2. A hold ends at its own deadline with the hook's `DefaultResult` ("The action the Auto
//!    Scaling group takes when the lifecycle hook timeout elapses … Valid values: CONTINUE |
//!    ABANDON", `PutLifecycleHookType$DefaultResult`) — an abandoned launch gives the instance
//!    back and the group is short of the capacity again, a continued one comes into service —
//!    while a `RecordLifecycleActionHeartbeat` RESTARTS that window ("If you need more time,
//!    record the lifecycle action heartbeat to keep the instance in a wait state"), so the
//!    instance it names is still `Pending:Wait` past the ORIGINAL deadline, addressed by its
//!    token or by its instance id alike.
//! 3. A `CompleteLifecycleAction` carrying `CONTINUE` then admits THAT SAME instance id to
//!    `InService`.
//!
//! The hold harness itself — the group, hook and callback writers and the readers the holds are
//! asserted through — belongs to `lifecycle_hook_execution.rs`, which owns it for this crate;
//! this suite drives those helpers rather than keeping a second copy, and adds only what is its
//! own: the capacity paths a hook can arrive after, and the clock drivers rules 1 and 2 need.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_autoscaling_autoscaling_2011_01_01 as autoscaling;

use crate::lifecycle_hook_execution::{
    complete, create_group, fixture, held_actions, poll_states, poll_until_state_of,
    reported_states, set_capacity, state_of, ABANDON, CONTINUE, IN_SERVICE, LAUNCHING, PENDING_WAIT,
};
use crate::support::query;

/// How long a `LifecycleActionToken` is: `@length(min: 36, max: 36)` on the model's own
/// `LifecycleActionToken` shape.
const TOKEN_LENGTH: usize = 36;

/// The two ends of the range `HeartbeatTimeout` is published with, and one value inside it:
/// "The range is from 30 to 7200 seconds"
/// (`smithy_query(query="operation",operation="PutLifecycleHook")`), so a row at each published
/// bound and one in between.
const SHORTEST_HEARTBEAT: i32 = 30;
const LONGEST_HEARTBEAT: i32 = 7200;

/// How far from a deadline a row that is ABOUT that deadline stands while it makes its calls.
///
/// A row drives the stored deadlines rather than waiting for them, and then makes a call or
/// two before it reads the result: this is the room those calls have, so a loaded host takes
/// its time over them instead of crossing the deadline the row placed. Only the deadline the
/// row is testing is tight; every other wait here is the harness's own generous one.
const MARGIN: Duration = Duration::from_secs(5);

/// Store one launching hook on the group, stating its own `HeartbeatTimeout` and
/// `DefaultResult`, and assert it was stored.
///
/// A hook of its own here rather than the harness writer, because these rows are ABOUT the
/// deadline the hook states.
async fn put_launching_hook(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    hook: &str,
    default_result: &str,
    heartbeat_timeout: i32,
) {
    let timeout = heartbeat_timeout.to_string();
    let (status, body) = query(
        router,
        "PutLifecycleHook",
        &[
            ("AutoScalingGroupName", group),
            ("LifecycleHookName", hook),
            ("LifecycleTransition", LAUNCHING),
            ("DefaultResult", default_result),
            ("HeartbeatTimeout", timeout.as_str()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the hook {hook:?} must be stored, got {status} with {body:?}"
    );
}

/// Ask for `desired` capacity through `UpdateAutoScalingGroup`, which must be accepted.
async fn update_capacity(router: &MultiServiceRouter, case: &str, group: &str, desired: i32) {
    let capacity = desired.to_string();
    let (status, body) = query(
        router,
        "UpdateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", group),
            ("DesiredCapacity", capacity.as_str()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateAutoScalingGroup {desired} must be accepted, got {status} with \
         {body:?}"
    );
}

/// The deadline each hold of the group is standing on, as `instance id -> heartbeat deadline`.
///
/// Read off the store because a hold's own deadline is reported nowhere in this service's API:
/// what a client sees of it is the state the instance is in when it runs out, which is what the
/// rows below assert. One hold per instance here, since each group carries one hook.
fn hold_deadlines(
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    group: &str,
) -> BTreeMap<String, SystemTime> {
    let state = autoscaling::state::service_state(&**engine)
        .expect("the Auto Scaling store is mounted on this engine");
    let store = state.lock();
    let mut deadlines = BTreeMap::new();
    let Some(stored) = store.groups.get(group) else {
        return deadlines;
    };
    for instance in &stored.instances {
        for action in &instance.pending_lifecycle_actions {
            deadlines.insert(instance.instance_id.clone(), action.heartbeat_due);
        }
    }
    deadlines
}

/// Drive the clock the holds of `group` are standing on: move every deadline they carry `by`
/// closer, which is what the passage of that much time does to them.
///
/// The shortest `HeartbeatTimeout` the service accepts (30 seconds) outlives any wait a test may
/// make, so a row about what a hold's own deadline does drives the stored instant instead of
/// waiting for it — the way the hook suite times a hold out — and then lets the service
/// materialise what that instant made due on its own.
fn age_every_hold(engine: &std::sync::Arc<engine::InMemoryEngine>, group: &str, by: Duration) {
    let state = autoscaling::state::service_state(&**engine)
        .expect("the Auto Scaling store is mounted on this engine");
    let mut store = state.lock();
    let stored = store
        .groups
        .get_mut(group)
        .unwrap_or_else(|| panic!("the group {group:?} must be stored"));
    for instance in &mut stored.instances {
        for action in &mut instance.pending_lifecycle_actions {
            action.heartbeat_due -= by;
            action.global_due -= by;
        }
    }
}

/// Drive the clock the group's LAUNCHES stand on: move the instant each of its instances was
/// launched at `by` further into the past, which is what the passage of that much time does to
/// it.
///
/// What a row about the far end of the catch window drives: the window
/// (`crate::lifecycle_hook_execution` has no business in it, so it is spelled out in the row
/// table below) outlives any wait a test may make, so the launch is aged instead of waited out.
fn age_every_launch(engine: &std::sync::Arc<engine::InMemoryEngine>, group: &str, by: Duration) {
    let state = autoscaling::state::service_state(&**engine)
        .expect("the Auto Scaling store is mounted on this engine");
    let mut store = state.lock();
    let stored = store
        .groups
        .get_mut(group)
        .unwrap_or_else(|| panic!("the group {group:?} must be stored"));
    for instance in &mut stored.instances {
        instance.launched_at -= by;
    }
}

/// WHICH call changed the capacity the hook then arrives behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CapacityAskedBy {
    /// `CreateAutoScalingGroup` carrying `DesiredCapacity`, which launches as it creates.
    TheCreate,
    /// `SetDesiredCapacity` after a group created empty.
    SetDesiredCapacity,
    /// `UpdateAutoScalingGroup` carrying `DesiredCapacity`, after a group created empty.
    UpdateTheGroup,
}

/// One row of rule 1: how the capacity was asked for, how many instances it placed, and how many
/// further calls the client made before it stored the hook.
struct CatchRow {
    case: &'static str,
    asked_by: CapacityAskedBy,
    instances: i32,
    /// Calls the client makes between the capacity change and the hook — a client doing its own
    /// work before it gets round to the hook, which must not close the window.
    calls_in_between: usize,
}

/// RULE 1: a launching hook stored by the call that follows a capacity change holds every
/// instance that change launched.
///
/// The rows differ along what the rule generalises over: WHICH call asked for the capacity, HOW
/// MANY instances it placed, and HOW MANY calls the client made before storing the hook. No row
/// touches the clock: the hold has to be reachable at the pace a client actually runs, which is
/// what the window exists for.
#[tokio::test]
async fn a_hook_stored_by_the_next_call_holds_the_launch_it_follows() {
    let rows: &[CatchRow] = &[
        CatchRow {
            case: "one instance, the create asked for the capacity",
            asked_by: CapacityAskedBy::TheCreate,
            instances: 1,
            calls_in_between: 0,
        },
        CatchRow {
            case: "two instances, the create asked for the capacity",
            asked_by: CapacityAskedBy::TheCreate,
            instances: 2,
            calls_in_between: 0,
        },
        CatchRow {
            case: "three instances, one read before the hook",
            asked_by: CapacityAskedBy::TheCreate,
            instances: 3,
            calls_in_between: 1,
        },
        CatchRow {
            case: "two instances, SetDesiredCapacity asked for the capacity",
            asked_by: CapacityAskedBy::SetDesiredCapacity,
            instances: 2,
            calls_in_between: 0,
        },
        CatchRow {
            case: "one instance, UpdateAutoScalingGroup asked for the capacity",
            asked_by: CapacityAskedBy::UpdateTheGroup,
            instances: 1,
            calls_in_between: 3,
        },
        CatchRow {
            case: "two instances, a client that makes twenty calls of its own first",
            asked_by: CapacityAskedBy::SetDesiredCapacity,
            instances: 2,
            calls_in_between: 20,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let (router, engine, subnet) = fixture().await;
        let group = format!("asg-next-call-{index}");
        let hook = "hold";
        let case = row.case;
        match row.asked_by {
            CapacityAskedBy::TheCreate => {
                create_group(&router, case, &group, &subnet, row.instances, &[]).await;
            }
            CapacityAskedBy::SetDesiredCapacity => {
                create_group(&router, case, &group, &subnet, 0, &[]).await;
                set_capacity(&router, case, &group, row.instances).await;
            }
            CapacityAskedBy::UpdateTheGroup => {
                create_group(&router, case, &group, &subnet, 0, &[]).await;
                update_capacity(&router, case, &group, row.instances).await;
            }
        }
        // The client's own calls before it gets round to the hook: reads, which change nothing
        // but the time that has passed.
        for _ in 0..row.calls_in_between {
            reported_states(&router, case, &group).await;
        }
        put_launching_hook(&router, case, &group, hook, CONTINUE, SHORTEST_HEARTBEAT).await;

        let wanted = usize::try_from(row.instances).expect("a small positive count");
        let held = poll_states(&router, case, &group, PENDING_WAIT, wanted).await;
        assert_eq!(
            held.len(),
            wanted,
            "case {case:?}: every instance the change launched must be held, got {held:?}"
        );
        // One hold per instance, each under the group's own hook and its own token of the
        // modelled length: the token is the only thing a client can complete the action with.
        let actions = held_actions(&engine, &group);
        assert_eq!(
            actions.len(),
            wanted,
            "case {case:?}: expected one held action per instance, got {actions:?}"
        );
        let mut tokens: Vec<String> = Vec::new();
        for (held_id, hook_name, token) in &actions {
            assert!(
                held.contains(held_id),
                "case {case:?}: the action {token:?} must be held against an instance the group \
                 reports, got {held_id:?} for {held:?}"
            );
            assert_eq!(
                hook_name, hook,
                "case {case:?}: the hold must be taken by the hook just stored, got {actions:?}"
            );
            assert_eq!(
                token.chars().count(),
                TOKEN_LENGTH,
                "case {case:?}: a minted token is {TOKEN_LENGTH} characters, got {token:?}"
            );
            tokens.push(token.clone());
        }
        tokens.sort_unstable();
        let minted = tokens.len();
        tokens.dedup();
        assert_eq!(
            tokens.len(),
            minted,
            "case {case:?}: every hold must carry its own token, got {actions:?}"
        );
    }
}

/// How long after a launch a hook stored for the launching transition is still in front of it,
/// written out here and NOT taken from the crate, so a wrong window in the implementation cannot
/// make a row pass. It is the shortest `HeartbeatTimeout` the service accepts ("The range is from
/// 30 to 7200 seconds",
/// `smithy_query(query="operation",operation="PutLifecycleHook")`). The rows below span it:
/// inside it, at it, and past it.
const CATCH_WINDOW: Duration = Duration::from_secs(30);

/// One row of the far end of rule 1: how old the launch is when the hook arrives, and whether a
/// hook stored then is still in front of it.
struct WindowRow {
    case: &'static str,
    /// How much older than NOW the launch is made before the hook is stored.
    launched: Duration,
    /// Whether the hook is still in front of a launch that old.
    holds: bool,
}

/// RULE 1, far end: the window a launching hook is still in front of a launch in is the one the
/// real service would still be provisioning in — a hook stored inside it holds the launch, and
/// one stored after it holds nothing and leaves the group's members in service.
///
/// The rows differ along the one thing the window generalises over: HOW OLD the launch is. They
/// span it inside — just launched, half way through, five seconds short of the end — and past it
/// — at the window exactly, five seconds beyond, and an age no provisioning would still be
/// running at. The age is driven by moving the launch into the past rather than by waiting for
/// the window to pass.
#[tokio::test]
async fn a_hook_is_in_front_of_the_launches_still_being_provisioned() {
    let rows: &[WindowRow] = &[
        WindowRow { case: "the launch the call before it made", launched: Duration::ZERO, holds: true },
        WindowRow { case: "half way through the window", launched: CATCH_WINDOW / 2, holds: true },
        WindowRow {
            case: "five seconds inside the window",
            launched: CATCH_WINDOW - Duration::from_secs(5),
            holds: true,
        },
        WindowRow { case: "at the window exactly", launched: CATCH_WINDOW, holds: false },
        WindowRow {
            case: "five seconds past the window",
            launched: CATCH_WINDOW + Duration::from_secs(5),
            holds: false,
        },
        WindowRow {
            case: "a member that has been serving for an hour",
            launched: Duration::from_secs(3600),
            holds: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let (router, engine, subnet) = fixture().await;
        let group = format!("asg-window-{index}");
        let hook = "hold";
        let case = row.case;
        create_group(&router, case, &group, &subnet, 2, &[]).await;
        // The launch, made as old as this row is about.
        if row.launched > Duration::ZERO {
            age_every_launch(&engine, &group, row.launched);
        }
        put_launching_hook(&router, case, &group, hook, CONTINUE, SHORTEST_HEARTBEAT).await;

        if row.holds {
            let held = poll_states(&router, case, &group, PENDING_WAIT, 2).await;
            assert_eq!(
                held.len(),
                2,
                "case {case:?}: a hook stored inside the window holds the launch, got {held:?}"
            );
        } else {
            // Nothing held, and nothing moved: the members the group had brought into service
            // are still in service, and no action exists for a callback to address.
            let states = reported_states(&router, case, &group).await;
            assert_eq!(
                states,
                vec![IN_SERVICE.to_string(), IN_SERVICE.to_string()],
                "case {case:?}: a hook stored past the window leaves the group's members in \
                 service, got {states:?}"
            );
            let actions = held_actions(&engine, &group);
            assert!(
                actions.is_empty(),
                "case {case:?}: a hook stored past the window holds no action, got {actions:?}"
            );
        }
    }
}

/// How the heartbeat addresses the action it extends: either half of the address the model
/// publishes ("Specify either the token or the instance ID",
/// `smithy_query(query="operation",operation="RecordLifecycleActionHeartbeat")`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddressedBy {
    /// `LifecycleActionToken`, the action's own minted token.
    Token,
    /// `InstanceId`, the instance the action is holding.
    Instance,
}

/// One row of rules 2 and 3: the window the hook states, what it defaults to when nobody calls
/// back, and how the heartbeat addresses the action it extends.
struct HeartbeatRow {
    case: &'static str,
    heartbeat_timeout: i32,
    default_result: &'static str,
    addressed_by: AddressedBy,
}

/// RULES 2 and 3: a heartbeat restarts the hold's window, so the instance it names is still
/// `Pending:Wait` past the ORIGINAL deadline, while the sibling nobody heartbeated resolves at
/// that deadline to the hook's own `DefaultResult`; a `CONTINUE` callback then admits the
/// heartbeated instance.
///
/// The rows differ along what the rules generalise over: the `HeartbeatTimeout` the hook states
/// (both published bounds of the range and a value inside it), the `DefaultResult` the hold
/// resolves to when the window runs out (`ABANDON`, which gives the instance back, and
/// `CONTINUE`, which brings it into service), and which half of the published address the
/// heartbeat names the action by.
#[tokio::test]
async fn a_heartbeat_restarts_the_window_the_hook_states() {
    let rows: &[HeartbeatRow] = &[
        HeartbeatRow {
            case: "the shortest heartbeat the range publishes, abandoned by default",
            heartbeat_timeout: SHORTEST_HEARTBEAT,
            default_result: ABANDON,
            addressed_by: AddressedBy::Instance,
        },
        HeartbeatRow {
            case: "a window inside the range, abandoned by default, addressed by its token",
            heartbeat_timeout: 300,
            default_result: ABANDON,
            addressed_by: AddressedBy::Token,
        },
        HeartbeatRow {
            case: "the longest heartbeat the range publishes, continued by default",
            heartbeat_timeout: LONGEST_HEARTBEAT,
            default_result: CONTINUE,
            addressed_by: AddressedBy::Instance,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let (router, engine, subnet) = fixture().await;
        let group = format!("asg-heartbeat-{index}");
        let hook = "hold";
        let case = row.case;
        // Two instances launched by the create, and the hook stored by the very next call: one
        // of them is heartbeated and the other is the control the deadline resolves.
        create_group(&router, case, &group, &subnet, 2, &[]).await;
        put_launching_hook(
            &router,
            case,
            &group,
            hook,
            row.default_result,
            row.heartbeat_timeout,
        )
        .await;
        let held = poll_states(&router, case, &group, PENDING_WAIT, 2).await;
        let heartbeated = held
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: two held instances must be reported"));
        let control = held
            .get(1)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: two held instances must be reported"));
        let token = held_actions(&engine, &group)
            .into_iter()
            .find(|(instance_id, _, _)| *instance_id == heartbeated)
            .map(|(_, _, token)| token)
            .unwrap_or_else(|| panic!("case {case:?}: the hold must carry a token"));

        // Drive the clock to five seconds before the window the hook stated runs out: both
        // holds are standing on the same original deadline, with room for a loaded host to
        // take its time over the calls below.
        let window = Duration::from_secs(u64::try_from(row.heartbeat_timeout).expect("a window"));
        age_every_hold(&engine, &group, window - MARGIN);

        let address: (&str, &str) = match row.addressed_by {
            AddressedBy::Token => ("LifecycleActionToken", token.as_str()),
            AddressedBy::Instance => ("InstanceId", heartbeated.as_str()),
        };
        let (status, body) = query(
            &router,
            "RecordLifecycleActionHeartbeat",
            &[
                ("AutoScalingGroupName", group.as_str()),
                ("LifecycleHookName", hook),
                address,
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the heartbeat must be accepted, got {status} with {body:?}"
        );
        // The heartbeat bought another whole window and released nothing: the instance it named
        // is standing on a later deadline than the control, which is still on the original one.
        let deadlines = hold_deadlines(&engine, &group);
        let extended = deadlines
            .get(&heartbeated)
            .copied()
            .unwrap_or_else(|| panic!("case {case:?}: the heartbeated hold must still be held"));
        let original = deadlines
            .get(&control)
            .copied()
            .unwrap_or_else(|| panic!("case {case:?}: the control hold must still be held"));
        assert!(
            extended > original,
            "case {case:?}: the heartbeat must restart the window, so {heartbeated} stands on a \
             later deadline than the control {control}, got {extended:?} against {original:?}"
        );
        let waiting = state_of(&router, case, &group, &heartbeated).await;
        assert_eq!(
            waiting.as_deref(),
            Some(PENDING_WAIT),
            "case {case:?}: a heartbeat keeps {heartbeated} waiting, got {waiting:?}"
        );

        // Now past the original deadline: the control's window has run out and the heartbeated
        // instance's — restarted by the heartbeat — has not.
        age_every_hold(&engine, &group, MARGIN * 2);
        if row.default_result == ABANDON {
            // An abandoned launch never came into service: the instance is given back and the
            // group no longer holds it.
            poll_until_state_of(&router, case, &group, &control, None).await;
        } else {
            // A continued one carries on into service.
            poll_until_state_of(&router, case, &group, &control, Some(IN_SERVICE)).await;
        }
        let past_the_deadline = state_of(&router, case, &group, &heartbeated).await;
        assert_eq!(
            past_the_deadline.as_deref(),
            Some(PENDING_WAIT),
            "case {case:?}: the heartbeated instance {heartbeated} must still be waiting past the \
             original deadline, got {past_the_deadline:?}"
        );

        // RULE 3: the callback admits THAT instance, under the id it was held by.
        complete(
            &router,
            case,
            &group,
            hook,
            &[
                ("InstanceId", heartbeated.as_str()),
                ("LifecycleActionResult", CONTINUE),
            ],
        )
        .await;
        poll_until_state_of(&router, case, &group, &heartbeated, Some(IN_SERVICE)).await;
    }
}
