// SPDX-License-Identifier: CC0-1.0

//! WHY an instance left, as `DescribeInstances` reports it: the `StateTransitionReason` of an
//! instance Amazon EC2 itself terminated DURING its launch, over the wire.
//!
//! RULE under test: an instance Amazon EC2 takes back because something the launch named would
//! not serve it was terminated during its launch rather than shut down by anybody, so "the
//! reason for the most recent state transition" (`Instance$StateTransitionReason`) it reports
//! is the launch-failure CLASS — `Client.InternalError`, which the model's own catalog of
//! state-change classes glosses as "a client error caused the instance to terminate during
//! launch" (`smithy_query(query="doc",shape="StateReason",member="Message")`) — and not the
//! `User initiated (<date>)` sentence a shutdown somebody asked for records. WHICH client
//! error it was stays on the instance's `StateReason` beside it, so the two members together
//! say both that the launch failed and what failed it.
//!
//! The rows span what the rule generalises over: WHERE the unusable reference comes from (the
//! request's own `BlockDeviceMappings` and a launch template's), WHICH device it is for (the
//! AMI's own root device and another one), and WHICH refusal the reference draws (a disabled
//! key, a key scheduled for deletion, and a reference naming no key of the account at all) —
//! beside the two controls that pin the other side of the rule: a launch nothing refuses
//! reports the EMPTY reason, and a termination a CALLER asked for still reports the
//! user-initiated sentence. So no row is the specification.
//!
//! The harness is `launch_volume_encryption_key`'s: Amazon EC2 and AWS KMS on ONE engine, each
//! driven over its own wire, and every key a row names minted and moved through KMS's own API.

use std::time::Instant;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, indexed};
use super::launch_volume_encryption_key::{
    describe, emulator, key, kms_ok, launch, request_mapping, root_device, template,
    template_mapping, Params, OTHER_DEVICE, PENDING, POLL_DEADLINE, POLL_INTERVAL, REGION, RUNNING,
    SHUTTING_DOWN, TERMINATED,
};
use super::wire::{child, child_text, document};

/// The `StateTransitionReason` an instance Amazon EC2 terminated during its launch reports —
/// the whole member, with no instant and no sentence of its own.
///
/// Spelled out here rather than imported from the service crate, so a wrong constant in the
/// implementation cannot make this suite pass.
const LAUNCH_FAILED_REASON: &str = "Client.InternalError";

/// What the same member reads when a CALLER asked for the shutdown: the sentence opens with
/// this and carries the instant of that call, which is a per-run value no case asserts.
const USER_INITIATED_OPENING: &str = "User initiated (";

/// The `StateReason$Code` of the one refusal the unusable-reference rows draw, likewise
/// spelled out here: it is what says WHICH client error ended the launch the class above
/// reports.
const INVALID_KEY_STATE_CODE: &str = "Client.InvalidKMSKey.InvalidState";

/// The `StateReason$Code` a shutdown a caller asked for records, for the same reason.
const USER_INITIATED_SHUTDOWN_CODE: &str = "Client.UserInitiatedShutdown";

/// A key ARN of the right form that names no key of the account: the reference resolves to
/// nothing, so the volume has no key to be encrypted under — the third refusal the table
/// spans.
const ABSENT_KEY: &str = "11111111-2222-3333-4444-555555555555";

/// What one instance reports about where it is and why: its `InstanceStateName`, the whole
/// `StateTransitionReason` member (absent reported as `None`) and the `StateReason` code.
#[derive(Debug, Clone)]
struct Reported {
    state: String,
    reason: Option<String>,
    state_reason_code: Option<String>,
}

/// Read those three members off a `DescribeInstances` body, through the document so the
/// members of the INSTANCE are never confused with members of the same name elsewhere.
fn reported(case: &str, body: &str) -> Reported {
    let parsed = document(case, body);
    let instance = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "instanceState").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no instance reported in {body}"));
    Reported {
        state: child(instance, "instanceState")
            .and_then(|state| child_text(state, "name"))
            .unwrap_or_default(),
        reason: child_text(instance, "reason"),
        state_reason_code: child(instance, "stateReason")
            .and_then(|reason| child_text(reason, "code")),
    }
}

