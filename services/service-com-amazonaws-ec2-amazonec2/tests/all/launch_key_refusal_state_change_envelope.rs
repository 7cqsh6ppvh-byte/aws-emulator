// SPDX-License-Identifier: CC0-1.0

//! What a client watching an instance LAUNCH learns about it, end to end over the wire: the
//! verdict `DescribeInstances` settles on, and the IDENTITY the envelope every state change of
//! that instance is published in carries.
//!
//! THE RULE, in one sentence: a launch whose Amazon EBS block device mappings name a KMS key
//! that will not produce their data key is accepted synchronously with the instance `pending`
//! and is then settled `terminated` carrying the key-state `StateReason`, never passing
//! through `running`, while a launch whose key will serve it reaches `running` and is never
//! taken back — and every move either instance makes is published onto the account's default
//! EventBridge bus in the REGION the instance runs in, carrying the caller's account id, that
//! Region and EXACTLY the instance's own ARN in `resources`.
//!
//! `instance_state_change_notifications` pins which moves each door publishes and
//! `launch_root_volume_encryption_key` pins what becomes of the VOLUMES of such a launch;
//! this suite is about the pair a client actually watches — the settled verdict and the
//! envelope's identity — and about the negative half of the rule, which no count of delivered
//! events on its own states: the blocked instance announces no `running`, and the instance
//! that came up announces no `shutting-down` and no `terminated`.
//!
//! The rows span what the rule generalises over: the Region the launch is made in (so the
//! envelope's `region` is the request's and not one Region written into the service), the key
//! state KMS refuses the data key in (disabled, and scheduled for deletion), and WHICH device
//! of the launch names the key (the instance's root device, and a data device beside an
//! unencrypted root) — the key is asked about the launch, not about one device of it.
//!
//! The services are mounted and driven through the shared harness
//! [`super::instance_event_bus`]: AWS KMS, EventBridge and Amazon SQS beside Amazon EC2 on one
//! engine, every key minted and moved through KMS's own API, and every event read off the
//! queue a real rule on the real default bus delivered it to.

use serde_json::json;

use super::ec2_query::indexed;
use super::instance_event_bus::{
    ec2_ok, emulator, envelope_states, key, kms_ok, launch, mapping, root_device, watched_queue,
    Watcher, PENDING, POLL_DEADLINE, POLL_INTERVAL, RUNNING, SHUTTING_DOWN, TERMINATED,
};
use super::wire::{child, child_text, document};

/// The `StateReason$Code` Amazon EC2 records on an instance it took back because the KMS key
/// its volumes were to be encrypted under will not produce their data key.
const INVALID_KMS_KEY_STATE_CODE: &str = "Client.InvalidKMSKey.InvalidState";

/// The whole `StateReason$Message` that goes with it: fixed text for this class of refusal —
/// the code, a colon and the sentence — carrying no part of the request and no key id.
const INVALID_KMS_KEY_STATE_MESSAGE: &str =
    "Client.InvalidKMSKey.InvalidState: The KMS key provided is in an incorrect state";

/// A launch of one instance whose `device` is an 8 GiB `gp3` volume encrypted under `key_id` —
/// the mapping a client writes to put its volume under a key of its own.
fn encrypted_under(device: &str, key_id: &str) -> Vec<(String, String)> {
    mapping(
        device,
        &[
            ("Encrypted", "true"),
            ("KmsKeyId", key_id),
            ("VolumeSize", "8"),
            ("VolumeType", "gp3"),
            ("DeleteOnTermination", "true"),
        ],
    )
}

/// What `DescribeInstances` reports about `instance_id` right now: the `instanceState` name and
/// the `stateReason`, as `(code, message)`.
///
/// Read through the document, so a member of the instance is never taken from one of the sets
/// nested inside it.
async fn reported(
    router: &::smithy_server_runtime::MultiServiceRouter,
    region: &str,
    case: &str,
    instance_id: &str,
) -> (String, Option<(String, String)>) {
    let body = ec2_ok(
        router,
        region,
        case,
        "DescribeInstances",
        &indexed("InstanceId", &[instance_id]),
    )
    .await;
    let parsed = document(case, &body);
    let instance = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "instanceState").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: {instance_id} must be reported: {body}"));
    let state = child(instance, "instanceState")
        .and_then(|state| child_text(state, "name"))
        .unwrap_or_else(|| panic!("case {case:?}: {instance_id} must report a state: {body}"));
    let reason = child(instance, "stateReason").map(|reason| {
        (
            child_text(reason, "code").unwrap_or_default(),
            child_text(reason, "message").unwrap_or_default(),
        )
    });
    (state, reason)
}

