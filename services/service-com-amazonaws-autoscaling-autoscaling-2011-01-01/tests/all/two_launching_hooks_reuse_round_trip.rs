// SPDX-License-Identifier: CC0-1.0

//! The round trip a client that bootstraps instances behind LAUNCHING lifecycle hooks makes:
//! the launch is parked in the wait state, each callback releases only its own hook, a callback
//! REPLAYED on the action it already consumed is refused and releases nothing, and the last
//! callback admits that same instance into service.
//!
//! The rule under test, asserted over a SET of inputs rather than one recorded case: **while any
//! lifecycle action of an instance is outstanding the group reports that instance in the wait
//! state of the transition it is taking, and nothing but the resolution of the LAST of those
//! actions moves it on — one `CompleteLifecycleAction` resolves only the action of the hook it
//! names, the instance is the account's own Amazon EC2 instance and runs for the whole of the
//! wait (which is what a user-data program is given the wait for), a call addressing an action
//! that is no longer outstanding is refused with HTTP 400, the Query code `ValidationError` and
//! the sentence quoting the request's own `InstanceId` and `LifecycleHookName` while leaving
//! every hold exactly where it was, and the resolution of the last action admits THAT instance
//! id — no replacement launch — to `InService`.**
//!
//! The rows differ along what the rule generalises over: HOW MANY hooks hold the one launch (one,
//! two, three), the ORDER their actions are resolved in (installation order, reverse, middle
//! first) and the `HeartbeatTimeout` each hook states (both published bounds of the range and a
//! value inside it, none of which any row waits out). Every hold is observed over a RUN of
//! re-reads rather than for a span, so a row fails on the first read that finds the instance
//! released.
//!
//! The lifecycle-hold harness (groups, hooks, callbacks and the readers) is owned by
//! `lifecycle_hook_execution.rs`; this suite drives those helpers and adds only what is its own.
//! `crate::hook_qualified_lifecycle_action_refusal` pins the SENTENCE a refused callback carries
//! across the forms its hook name can take; this suite is the whole client round trip the
//! sentence is one step of, and
//! `core/router/tests/all/asg_two_launching_hooks_reuse_on_a_started_emulator.rs` pins that round
//! trip on the emulator a client STARTS.

use smithy_server_runtime::MultiServiceRouter;

use crate::lifecycle_hook_execution::{
    complete, create_group, fixture, held_actions, instance_states, poll_ec2_state, poll_states,
    poll_until_state_of, refusal_of, set_capacity, CONTINUE, EC2_RUNNING, IN_SERVICE, LAUNCHING,
    PENDING_WAIT,
};
use crate::support::query;

/// The Query error code a semantic refusal of `CompleteLifecycleAction` carries: the operation
/// models no client-side error at all
/// (`smithy_query(query="operation",operation="CompleteLifecycleAction")` declares only
/// `ResourceContentionFault`), so this is the protocol's common client refusal.
const VALIDATION_ERROR: &str = "ValidationError";

/// How many times a leg LOOKS AGAIN at an instance that must stay held before it accepts that the
/// hold is standing. A re-read loop rather than a wait: the hold is released by a call, never by
/// the clock, so every look reads the group again and the leg fails on the first look that finds
/// it released.
const HELD_LOOKS: usize = 4;

/// The whole sentence a callback addressing an action that is no longer outstanding is refused
/// with while the instance it names IS still held, spelled out here rather than taken from the
/// crate so no row can pass on the handler's own word for it.
fn hook_qualified_sentence(instance_id: &str, hook_name: &str) -> String {
    format!("No active Lifecycle Action found with instance ID {instance_id} and HookName {hook_name}")
}

/// The same fixed text for an instance the group holds no outstanding action for at all: the
/// instance id is then its only variable part.
fn instance_only_sentence(instance_id: &str) -> String {
    format!("No active Lifecycle Action found with instance ID {instance_id}")
}

