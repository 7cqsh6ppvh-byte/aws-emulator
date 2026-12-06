// SPDX-License-Identifier: CC0-1.0

//! A launch held by SEVERAL `autoscaling:EC2_INSTANCE_LAUNCHING` hooks, from the hold the
//! capacity change takes to the admission the last callback makes.
//!
//! The rule under test, asserted over a SET of inputs rather than one recorded case: a group
//! that carries hooks for the launching transition holds every instance it launches in that
//! transition's wait state, under ONE lifecycle action per hook; a
//! `CompleteLifecycleAction` carrying `CONTINUE` consumes ONLY the action of the hook it
//! names, so the instance goes on reading `Pending:Wait` while any other action is
//! outstanding; the same call REPEATED on the action it already consumed is refused HTTP 400
//! `ValidationError` with the sentence for the half of the address that matched nothing, and
//! releases nothing; and the callback that resolves the LAST outstanding action admits THAT
//! SAME instance — no replacement id — which Amazon EC2 runs.
//!
//! The rows differ along what the rule generalises over: HOW MANY hooks hold one launch (one,
//! two, three — the recorded case is two), which half of the address the callback names (the
//! instance or the action's own token, the two the operation models), how many subnets the
//! group places its capacity across, and the group's `MaxSize`. The wait a client observes is
//! read back over a window of reads, because "the refusal released nothing" is a claim about
//! what the group reports AFTER it, not only at the instant of it.
//!
//! The sentences and the `LifecycleState` values are spelled out here rather than taken from
//! the crate, so no row can pass on the implementation's own word for them.

use std::time::Duration;

use smithy_server_runtime::MultiServiceRouter;

use crate::lifecycle_hook_execution::{
    ec2_state, fixture, held_actions, poll_states, refusal_of, reported_instances, state_of,
    CONTINUE, EC2_RUNNING, IN_SERVICE, LAUNCHING, PENDING_WAIT,
};
use crate::support::{borrowed, p, query, seed_subnets, tag_values};

/// The launch source every group here launches from, the one the hold harness creates.
const TEMPLATE: &str = "lt-hook-execution";

/// The Query error code this service refuses a client request with.
const VALIDATION_ERROR: &str = "ValidationError";

/// The `HeartbeatTimeout` every hook here is stored with, in the documented range ("The range
/// is from 30 to 7200 seconds",
/// `smithy_query(query="operation",operation="PutLifecycleHook")`) and far longer than any
/// window below, so no row's hold is ended by the clock instead of by a callback.
const HEARTBEAT_TIMEOUT: &str = "3600";

/// How long a `LifecycleActionToken` is: `@length(min: 36, max: 36)` on the model's own
/// `LifecycleActionToken` shape.
const TOKEN_LENGTH: usize = 36;

/// How many reads the held instance is observed over while an action is still outstanding, and
/// how far apart.
///
/// The interval only SPACES the reads — nothing here is timed, and a row fails on what the
/// group reports rather than on how long it took — but reading again, repeatedly, is what
/// shows that neither the refused callback nor anything the clock does between two reads
/// releases a hold that is still outstanding.
const OBSERVATION_READS: usize = 20;

/// See [`OBSERVATION_READS`].
const OBSERVATION_INTERVAL: Duration = Duration::from_millis(250);

/// Which half of the address a callback names the action by — the two the model offers
/// (`CompleteLifecycleActionType$InstanceId` and `$LifecycleActionToken`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Address {
    /// The instance holding the action, which is how a client that only watched the group
    /// addresses it.
    ByInstance,
    /// The action's own token, which is what the hold's event carries.
    ByToken,
}

/// One case of the rule.
#[derive(Debug)]
struct Row {
    case: &'static str,
    /// How many launching hooks the group carries, which is how many actions hold one launch.
    hooks: usize,
    /// How many subnets the group places its capacity across.
    subnets: usize,
    /// The group's `MaxSize`.
    max_size: i32,
    /// How each callback addresses the action it completes.
    address: Address,
}

