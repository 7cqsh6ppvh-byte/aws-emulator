// SPDX-License-Identifier: CC0-1.0

//! The event every change of an INSTANCE's state is published as, end to end over the wire.
//!
//! THE RULE: Amazon EC2 is an event source as well as a control plane — whenever an instance
//! changes state, that change is published onto the account's default EventBridge bus as
//! `source` `aws.ec2` / `detail-type` `EC2 Instance State-change Notification`, naming the
//! instance in the envelope's `resources` and carrying in the event `detail` the instance's id
//! and the state it moved INTO. Every move is published, whatever moved it: the launch's own
//! `pending` and the `running` the clock owes it, the `stopping` and `stopped` of a stop, the
//! `pending` and `running` of a start, and the `shutting-down` and `terminated` of a
//! termination — including the `terminated` an instance is owed when the KMS key its volumes
//! name will not produce their data key. So anything that reacts to an instance's lifecycle
//! learns of it without polling Amazon EC2, and a client waiting for the notification is told
//! instead of hanging.
//!
//! The rows span what the rule generalises over: WHICH call moved the instance (a launch, a
//! stop, a start, a termination) and the OUTCOME the move leads to (an instance that comes up,
//! and one that is taken back out because its root volume's KMS key will not serve it).
//!
//! Nothing here reads this crate's own state: AWS KMS, EventBridge and Amazon SQS are mounted
//! BESIDE Amazon EC2 on one engine through the shared harness [`super::instance_event_bus`],
//! exactly as the assembled router mounts them, every key is minted and moved through KMS's
//! own API, and every event is read off the queue a real rule on the real default bus
//! delivered it to.

use serde_json::json;

use super::ec2_query::indexed;
use super::instance_event_bus::{
    ec2_ok, emulator, envelope_states, key, kms_ok, launch, mapping, root_device, until_state,
    until_state_at_once, watched_queue, Watcher, PENDING, RUNNING, SHUTTING_DOWN, TERMINATED,
};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// THE RULE where the caller is as FAST as a caller can be: a state the instance ENTERED is
/// announced whatever moves it on next, so a start made in the very instant the stop it was
/// waiting for completed leaves all four of those moves announced.
///
/// The move an event reports is a fact of the instance's history, not a reading of where the
/// instance is when the event goes out: the stop's `stopped` is published for the move the
/// clock made, even though by then this caller has already put the instance back into
/// `pending`.
#[tokio::test]
async fn the_states_an_instance_entered_are_announced_however_fast_the_next_call_comes() {
    let router = emulator();
    let case = "a start made the instant the stop completes";
    let url = watched_queue(&router, REGION, case, "immediate-restart-moves").await;
    let mut watcher = Watcher::new(url);

    let instance_id = launch(&router, REGION, case, &[]).await;
    // The launch's own two moves, taken off the queue so the stop and the start below are read
    // on their own.
    watcher
        .events_for(&router, REGION, case, &instance_id, 2)
        .await;
    until_state(&router, REGION, case, &instance_id, RUNNING).await;

    ec2_ok(
        &router,
        REGION,
        case,
        "StopInstances",
        &indexed("InstanceId", &[&instance_id]),
    )
    .await;
    until_state_at_once(&router, REGION, case, &instance_id, "stopped").await;
    ec2_ok(
        &router,
        REGION,
        case,
        "StartInstances",
        &indexed("InstanceId", &[&instance_id]),
    )
    .await;

    // All four moves, as a SET: the order two publications made in the same instant reach one
    // queue in is the bus's, while which moves were announced is this service's.
    let delivered = watcher
        .events_for(&router, REGION, case, &instance_id, 4)
        .await;
    let mut announced = envelope_states(case, REGION, &instance_id, &delivered);
    announced.sort();
    assert_eq!(
        announced,
        vec![PENDING, RUNNING, "stopped", "stopping"],
        "case {case:?}: every state {instance_id} entered is announced, whatever moved it on \
         next, got {announced:?}"
    );
}

/// One row of the launch table: the case, the Amazon EBS members the launch's root device
/// entry carries, and the states the instance must announce, in order.
type LaunchRow = (&'static str, Vec<(&'static str, String)>, Vec<&'static str>);