/// Store one launching hook stating its own `HeartbeatTimeout`, and assert it was stored.
async fn put_launching_hook(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    hook: &str,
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
            ("DefaultResult", CONTINUE),
            ("HeartbeatTimeout", timeout.as_str()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the hook {hook:?} must be stored, got {status} with {body:?}"
    );
}

/// The hooks of `group` that still hold an outstanding action for `instance_id`, sorted.
fn holding_hooks(
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    group: &str,
    instance_id: &str,
) -> Vec<String> {
    let mut holding: Vec<String> = held_actions(engine, group)
        .into_iter()
        .filter(|(id, _, _)| id == instance_id)
        .map(|(_, hook, _)| hook)
        .collect();
    holding.sort();
    holding
}

/// Assert the group reports `instance_id` in `state` — and holds no other instance — over a run
/// of re-reads, so a release the next read would have shown fails the leg.
async fn stays_at(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    instance_id: &str,
    state: &str,
) {
    for look in 0..HELD_LOOKS {
        let states = instance_states(router, case, group).await;
        assert_eq!(
            states,
            vec![(instance_id.to_string(), state.to_string())],
            "case {case:?}, look {look}: the group must go on reporting {instance_id} in \
             {state:?} and hold no other instance, got {states:?}"
        );
    }
}

/// Post one callback for `hook` addressed at `instance_id`, and answer its status and the
/// `(code, message)` of a refusal.
async fn callback(
    router: &MultiServiceRouter,
    group: &str,
    hook: &str,
    instance_id: &str,
) -> (u16, String, String) {
    let (status, body) = query(
        router,
        "CompleteLifecycleAction",
        &[
            ("AutoScalingGroupName", group),
            ("LifecycleHookName", hook),
            ("LifecycleActionResult", CONTINUE),
            ("InstanceId", instance_id),
        ],
    )
    .await;
    let (code, message) = refusal_of(&body);
    (status, code, message)
}

/// One row: the hooks holding the one launch, the order their actions are resolved in, and the
/// `HeartbeatTimeout` each hook states.
struct Row {
    case: &'static str,
    /// The hooks installed on the group, in installation order.
    hooks: &'static [&'static str],
    /// The positions in `hooks` the callbacks are made in: a permutation of its indices.
    order: &'static [usize],
    /// The window every hook of the row states. Inside the published range ("The range is from 30
    /// to 7200 seconds",
    /// `smithy_query(query="operation",operation="PutLifecycleHook")`) and never waited out here.
    heartbeat_timeout: i32,
}