/// What the instance `instance_id` reports once the moves the clock owed it have been made:
/// looked for again until it is in a state it stays in, or until [`POLL_DEADLINE`] passes, so
/// the answer is the one the clock settled on however fast the host runs.
async fn settled(router: &MultiServiceRouter, case: &str, instance_id: &str) -> Reported {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let body = describe(router, case, instance_id).await;
        let reading = reported(case, &body);
        if reading.state != PENDING && reading.state != SHUTTING_DOWN {
            return reading;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {instance_id} must settle, last answer {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The instance id a served launch answers with.
fn launched_instance(case: &str, body: &str) -> String {
    element(body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: the launch must report its instance: {body}"))
}

/// RULE: a launch Amazon EC2 ended itself reports the launch-failure class; one nothing
/// refused reports the empty reason.
#[tokio::test]
async fn an_instance_terminated_during_its_launch_reports_the_launch_failure_class() {
    let router = emulator();
    let root = root_device(&router, "the root device probe").await;

    // Each key is minted by KMS itself and then moved into the state its row is about, through
    // KMS's own API.
    let disabled = key(&router, "a disabled key").await;
    kms_ok(
        &router,
        "a disabled key",
        "DisableKey",
        json!({ "KeyId": disabled.clone() }),
    )
    .await;
    let pending_deletion = key(&router, "a key pending deletion").await;
    kms_ok(
        &router,
        "a key pending deletion",
        "ScheduleKeyDeletion",
        json!({ "KeyId": pending_deletion.clone(), "PendingWindowInDays": 7 }),
    )
    .await;
    let usable = key(&router, "a key that serves").await;

    // (case, the fields the launch carries, whether Amazon EC2 ends the launch)
    let mut rows: Vec<(String, Params, bool)> = vec![
        (
            "a disabled key on the root device of the request's own mapping".to_string(),
            request_mapping(&root, &[("Encrypted", "true"), ("KmsKeyId", &disabled)]),
            true,
        ),
        (
            "a key scheduled for deletion, on the root device".to_string(),
            request_mapping(
                &root,
                &[("Encrypted", "true"), ("KmsKeyId", &pending_deletion)],
            ),
            true,
        ),
        (
            "a key reference no key of the account carries".to_string(),
            request_mapping(&root, &[("Encrypted", "true"), ("KmsKeyId", ABSENT_KEY)]),
            true,
        ),
        (
            "a disabled key on a device that is not the root one".to_string(),
            request_mapping(
                OTHER_DEVICE,
                &[("Encrypted", "true"), ("KmsKeyId", &disabled)],
            ),
            true,
        ),
        (
            "a launch nothing refuses, naming no customer managed key".to_string(),
            Vec::new(),
            false,
        ),
        (
            "a launch under a key that serves".to_string(),
            request_mapping(&root, &[("Encrypted", "true"), ("KmsKeyId", &usable)]),
            false,
        ),
    ];
    // The same two outcomes reached through a launch TEMPLATE, which is the launch form a
    // workload that scales uses: where the mapping came from is nothing the rule turns on.
    for (index, (case, key_id, withdrawn)) in [
        ("a template naming a disabled key", &disabled, true),
        ("a template naming a key that serves", &usable, false),
    ]
    .into_iter()
    .enumerate()
    {
        let named = template(
            &router,
            case,
            &format!("withdrawn-launch-{index}"),
            &template_mapping(&root, &[("Encrypted", "true"), ("KmsKeyId", key_id)]),
        )
        .await;
        rows.push((case.to_string(), vec![named], withdrawn));
    }

    for (case, params, withdrawn) in &rows {
        let (status, body) = launch(&router, params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the launch is accepted whatever the key's state, got {status} \
             with {body}"
        );
        let instance_id = launched_instance(case, &body);
        let reading = settled(&router, case, &instance_id).await;
        if *withdrawn {
            assert_eq!(
                reading.state, TERMINATED,
                "case {case:?}: expected {TERMINATED}, got {reading:?} for {instance_id}"
            );
            assert_eq!(
                reading.reason.as_deref(),
                Some(LAUNCH_FAILED_REASON),
                "case {case:?}: expected the transition reason {LAUNCH_FAILED_REASON:?}, got \
                 {reading:?} for {instance_id}"
            );
            // The two members together: the CLASS says the launch failed, the state reason
            // says what failed it.
            assert_eq!(
                reading.state_reason_code.as_deref(),
                Some(INVALID_KEY_STATE_CODE),
                "case {case:?}: expected the state reason {INVALID_KEY_STATE_CODE}, got \
                 {reading:?} for {instance_id}"
            );
        } else {
            assert_eq!(
                reading.state, RUNNING,
                "case {case:?}: expected {RUNNING}, got {reading:?} for {instance_id}"
            );
            // An instance nothing moved has made no transition anybody can name, which EC2
            // reports as the EMPTY member rather than as a class.
            assert_eq!(
                reading.reason.as_deref(),
                Some(""),
                "case {case:?}: expected the empty transition reason, got {reading:?} for \
                 {instance_id}"
            );
        }
    }
}

/// The other side of the rule: a termination a CALLER asked for is not a launch failure, so it
/// keeps the user-initiated sentence and its own state reason.
#[tokio::test]
async fn a_termination_a_caller_asked_for_keeps_the_user_initiated_reason() {
    let router = emulator();
    let case = "an instance a caller terminated";

    let (status, body) = launch(&router, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the launch must be served, got {status} with {body}"
    );
    let instance_id = launched_instance(case, &body);
    // Terminated once it is up, so the instance the caller ends is one that really launched.
    let running = settled(&router, case, &instance_id).await;
    assert_eq!(
        running.state, RUNNING,
        "case {case:?}: the instance must run before it is terminated, got {running:?}"
    );

    let (status, body) = call(
        &router,
        REGION,
        "TerminateInstances",
        &indexed("InstanceId", &[instance_id.as_str()]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: TerminateInstances must answer 200, got {status} with {body}"
    );

    let reading = settled(&router, case, &instance_id).await;
    assert_eq!(
        reading.state, TERMINATED,
        "case {case:?}: expected {TERMINATED}, got {reading:?} for {instance_id}"
    );
    let reason = reading.reason.clone().unwrap_or_default();
    assert!(
        reason.starts_with(USER_INITIATED_OPENING),
        "case {case:?}: expected a reason opening {USER_INITIATED_OPENING:?}, got {reading:?} \
         for {instance_id}"
    );
    assert_ne!(
        reason, LAUNCH_FAILED_REASON,
        "case {case:?}: a shutdown a caller asked for is no launch failure, got {reading:?}"
    );
    assert_eq!(
        reading.state_reason_code.as_deref(),
        Some(USER_INITIATED_SHUTDOWN_CODE),
        "case {case:?}: expected the state reason {USER_INITIATED_SHUTDOWN_CODE}, got \
         {reading:?} for {instance_id}"
    );
}
