// SPDX-License-Identifier: CC0-1.0

//! How `DescribeInstances` PROJECTS the instances of a launch: the reservation envelope around
//! them, and the state each of them reports — including a launch Amazon EC2 took back because
//! the KMS key its volumes were to be encrypted under would not produce their data key.
//!
//! RULE (1): a reservation is "a launch request for one or more instances"
//! (`com.amazonaws.ec2#Reservation`), so every instance Amazon EC2 reports is reported inside
//! the ONE reservation its own launch minted — one `reservationSet/item` per launch, carrying
//! that launch's own `reservationId`, the account that owns it as `ownerId`, and in its
//! `instancesSet` exactly the instances of that launch the request selected and no others. A
//! launch whose instances Amazon EC2 takes back is no exception: the instances it minted stay
//! in that reservation and are still reported there.
//!
//! RULE (2): an instance's `instanceState` carries BOTH halves of the state it is in — the
//! `name` and the `code` the model publishes for that name ("the valid values for
//! instance-state-code ... 0 : pending, 16 : running, 32 : shutting-down, 48 : terminated,
//! 64 : stopping, 80 : stopped", `smithy_query(query="doc",shape="InstanceState",member="Code")`)
//! — so a client reading either half reads the same state. An instance Amazon EC2 took back
//! during its launch therefore settles reported as `terminated` with code `48`, and a state
//! outside that catalog is reported by nothing.
//!
//! The rows span what rule (1) generalises over: HOW MANY instances one launch mints (one, two
//! and three), WHETHER the launch is taken back, WHY it is taken back (a disabled key, a key
//! scheduled for deletion, a reference naming no key of the account), WHERE the key reference
//! comes from (the request's own `BlockDeviceMappings` and a launch template's), HOW MANY
//! launches one read covers, and how far the read NARROWS (every instance of a launch, and one
//! of them). Rule (2) is spanned by the catalog above, asserted on every reading a case makes
//! — the transient states a poll happens to see included — and driven over a whole instance
//! lifecycle, so the states no cancelled launch passes through (`stopping`, `stopped`) are
//! covered too. So no row is the specification.
//!
//! The harness is [`super::launch_volume_encryption_key`]'s: Amazon EC2 and AWS KMS on ONE
//! engine, each driven over its own wire, every key minted and moved through KMS's own API,
//! and every answer read back off the `ec2Query` XML. The expected codes, state names and
//! account are written out or read from the engine here rather than imported from the service
//! crate, so a wrong constant in the implementation cannot make this suite pass.

use std::collections::BTreeSet;
use std::time::Instant;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, indexed};
use super::launch_volume_encryption_key::{
    emulator, key, kms_ok, request_mapping, template, template_mapping, Params, OTHER_DEVICE,
    PENDING, POLL_DEADLINE, POLL_INTERVAL, REGION, RUNNING, SHUTTING_DOWN, TERMINATED,
};
use super::wire::{child, child_text, document, set_items};

/// An AMI id of the right FORM that this account holds no image for: the launch is served, and
/// which image it names is nothing either rule turns on.
const AMI: &str = "ami-0fedcba987654321f";

/// A key reference of the right form that names no key of the account: the volume has no key
/// to be encrypted under, so the launch is taken back exactly as one naming an unusable key is.
const ABSENT_KEY: &str = "11111111-2222-3333-4444-555555555555";

/// The `InstanceStateName` an instance a caller stopped settles in — a state no cancelled
/// launch passes through, which is why the lifecycle case covers it.
const STOPPED: &str = "stopped";

/// Every `(name, code)` pair `InstanceState$Code` publishes, in the order it lists them. The
/// ONE catalog this suite judges an `instanceState` against, so a state whose two halves
/// disagree — and a state outside the six the model names — fails whichever case reports it.
const PUBLISHED_STATE_CODES: &[(&str, &str)] = &[
    ("pending", "0"),
    ("running", "16"),
    ("shutting-down", "32"),
    ("terminated", "48"),
    ("stopping", "64"),
    ("stopped", "80"),
];

/// The code published for `state`, or a panic naming the case: a state the catalog does not
/// carry is not one Amazon EC2 reports.
fn published_code(case: &str, state: &str) -> &'static str {
    PUBLISHED_STATE_CODES
        .iter()
        .find(|(name, _)| *name == state)
        .map(|(_, code)| *code)
        .unwrap_or_else(|| {
            panic!("case {case:?}: {state:?} is no instance state the model publishes")
        })
}