/// What became of `instance_id` once the clock-owed moves of its launch fell due: the state it
/// settled in and the `stateReason` it reports there.
///
/// Looked for until the deadline passes rather than waited out, so the answer is the one the
/// clock settled on however fast the host runs.
async fn settled(
    router: &::smithy_server_runtime::MultiServiceRouter,
    region: &str,
    case: &str,
    instance_id: &str,
) -> (String, Option<(String, String)>) {
    let deadline = ::std::time::Instant::now() + POLL_DEADLINE;
    loop {
        let (state, reason) = reported(router, region, case, instance_id).await;
        if state == RUNNING || state == TERMINATED {
            return (state, reason);
        }
        assert!(
            ::std::time::Instant::now() < deadline,
            "case {case:?}: {instance_id} must settle, last seen {state:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// How a row's key is made unusable, through KMS's own API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unusable {
    /// `DisableKey`: the key is there and KMS will not use it.
    Disabled,
    /// `ScheduleKeyDeletion`: the key is on its way out and KMS will not use it either.
    PendingDeletion,
}

/// Which DEVICE of the launch names the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Device {
    /// The instance's root device: the volume it boots from.
    Root,
    /// A data device beside an unencrypted root.
    Data(&'static str),
}

/// One row: the case, the Region the launch is made in, how its key was made unusable, and
/// which device of the launch names it.
type Row = (&'static str, &'static str, Unusable, Device);

/// THE RULE, over every row: the blocked launch settles `terminated` with the key-state
/// reason and announces `pending`, `shutting-down` and `terminated` and no `running`; the
/// control launch beside it reaches `running` and announces `pending` and `running` only; and
/// every envelope either of them is announced in carries this account, the Region of the
/// launch and that instance's ARN alone.
#[tokio::test]
async fn a_launch_under_an_unusable_key_is_settled_and_announced_as_terminated() {
    let rows: Vec<Row> = vec![
        (
            "a disabled key on the root device",
            "us-east-1",
            Unusable::Disabled,
            Device::Root,
        ),
        (
            "a key scheduled for deletion on the root device, in another Region",
            "eu-west-1",
            Unusable::PendingDeletion,
            Device::Root,
        ),
        (
            "a disabled key on a data device beside an unencrypted root",
            "us-west-2",
            Unusable::Disabled,
            Device::Data("/dev/sdf"),
        ),
    ];

    for (case, region, unusable, device) in rows {
        let router = emulator();
        let url = watched_queue(&router, region, case, "launch-key-moves").await;
        let mut watcher = Watcher::new(url);

        // Both keys are minted by KMS itself; the blocked one is then moved into the state its
        // row is about through KMS's own API, never by reaching into a store.
        let serving = key(&router, region, case).await;
        let blocked = key(&router, region, case).await;
        match unusable {
            Unusable::Disabled => {
                kms_ok(
                    &router,
                    region,
                    case,
                    "DisableKey",
                    json!({ "KeyId": blocked.clone() }),
                )
                .await;
            }
            Unusable::PendingDeletion => {
                kms_ok(
                    &router,
                    region,
                    case,
                    "ScheduleKeyDeletion",
                    json!({ "KeyId": blocked.clone(), "PendingWindowInDays": 7 }),
                )
                .await;
            }
        }

        let named_device = match device {
            Device::Root => root_device(&router, region, case).await,
            Device::Data(name) => name.to_string(),
        };

        // The launch the rule is about, and the identical launch under a key that WILL serve
        // it: the control, which tells the refusal apart from an emulator that never settles
        // or never announces anything.
        let refused = launch(
            &router,
            region,
            case,
            &encrypted_under(&named_device, &blocked),
        )
        .await;
        let served = launch(
            &router,
            region,
            case,
            &encrypted_under(&named_device, &serving),
        )
        .await;

        let (refused_state, refused_reason) = settled(&router, region, case, &refused).await;
        assert_eq!(
            refused_state, TERMINATED,
            "case {case:?}: {refused} must settle {TERMINATED}, got {refused_state:?} with \
             reason {refused_reason:?}"
        );
        assert_eq!(
            refused_reason,
            Some((
                INVALID_KMS_KEY_STATE_CODE.to_string(),
                INVALID_KMS_KEY_STATE_MESSAGE.to_string()
            )),
            "case {case:?}: {refused} must carry the key-state reason, got {refused_reason:?}"
        );

        let (served_state, served_reason) = settled(&router, region, case, &served).await;
        assert_eq!(
            served_state, RUNNING,
            "case {case:?}: {served} must reach {RUNNING}, got {served_state:?} with reason \
             {served_reason:?}"
        );

        // The moves each instance made, as a SET — "deliveries are unordered", so what a
        // client can rely on is WHICH moves arrived. Every event of both instances is in hand
        // before either set is judged, so a move announced that should not have been is a
        // failure rather than an event nobody looked for.
        watcher
            .until_delivered(&router, region, case, &refused, 3)
            .await;
        watcher
            .until_delivered(&router, region, case, &served, 2)
            .await;
        // One more look once both instances have settled and every move of either has fallen
        // due: this is what pins the NEGATIVE half of the rule — the instance that never ran
        // is never announced `running`, and the one that came up is never announced as going
        // away. The delivered set is the authoritative evidence for that, a polled sequence of
        // `DescribeInstances` answers being a sample of the instance's history rather than all
        // of it.
        watcher.drain(&router, region, case).await;

        let mut refused_announced =
            envelope_states(case, region, &refused, watcher.events_of(&refused));
        refused_announced.sort();
        assert_eq!(
            refused_announced,
            vec![PENDING, SHUTTING_DOWN, TERMINATED],
            "case {case:?}: {refused} must announce its launch and its shutdown and nothing \
             else, got {refused_announced:?}"
        );

        let mut served_announced =
            envelope_states(case, region, &served, watcher.events_of(&served));
        served_announced.sort();
        assert_eq!(
            served_announced,
            vec![PENDING, RUNNING],
            "case {case:?}: {served} must announce coming up and nothing else, got \
             {served_announced:?}"
        );
    }
}