/// The rows, differing along what the rule generalises over.
const ROWS: &[Row] = &[
    Row {
        case: "one hook, one subnet, addressed by instance",
        hooks: 1,
        subnets: 1,
        max_size: 1,
        address: Address::ByInstance,
    },
    Row {
        case: "two hooks, two subnets, addressed by instance",
        hooks: 2,
        subnets: 2,
        max_size: 1,
        address: Address::ByInstance,
    },
    Row {
        case: "two hooks, two subnets, addressed by token",
        hooks: 2,
        subnets: 2,
        max_size: 1,
        address: Address::ByToken,
    },
    Row {
        case: "three hooks, three subnets, addressed by instance",
        hooks: 3,
        subnets: 3,
        max_size: 3,
        address: Address::ByInstance,
    },
];

/// The hook names of a row, one per hold.
fn hook_names(count: usize) -> Vec<String> {
    (0..count).map(|n| format!("hook-{n}")).collect()
}

/// The sentence a callback naming an instance that is still held, under a hook holding none of
/// it, is refused with: fixed text around the request's own two members.
fn under_hook_sentence(instance_id: &str, hook_name: &str) -> String {
    format!(
        "No active Lifecycle Action found with instance ID {instance_id} and HookName {hook_name}"
    )
}

/// The sentence a callback naming an instance its group holds no action for at all is refused
/// with: the same fixed text with the instance alone.
fn by_instance_sentence(instance_id: &str) -> String {
    format!("No active Lifecycle Action found with instance ID {instance_id}")
}

/// And the sentence a callback naming a TOKEN no action of the group is held under is refused
/// with: the token is then the half of the address the caller has to correct.
fn by_token_sentence(token: &str) -> String {
    format!("No active Lifecycle Action found with token {token}")
}

/// Create the group of a row: empty, placed across its subnets, with the `MaxSize` the row
/// states and a grace period of no seconds, so nothing but the hooks stands in front of the
/// launch.
async fn create_group(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    zone_identifier: &str,
    max_size: i32,
) {
    let params = vec![
        p("AutoScalingGroupName", group),
        p("LaunchTemplate.LaunchTemplateName", TEMPLATE),
        p("MinSize", "0"),
        p("MaxSize", max_size.to_string()),
        p("DesiredCapacity", "0"),
        p("VPCZoneIdentifier", zone_identifier),
        p("HealthCheckGracePeriod", "0"),
    ];
    let (status, body) = query(router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the group {group:?} must be created, got {status} with {body:?}"
    );
}

/// Store one launching hook on the group; the stored set is asserted through
/// `DescribeLifecycleHooks`.
async fn put_hook(router: &MultiServiceRouter, case: &str, group: &str, hook: &str) {
    let params = vec![
        p("AutoScalingGroupName", group),
        p("LifecycleHookName", hook),
        p("LifecycleTransition", LAUNCHING),
        p("DefaultResult", CONTINUE),
        p("HeartbeatTimeout", HEARTBEAT_TIMEOUT),
    ];
    let (status, body) = query(router, "PutLifecycleHook", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the hook {hook:?} must be stored, got {status} with {body:?}"
    );
}