/// What one instance element says about itself: its id and both halves of its state.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reported {
    instance_id: String,
    state: String,
    state_code: String,
}

/// One reservation element, with the instances it carries in the order it reported them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reservation {
    reservation_id: String,
    owner_id: String,
    instances: Vec<Reported>,
}

/// The reservation `node` is: read through the document, so a member of the reservation is
/// never confused with a member of the same name nested somewhere else.
fn reservation(case: &str, node: roxmltree::Node<'_, '_>) -> Reservation {
    Reservation {
        reservation_id: child_text(node, "reservationId").unwrap_or_else(|| {
            panic!("case {case:?}: the reservation reports no reservationId")
        }),
        owner_id: child_text(node, "ownerId")
            .unwrap_or_else(|| panic!("case {case:?}: the reservation reports no ownerId")),
        instances: set_items(node, "instancesSet")
            .into_iter()
            .map(|item| {
                let state = child(item, "instanceState");
                Reported {
                    instance_id: child_text(item, "instanceId").unwrap_or_default(),
                    state: state
                        .and_then(|state| child_text(state, "name"))
                        .unwrap_or_default(),
                    state_code: state
                        .and_then(|state| child_text(state, "code"))
                        .unwrap_or_default(),
                }
            })
            .collect(),
    }
}

/// Every `reservationSet/item` a `DescribeInstances` body carries, read through the SET rather
/// than by looking for reservation-shaped elements, so how many reservations the envelope holds
/// is what these assertions count.
fn described(case: &str, body: &str) -> Vec<Reservation> {
    let parsed = document(case, body);
    set_items(parsed.root_element(), "reservationSet")
        .into_iter()
        .map(|item| reservation(case, item))
        .collect()
}

/// The reservation a `RunInstances` body IS: the whole response is the one reservation the
/// launch minted.
fn answered(case: &str, body: &str) -> Reservation {
    let parsed = document(case, body);
    reservation(case, parsed.root_element())
}

/// One `RunInstances` of `count` instances, with `extra` beside the members every row carries.
async fn run(
    router: &MultiServiceRouter,
    count: usize,
    extra: &Params,
) -> (u16, String) {
    let mut params = vec![
        ("ImageId".to_string(), AMI.to_string()),
        ("MinCount".to_string(), count.to_string()),
        ("MaxCount".to_string(), count.to_string()),
    ];
    params.extend_from_slice(extra);
    call(router, REGION, "RunInstances", &params).await
}

/// One `DescribeInstances` narrowed to `ids`, as the reservations it reported.
async fn describe_ids(router: &MultiServiceRouter, case: &str, ids: &[&str]) -> Vec<Reservation> {
    let (status, body) = call(
        router,
        REGION,
        "DescribeInstances",
        &indexed("InstanceId", ids),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeInstances must answer 200, got {status} with {body}"
    );
    // RULE (2) on every reading, transient states included: whatever state an instance is in
    // when it is read, the two halves of `instanceState` say the same thing.
    let reported = described(case, &body);
    for instance in reported.iter().flat_map(|held| held.instances.iter()) {
        assert_eq!(
            instance.state_code,
            published_code(case, &instance.state),
            "case {case:?}: {} reports state {:?} with code {:?}, which is not the code \
             published for it: {body}",
            instance.instance_id,
            instance.state,
            instance.state_code
        );
    }
    reported
}