/// THE RULE over the moves a LAUNCH makes: the `pending` the launch answers and the state the
/// clock owes the instance — `running` for a launch whose root volume can be created, and the
/// shutdown through `shutting-down` to `terminated` for one whose root volume's key will not
/// serve it.
#[tokio::test]
async fn a_launch_publishes_every_state_its_instance_moves_into() {
    let router = emulator();
    let url = watched_queue(&router, REGION, "a launch", "instance-moves").await;
    let mut watcher = Watcher::new(url);

    let serving = key(&router, REGION, "a key KMS will produce a data key under").await;
    let disabled = key(&router, REGION, "a disabled key").await;
    kms_ok(
        &router,
        REGION,
        "a disabled key",
        "DisableKey",
        json!({ "KeyId": disabled.clone() }),
    )
    .await;
    let device = root_device(&router, REGION, "the AMI's own root device").await;

    // Each row names the Amazon EBS members its launch's root device entry carries and the
    // states the instance it mints must announce, in order.
    let rows: Vec<LaunchRow> = vec![
        (
            "a launch with no encrypted root volume at all",
            Vec::new(),
            vec![PENDING, RUNNING],
        ),
        (
            "a launch whose root volume's key will serve it",
            vec![("Encrypted", "true".to_string()), ("KmsKeyId", serving)],
            vec![PENDING, RUNNING],
        ),
        (
            "a launch whose root volume's key is disabled",
            vec![
                ("Encrypted", "true".to_string()),
                ("KmsKeyId", disabled.clone()),
            ],
            vec![PENDING, SHUTTING_DOWN, TERMINATED],
        ),
    ];

    for (case, members, expected) in &rows {
        let borrowed: Vec<(&str, &str)> = members
            .iter()
            .map(|(member, value)| (*member, value.as_str()))
            .collect();
        let extra = if borrowed.is_empty() {
            Vec::new()
        } else {
            mapping(&device, &borrowed)
        };
        let instance_id = launch(&router, REGION, case, &extra).await;
        let delivered = watcher
            .events_for(&router, REGION, case, &instance_id, expected.len())
            .await;
        let announced = envelope_states(case, REGION, &instance_id, &delivered);
        assert_eq!(
            announced, *expected,
            "case {case:?}: expected {expected:?} for {instance_id}, got {announced:?}"
        );
    }
}

/// THE RULE over the moves a CALLER makes: a stop, a start and a termination each publish the
/// state they put the instance in and the state the clock then owes it.
#[tokio::test]
async fn a_stop_a_start_and_a_termination_publish_their_own_moves() {
    let router = emulator();
    let case = "the moves a caller makes";
    let url = watched_queue(&router, REGION, case, "caller-moves").await;
    let mut watcher = Watcher::new(url);

    let instance_id = launch(&router, REGION, case, &[]).await;
    // The launch's own moves, taken off the queue so each call below is read on its own.
    let launched = watcher
        .events_for(&router, REGION, case, &instance_id, 2)
        .await;
    assert_eq!(
        envelope_states(case, REGION, &instance_id, &launched),
        vec![PENDING, RUNNING],
        "case {case:?}: the launch announces its own two moves"
    );

    until_state(&router, REGION, case, &instance_id, RUNNING).await;
    ec2_ok(
        &router,
        REGION,
        case,
        "StopInstances",
        &indexed("InstanceId", &[&instance_id]),
    )
    .await;
    let stopped = watcher
        .events_for(&router, REGION, case, &instance_id, 2)
        .await;
    assert_eq!(
        envelope_states(case, REGION, &instance_id, &stopped),
        vec!["stopping", "stopped"],
        "case {case:?}: a stop announces both of its moves"
    );

    until_state(&router, REGION, case, &instance_id, "stopped").await;
    ec2_ok(
        &router,
        REGION,
        case,
        "StartInstances",
        &indexed("InstanceId", &[&instance_id]),
    )
    .await;
    let started = watcher
        .events_for(&router, REGION, case, &instance_id, 2)
        .await;
    assert_eq!(
        envelope_states(case, REGION, &instance_id, &started),
        vec![PENDING, RUNNING],
        "case {case:?}: a start announces both of its moves"
    );

    until_state(&router, REGION, case, &instance_id, RUNNING).await;
    ec2_ok(
        &router,
        REGION,
        case,
        "TerminateInstances",
        &indexed("InstanceId", &[&instance_id]),
    )
    .await;
    let terminated = watcher
        .events_for(&router, REGION, case, &instance_id, 2)
        .await;
    assert_eq!(
        envelope_states(case, REGION, &instance_id, &terminated),
        vec![SHUTTING_DOWN, TERMINATED],
        "case {case:?}: a termination announces both of its moves"
    );

    // A second termination moves the instance nowhere, so it announces nothing: the events are
    // about an instance's moves, not about the calls made.
    ec2_ok(
        &router,
        REGION,
        case,
        "TerminateInstances",
        &indexed("InstanceId", &[&instance_id]),
    )
    .await;
    watcher.drain(&router, REGION, case).await;
    let repeated = watcher.states_of(&instance_id);
    assert!(
        repeated.is_empty(),
        "case {case:?}: a repeated termination announces nothing, got {repeated:?}"
    );
}