/// The hook names the group reports, in the order it reports them.
async fn reported_hooks(router: &MultiServiceRouter, case: &str, group: &str) -> Vec<String> {
    let (status, body) = query(
        router,
        "DescribeLifecycleHooks",
        &[("AutoScalingGroupName", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the hooks of {group:?} must be readable, got {status} with {body:?}"
    );
    tag_values(&body, "LifecycleHookName")
}

/// Post one `CompleteLifecycleAction` carrying `members` beyond the group, the hook and the
/// result, and answer its `(status, body)`.
async fn callback(
    router: &MultiServiceRouter,
    group: &str,
    hook: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut params: Vec<(&str, &str)> = vec![
        ("AutoScalingGroupName", group),
        ("LifecycleHookName", hook),
        ("LifecycleActionResult", CONTINUE),
    ];
    params.extend_from_slice(members);
    query(router, "CompleteLifecycleAction", &params).await
}

/// The rule, for one row.
async fn the_launch_hold_rule_holds_for(index: usize, row: &Row) {
    let case = row.case;
    let (router, engine, _) = fixture().await;
    // Every subnet of ONE VPC, so the group places its capacity across the row's own
    // declaration and the launch is refused by no attachment.
    let zone_identifier = seed_subnets(&engine, row.subnets)
        .iter()
        .map(|subnet| subnet.id.clone())
        .collect::<Vec<String>>()
        .join(",");
    let group = format!("asg-launch-hold-{index}");
    create_group(&router, case, &group, &zone_identifier, row.max_size).await;

    let hooks = hook_names(row.hooks);
    for hook in &hooks {
        put_hook(&router, case, &group, hook).await;
    }
    let mut listed = reported_hooks(&router, case, &group).await;
    listed.sort();
    assert_eq!(
        listed, hooks,
        "case {case:?}: the group must list every hook it carries before the launch"
    );

    // The capacity change that launches the instance the hooks hold.
    let (status, body) = query(
        &router,
        "SetDesiredCapacity",
        &[
            ("AutoScalingGroupName", group.as_str()),
            ("DesiredCapacity", "1"),
            ("HonorCooldown", "false"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the capacity change must be accepted, got {status} with {body:?}"
    );

    // Exactly one instance, held in the launching transition's wait state.
    let instances = poll_states(&router, case, &group, PENDING_WAIT, 1).await;
    let instance_id = instances
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the held instance must be reported"));

    // One action per hook, all of them on that instance, each under its own token of the
    // modelled width.
    let held = held_actions(&engine, &group);
    let mut held_hooks: Vec<String> = held.iter().map(|(_, hook, _)| hook.clone()).collect();
    held_hooks.sort();
    assert_eq!(
        held_hooks, hooks,
        "case {case:?}: every hook of the group must hold one action of the launch, got {held:?}"
    );
    for (held_instance, hook, token) in &held {
        assert_eq!(
            held_instance, &instance_id,
            "case {case:?}: the action of {hook:?} must hold the launched instance, got {held:?}"
        );
        assert_eq!(
            token.len(),
            TOKEN_LENGTH,
            "case {case:?}: the token of {hook:?} must be {TOKEN_LENGTH} characters, got \
             {token:?}"
        );
    }

    for (resolved, hook) in hooks.iter().enumerate() {
        let token = held
            .iter()
            .find(|(_, held_hook, _)| held_hook == hook)
            .map(|(_, _, token)| token.clone())
            .unwrap_or_else(|| panic!("case {case:?}: the hold of {hook:?} must carry a token"));
        // The members the callback addresses its action by, and the sentence the IDENTICAL
        // call is refused with once that action is consumed: the token when it named one,
        // otherwise the instance — qualified by the hook exactly while the instance is still
        // held by another hook's action.
        let outstanding = row.hooks - resolved - 1;
        let (members, repeated) = match row.address {
            Address::ByInstance => (
                vec![("InstanceId", instance_id.as_str())],
                if outstanding == 0 {
                    by_instance_sentence(&instance_id)
                } else {
                    under_hook_sentence(&instance_id, hook)
                },
            ),
            Address::ByToken => (
                vec![("LifecycleActionToken", token.as_str())],
                by_token_sentence(&token),
            ),
        };

        let (status, body) = callback(&router, &group, hook, &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the callback of {hook:?} must be accepted, got {status} with \
             {body:?}"
        );
        assert!(
            !body.contains("<Error"),
            "case {case:?}: the accepted callback of {hook:?} must answer no error, got {body:?}"
        );

        // The holds the callback did NOT address, which the refusal below must leave alone.
        let still_held = held_actions(&engine, &group);
        assert_eq!(
            still_held.len(),
            outstanding,
            "case {case:?}: the callback of {hook:?} must consume that hook's action and no \
             other, got {still_held:?}"
        );

        // The IDENTICAL call, on the action it already consumed.
        let (status, body) = callback(&router, &group, hook, &members).await;
        assert_eq!(
            status, 400,
            "case {case:?}: the repeated callback of {hook:?} must be refused, got {status} \
             with {body:?}"
        );
        let (code, message) = refusal_of(&body);
        assert_eq!(
            (code.as_str(), message.as_str()),
            (VALIDATION_ERROR, repeated.as_str()),
            "case {case:?}: the repeated callback of {hook:?} must be refused \
             {VALIDATION_ERROR} {repeated:?}, got {code:?} {message:?}"
        );
        assert_eq!(
            held_actions(&engine, &group),
            still_held,
            "case {case:?}: the refused callback of {hook:?} must release nothing"
        );

        if outstanding == 0 {
            break;
        }
        // An action is still outstanding, so the instance is still waiting — over a window of
        // reads, because the refusal releases nothing afterwards either.
        for read in 0..OBSERVATION_READS {
            let state = state_of(&router, case, &group, &instance_id).await;
            assert_eq!(
                state.as_deref(),
                Some(PENDING_WAIT),
                "case {case:?}: read {read} after the callback of {hook:?}, with {outstanding} \
                 action(s) outstanding, must report {instance_id} {PENDING_WAIT:?}, got {state:?}"
            );
            assert_eq!(
                held_actions(&engine, &group),
                still_held,
                "case {case:?}: read {read} after the callback of {hook:?} must leave the \
                 outstanding actions alone"
            );
            tokio::time::sleep(OBSERVATION_INTERVAL).await;
        }
    }

    // The callback that resolved the LAST action admitted THAT SAME instance: the span this
    // service owes an instance coming into service was spent in the wait, so the next read
    // reports it in service — and the group launched no replacement for it.
    let state = state_of(&router, case, &group, &instance_id).await;
    assert_eq!(
        state.as_deref(),
        Some(IN_SERVICE),
        "case {case:?}: the released instance {instance_id} must be reported {IN_SERVICE:?} on \
         the next read, got {state:?}"
    );
    let reported = reported_instances(&router, case, &group).await;
    assert_eq!(
        reported,
        vec![instance_id.clone()],
        "case {case:?}: the group must hold the instance it held all along and no replacement, \
         got {reported:?}"
    );
    assert!(
        held_actions(&engine, &group).is_empty(),
        "case {case:?}: every action of the launch must be resolved, got {:?}",
        held_actions(&engine, &group)
    );
    let ec2 = ec2_state(&router, case, &instance_id).await;
    assert_eq!(
        ec2, EC2_RUNNING,
        "case {case:?}: Amazon EC2 must report the admitted instance {instance_id} \
         {EC2_RUNNING:?}, got {ec2:?}"
    );
}

/// One hook holding one launch: the hold, the callback, the refusal of the repeat and the
/// admission.
#[tokio::test]
async fn one_launching_hook_holds_the_launch_until_its_own_callback() {
    the_launch_hold_rule_holds_for(0, &ROWS[0]).await;
}

/// TWO hooks, addressed by the instance: the first callback releases only its own hook, so the
/// instance stays held, and the repeat is refused naming the hook.
#[tokio::test]
async fn two_launching_hooks_each_release_only_their_own_action() {
    the_launch_hold_rule_holds_for(1, &ROWS[1]).await;
}

/// The same two hooks addressed by the action's own TOKEN, which is refused naming the token.
#[tokio::test]
async fn a_token_addressed_callback_releases_only_its_own_action() {
    the_launch_hold_rule_holds_for(2, &ROWS[2]).await;
}

/// THREE hooks: the instance proceeds only once the last of them has carried on.
#[tokio::test]
async fn three_launching_hooks_hold_the_launch_until_the_last_callback() {
    the_launch_hold_rule_holds_for(3, &ROWS[3]).await;
}