/// The reservations `ids` are reported in once none of them is in a state it does not stay in.
///
/// Looked for again until the clock has made every move it owed, or until [`POLL_DEADLINE`]
/// passes, so the answer is the one the clock settled on however fast the host runs.
async fn settled(router: &MultiServiceRouter, case: &str, ids: &[&str]) -> Vec<Reservation> {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let reported = describe_ids(router, case, ids).await;
        let instances: Vec<&Reported> = reported
            .iter()
            .flat_map(|held| held.instances.iter())
            .collect();
        if instances.len() == ids.len()
            && instances
                .iter()
                .all(|instance| instance.state != PENDING && instance.state != SHUTTING_DOWN)
        {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: every instance of {ids:?} must settle, last answer {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The ids of every instance a reservation carries, as a set: which instances are in it is the
/// claim, not the order they were reported in.
fn instance_ids(held: &Reservation) -> BTreeSet<String> {
    held.instances
        .iter()
        .map(|instance| instance.instance_id.clone())
        .collect()
}

/// A disabled key, a key scheduled for deletion and a key that serves, each minted by KMS
/// itself and moved into the state it is wanted in through KMS's own API.
async fn keys(router: &MultiServiceRouter) -> (String, String, String) {
    let disabled = key(router, "a disabled key").await;
    kms_ok(
        router,
        "a disabled key",
        "DisableKey",
        json!({ "KeyId": disabled.clone() }),
    )
    .await;
    let pending_deletion = key(router, "a key pending deletion").await;
    kms_ok(
        router,
        "a key pending deletion",
        "ScheduleKeyDeletion",
        json!({ "KeyId": pending_deletion.clone(), "PendingWindowInDays": 7 }),
    )
    .await;
    let usable = key(router, "a key that serves").await;
    (disabled, pending_deletion, usable)
}

/// RULES (1) and (2) over the launches one reservation is: how many instances it minted,
/// whether Amazon EC2 took them back, and what the read narrows to.
#[tokio::test]
async fn a_launch_is_reported_as_one_reservation_of_its_own_instances() {
    let router = emulator();
    let account = engine::emulator_account_id().to_string();
    let (disabled, pending_deletion, usable) = keys(&router).await;

    // (case, how many instances the launch mints, the fields it carries, the state it settles in)
    let mut rows: Vec<(String, usize, Params, &str)> = vec![
        (
            "one instance, naming no customer managed key".to_string(),
            1,
            Vec::new(),
            RUNNING,
        ),
        (
            "three instances, naming no customer managed key".to_string(),
            3,
            Vec::new(),
            RUNNING,
        ),
        (
            "two instances whose extra volume names a key that serves".to_string(),
            2,
            request_mapping(
                OTHER_DEVICE,
                &[("Encrypted", "true"), ("KmsKeyId", &usable)],
            ),
            RUNNING,
        ),
        (
            "one instance whose extra volume names a disabled key".to_string(),
            1,
            request_mapping(
                OTHER_DEVICE,
                &[("Encrypted", "true"), ("KmsKeyId", &disabled)],
            ),
            TERMINATED,
        ),
        (
            "three instances whose extra volume names a disabled key".to_string(),
            3,
            request_mapping(
                OTHER_DEVICE,
                &[("Encrypted", "true"), ("KmsKeyId", &disabled)],
            ),
            TERMINATED,
        ),
        (
            "two instances under a key scheduled for deletion".to_string(),
            2,
            request_mapping(
                OTHER_DEVICE,
                &[("Encrypted", "true"), ("KmsKeyId", &pending_deletion)],
            ),
            TERMINATED,
        ),
        (
            "one instance under a reference no key of the account carries".to_string(),
            1,
            request_mapping(
                OTHER_DEVICE,
                &[("Encrypted", "true"), ("KmsKeyId", ABSENT_KEY)],
            ),
            TERMINATED,
        ),
    ];
    // The same two outcomes reached through a launch TEMPLATE, which is the launch form a
    // workload that scales uses: where the key reference comes from is nothing the rules turn
    // on, and a template-driven launch is one reservation like any other.
    for (index, (case, key_id, expected)) in [
        ("a launch template naming a disabled key", &disabled, TERMINATED),
        ("a launch template naming a key that serves", &usable, RUNNING),
    ]
    .into_iter()
    .enumerate()
    {
        let named = template(
            &router,
            case,
            &format!("reservation-projection-{index}"),
            &template_mapping(OTHER_DEVICE, &[("Encrypted", "true"), ("KmsKeyId", key_id)]),
        )
        .await;
        rows.push((case.to_string(), 2, vec![named], expected));
    }

    // Every row is LAUNCHED first and read afterwards, so the moves the clock owes each of them
    // are owed at once rather than one row's span after another's.
    let mut launched: Vec<(String, String, Vec<String>, &str)> = Vec::new();
    for (case, count, params, expected) in &rows {
        let (status, body) = run(&router, *count, params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the launch is served whatever the key's state, got {status} \
             with {body}"
        );
        let minted = answered(case, &body);
        assert_eq!(
            minted.owner_id, account,
            "case {case:?}: the reservation is owned by the account, got {minted:?}"
        );
        assert_eq!(
            minted.instances.len(),
            *count,
            "case {case:?}: the launch answers ONE reservation carrying its {count} \
             instances, got {minted:?}"
        );
        for instance in &minted.instances {
            // The span the clock owes an instance is never zero, so the launch's own answer is
            // the transient state — with the code published for it beside the name.
            assert_eq!(
                (instance.state.as_str(), instance.state_code.as_str()),
                (PENDING, published_code(case, PENDING)),
                "case {case:?}: a fresh instance is {PENDING} with code {}, got {instance:?}",
                published_code(case, PENDING)
            );
        }
        launched.push((
            case.clone(),
            minted.reservation_id.clone(),
            minted
                .instances
                .iter()
                .map(|instance| instance.instance_id.clone())
                .collect(),
            *expected,
        ));
    }

    for (case, reservation_id, ids, expected) in &launched {
        let borrowed: Vec<&str> = ids.iter().map(String::as_str).collect();
        let reported = settled(&router, case, &borrowed).await;
        assert_eq!(
            reported.len(),
            1,
            "case {case:?}: the instances of ONE launch are reported in one reservation, got \
             {reported:?}"
        );
        let held = &reported[0];
        assert_eq!(
            (held.reservation_id.as_str(), held.owner_id.as_str()),
            (reservation_id.as_str(), account.as_str()),
            "case {case:?}: expected the reservation the launch minted, owned by the account, \
             got {held:?}"
        );
        assert_eq!(
            instance_ids(held),
            ids.iter().cloned().collect::<BTreeSet<String>>(),
            "case {case:?}: the reservation carries exactly the instances of its launch, got \
             {held:?}"
        );
        for instance in &held.instances {
            assert_eq!(
                (instance.state.as_str(), instance.state_code.as_str()),
                (*expected, published_code(case, expected)),
                "case {case:?}: expected {expected} with code {}, got {instance:?}",
                published_code(case, expected)
            );
        }

        // NARROWED to one instance of that launch: still that same reservation, now carrying
        // only the instance the request asked for.
        let narrowed = describe_ids(&router, case, &borrowed[..1]).await;
        assert_eq!(
            narrowed.len(),
            1,
            "case {case:?}: one instance is reported in one reservation, got {narrowed:?}"
        );
        assert_eq!(
            (
                narrowed[0].reservation_id.as_str(),
                instance_ids(&narrowed[0])
            ),
            (
                reservation_id.as_str(),
                [borrowed[0].to_string()].into_iter().collect()
            ),
            "case {case:?}: expected {} alone in the reservation its launch minted, got {:?}",
            borrowed[0],
            narrowed[0]
        );
    }

    // Each launch minted a reservation of its OWN: no two rows share one.
    let distinct: BTreeSet<&String> = launched
        .iter()
        .map(|(_, reservation_id, _, _)| reservation_id)
        .collect();
    assert_eq!(
        distinct.len(),
        launched.len(),
        "every launch mints its own reservation, got {distinct:?} for {} launches",
        launched.len()
    );
}

/// RULE (1) where ONE read covers several launches: the reservations stay apart, each carrying
/// its own launch's instances in their own state.
#[tokio::test]
async fn several_launches_are_reported_as_one_reservation_each() {
    let router = emulator();
    let case = "a cancelled launch and a served one, read together";
    let account = engine::emulator_account_id().to_string();
    let (disabled, _pending_deletion, usable) = keys(&router).await;

    // Both launches are made before either is read, so the clock owes their moves at once.
    let (status, body) = run(
        &router,
        1,
        &request_mapping(
            OTHER_DEVICE,
            &[("Encrypted", "true"), ("KmsKeyId", &disabled)],
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the cancelled launch is still served, got {status} with {body}"
    );
    let cancelled = answered(case, &body);
    let (status, body) = run(
        &router,
        2,
        &request_mapping(
            OTHER_DEVICE,
            &[("Encrypted", "true"), ("KmsKeyId", &usable)],
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the launch under a key that serves is served, got {status} with {body}"
    );
    let served = answered(case, &body);

    let every_id: Vec<String> = [&cancelled, &served]
        .into_iter()
        .flat_map(|held| held.instances.iter())
        .map(|instance| instance.instance_id.clone())
        .collect();
    let borrowed: Vec<&str> = every_id.iter().map(String::as_str).collect();
    let reported = settled(&router, case, &borrowed).await;
    assert_eq!(
        reported.len(),
        2,
        "case {case:?}: two launches are two reservations, got {reported:?}"
    );
    for (expected, state) in [(&cancelled, TERMINATED), (&served, RUNNING)] {
        let held = reported
            .iter()
            .find(|held| held.reservation_id == expected.reservation_id)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: no reservation {} in {reported:?}",
                    expected.reservation_id
                )
            });
        assert_eq!(
            held.owner_id, account,
            "case {case:?}: every reservation is owned by the account, got {held:?}"
        );
        assert_eq!(
            instance_ids(held),
            instance_ids(expected),
            "case {case:?}: the reservation carries exactly the instances its launch minted, \
             got {held:?}"
        );
        for instance in &held.instances {
            assert_eq!(
                (instance.state.as_str(), instance.state_code.as_str()),
                (state, published_code(case, state)),
                "case {case:?}: expected {state} with code {}, got {instance:?}",
                published_code(case, state)
            );
        }
    }

    // The account-wide read — no `InstanceIds` at all — reports the same two reservations and
    // invents no third.
    let (status, body) = call(&router, REGION, "DescribeInstances", &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeInstances must answer 200, got {status} with {body}"
    );
    let whole = described(case, &body);
    assert_eq!(
        whole
            .iter()
            .map(|held| held.reservation_id.clone())
            .collect::<BTreeSet<String>>(),
        [
            cancelled.reservation_id.clone(),
            served.reservation_id.clone()
        ]
        .into_iter()
        .collect::<BTreeSet<String>>(),
        "case {case:?}: the account holds exactly the two reservations its launches minted, \
         got {whole:?}"
    );
}

/// RULE (2) over the whole catalog: an instance driven through its lifecycle reports, at every
/// state it passes, the code published for that state — and the states a cancelled launch never
/// reaches are covered here.
#[tokio::test]
async fn every_state_an_instance_reports_carries_the_code_published_for_it() {
    let router = emulator();
    let case = "one instance driven through its lifecycle";

    let (status, body) = run(&router, 1, &Vec::new()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the launch must be served, got {status} with {body}"
    );
    let minted = answered(case, &body);
    let instance_id = minted
        .instances
        .first()
        .map(|instance| instance.instance_id.clone())
        .unwrap_or_else(|| panic!("case {case:?}: the launch must report its instance: {body}"));

    // The states this instance was SEEN in, so the catalog is judged on what it really passed
    // through rather than on what it was asked for.
    let mut seen: BTreeSet<String> = minted
        .instances
        .iter()
        .map(|instance| instance.state.clone())
        .collect();

    // (the call that moves it, the state it settles in afterwards): the launch itself is
    // already made, so the first step only waits for what it owes.
    for (action, target) in [
        (None, RUNNING),
        (Some("StopInstances"), STOPPED),
        (Some("StartInstances"), RUNNING),
        (Some("TerminateInstances"), TERMINATED),
    ] {
        if let Some(action) = action {
            let (status, body) = call(
                &router,
                REGION,
                action,
                &indexed("InstanceId", &[instance_id.as_str()]),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: {action} must answer 200, got {status} with {body}"
            );
        }
        // Looked for again until the state the step owes is the one reported, every reading
        // checked against the catalog by `describe_ids`.
        let deadline = Instant::now() + POLL_DEADLINE;
        loop {
            let reported = describe_ids(&router, case, &[instance_id.as_str()]).await;
            let instance = reported
                .iter()
                .flat_map(|held| held.instances.iter())
                .find(|instance| instance.instance_id == instance_id)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: {instance_id} must be reported, got {reported:?}")
                })
                .clone();
            seen.insert(instance.state.clone());
            if instance.state == target {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: {instance_id} must reach {target}, last answer {instance:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    // The four states the lifecycle MUST have gone through, each of which was checked against
    // its published code on every reading above.
    for state in [PENDING, RUNNING, STOPPED, TERMINATED] {
        assert!(
            seen.contains(state),
            "case {case:?}: the lifecycle must pass through {state}, saw {seen:?}"
        );
    }
}