/// RULE: a launch is held while ANY of its lifecycle actions is outstanding, each callback
/// resolves only its own hook's action, a callback replayed on a resolved action is refused and
/// releases nothing, and the last resolution admits that same instance into service.
#[tokio::test]
async fn a_held_launch_outlives_every_callback_but_the_last() {
    let rows: &[Row] = &[
        Row {
            case: "one hook, the shortest window the range publishes",
            hooks: &["hook-a"],
            order: &[0],
            heartbeat_timeout: 30,
        },
        Row {
            case: "two hooks, resolved in the order they were installed",
            hooks: &["hook-a", "hook-b"],
            order: &[0, 1],
            heartbeat_timeout: 3600,
        },
        Row {
            case: "two hooks, resolved in reverse installation order",
            hooks: &["hook-a", "hook-b"],
            order: &[1, 0],
            heartbeat_timeout: 300,
        },
        Row {
            case: "three hooks, the middle one resolved first, the longest window published",
            hooks: &["hook-a", "hook-b", "hook-c"],
            order: &[1, 2, 0],
            heartbeat_timeout: 7200,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let (router, engine, subnet) = fixture().await;
        let group = format!("asg-held-launch-{index}");
        create_group(&router, case, &group, &subnet, 0, &[]).await;
        for hook in row.hooks {
            put_launching_hook(&router, case, &group, hook, row.heartbeat_timeout).await;
        }
        // Every hook the group carries is listed back for it, which is what a client confirms
        // before it asks for the capacity the hooks are to hold.
        let (status, listed) = query(
            &router,
            "DescribeLifecycleHooks",
            &[("AutoScalingGroupName", group.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the group's hooks must be readable, got {status} with {listed:?}"
        );
        let mut named = crate::support::tag_values(&listed, "LifecycleHookName");
        named.sort();
        let mut installed: Vec<String> = row.hooks.iter().map(|h| (*h).to_string()).collect();
        installed.sort();
        assert_eq!(
            named, installed,
            "case {case:?}: every hook installed must be listed, got {listed:?}"
        );

        // The capacity change, and the one launch it makes parked behind every hook.
        set_capacity(&router, case, &group, 1).await;
        let held = poll_states(&router, case, &group, PENDING_WAIT, 1).await;
        let instance = held
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the held instance must be reported"));
        assert_eq!(
            holding_hooks(&engine, &group, &instance),
            installed,
            "case {case:?}: every hook of the group must hold an action of its own for \
             {instance}"
        );
        stays_at(&router, case, &group, &instance, PENDING_WAIT).await;
        // The instance a launching hook holds is RUNNING: the wait exists so that a program of
        // the client's own can run on it ("a user data script that runs while an instance is in
        // a wait state due to a lifecycle hook",
        // `smithy_query(query="operation",operation="CompleteLifecycleAction")`), which an
        // instance that was not started could not do.
        poll_ec2_state(&router, case, &instance, EC2_RUNNING).await;

        let last = row.order.len() - 1;
        for (made, position) in row.order.iter().enumerate() {
            let hook = row.hooks[*position];
            let (status, code, message) = callback(&router, &group, hook, &instance).await;
            assert_eq!(
                (status, code.as_str(), message.as_str()),
                (200, "", ""),
                "case {case:?}: the callback of {hook:?} must be served, got {status} with \
                 {code:?} {message:?}"
            );
            // Only that hook's own action is gone: every hook that has not called back still
            // holds the instance.
            let still_holding: Vec<String> = row
                .order
                .iter()
                .skip(made + 1)
                .map(|left| row.hooks[*left].to_string())
                .collect();
            let mut expected_holding = still_holding.clone();
            expected_holding.sort();
            assert_eq!(
                holding_hooks(&engine, &group, &instance),
                expected_holding,
                "case {case:?}: the callback of {hook:?} must resolve its own action and no other"
            );

            if made < last {
                // The hold stands while any action is outstanding, and the callback REPLAYED on
                // the action it already consumed is refused for that action — under the hook the
                // request named, quoting the instance the request named — and releases nothing.
                stays_at(&router, case, &group, &instance, PENDING_WAIT).await;
                let expected = hook_qualified_sentence(&instance, hook);
                let (status, code, message) = callback(&router, &group, hook, &instance).await;
                assert_eq!(
                    (status, code.as_str(), message.as_str()),
                    (400, VALIDATION_ERROR, expected.as_str()),
                    "case {case:?}: the callback of {hook:?} replayed on the action it consumed \
                     must be refused, got {status} with {code:?} {message:?}"
                );
                assert_eq!(
                    holding_hooks(&engine, &group, &instance),
                    expected_holding,
                    "case {case:?}: a refused callback of {hook:?} releases nothing"
                );
                stays_at(&router, case, &group, &instance, PENDING_WAIT).await;
            }
        }

        // The last action resolved: THAT instance comes into service — no replacement launch —
        // and the service that owns it goes on reporting it running.
        poll_until_state_of(&router, case, &group, &instance, Some(IN_SERVICE)).await;
        let states = instance_states(&router, case, &group).await;
        assert_eq!(
            states,
            vec![(instance.clone(), IN_SERVICE.to_string())],
            "case {case:?}: the group must hold the instance it launched and no other, got \
             {states:?}"
        );
        poll_ec2_state(&router, case, &instance, EC2_RUNNING).await;
        assert!(
            holding_hooks(&engine, &group, &instance).is_empty(),
            "case {case:?}: an instance in service holds no outstanding action, got {:?}",
            holding_hooks(&engine, &group, &instance)
        );
        // And a callback made once the instance holds nothing is refused for the instance alone:
        // the hook is no longer the half of the address the caller has to correct.
        let expected = instance_only_sentence(&instance);
        let (status, code, message) =
            callback(&router, &group, row.hooks[row.order[last]], &instance).await;
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (400, VALIDATION_ERROR, expected.as_str()),
            "case {case:?}: a callback on an instance that holds nothing must be refused for the \
             instance, got {status} with {code:?} {message:?}"
        );
    }
}

/// The same round trip where the group carries a hook whose action is resolved with the result
/// the recorded client sends, driven through the writer a client uses when it has the action's
/// own TOKEN rather than the instance id — the other half of the published address ("Specify
/// either the token or the instance ID",
/// `smithy_query(query="operation",operation="CompleteLifecycleAction")`).
///
/// One leg rather than a table: what differs from the rows above is only HOW the resolved action
/// was addressed, and the rule is that the hold ends when the LAST action is resolved however
/// each resolution addressed it.
#[tokio::test]
async fn a_token_addressed_callback_resolves_one_hooks_action_too() {
    let case = "two hooks, the first resolved by its token and the second by the instance";
    let (router, engine, subnet) = fixture().await;
    let group = "asg-held-launch-by-token";
    create_group(&router, case, group, &subnet, 0, &[]).await;
    for hook in ["hook-a", "hook-b"] {
        put_launching_hook(&router, case, group, hook, 3600).await;
    }
    set_capacity(&router, case, group, 1).await;
    let held = poll_states(&router, case, group, PENDING_WAIT, 1).await;
    let instance = held
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the held instance must be reported"));
    let token = held_actions(&engine, group)
        .into_iter()
        .find(|(id, hook, _)| id == &instance && hook == "hook-a")
        .map(|(_, _, token)| token)
        .unwrap_or_else(|| panic!("case {case:?}: the hold of hook-a must carry a token"));

    complete(
        &router,
        case,
        group,
        "hook-a",
        &[
            ("LifecycleActionToken", token.as_str()),
            ("LifecycleActionResult", CONTINUE),
        ],
    )
    .await;
    assert_eq!(
        holding_hooks(&engine, group, &instance),
        vec!["hook-b".to_string()],
        "case {case:?}: the token resolved its own hook's action and no other"
    );
    stays_at(&router, case, group, &instance, PENDING_WAIT).await;

    // The same token replayed addresses an action that is no longer outstanding, and the sentence
    // quotes the token the request sent rather than the instance.
    let (status, body) = query(
        &router,
        "CompleteLifecycleAction",
        &[
            ("AutoScalingGroupName", group),
            ("LifecycleHookName", "hook-a"),
            ("LifecycleActionToken", token.as_str()),
            ("LifecycleActionResult", CONTINUE),
        ],
    )
    .await;
    let (code, message) = refusal_of(&body);
    assert_eq!(
        (status, code.as_str(), message.as_str()),
        (
            400,
            VALIDATION_ERROR,
            format!("No active Lifecycle Action found with token {token}").as_str()
        ),
        "case {case:?}: the replayed token must be refused, got {status} with {body:?}"
    );
    stays_at(&router, case, group, &instance, PENDING_WAIT).await;

    complete(
        &router,
        case,
        group,
        "hook-b",
        &[
            ("InstanceId", instance.as_str()),
            ("LifecycleActionResult", CONTINUE),
        ],
    )
    .await;
    poll_until_state_of(&router, case, group, &instance, Some(IN_SERVICE)).await;
    poll_ec2_state(&router, case, &instance, EC2_RUNNING).await;
}
