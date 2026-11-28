// SPDX-License-Identifier: CC0-1.0

//! What an instance's METADATA SERVICE publishes to its guest about the SSH public keys
//! PUSHED at that instance — driven through the operation that owns the instance (`ec2Query`,
//! the crate's shared [`super::ec2_query`] harness), the store seam a push writes through, and
//! the one seam a program of that guest runs through
//! ([`ec2::state::ComAmazonawsEc2Amazonec2State::run_in_instance_guest`]), which is what the
//! agent inside a guest delivers a script to.
//!
//! RULE: a key pushed at an instance is published to that instance's guest by its own metadata
//! service, under the OS user the push named, as the key material the push carried — and only
//! while that key is within its published lifetime. So a program inside the guest reads the
//! keys of one user at that user's own path, the users that have one from the category above
//! it, and nothing at all for a user whose keys have run out or that was never pushed one.
//!
//! The rows differ along what the rule generalises over: which OS user a key was pushed for,
//! the key material (two algorithms, bodies of different lengths), how many pushes one user
//! has had, and whether a push is still within its lifetime.

use std::time::{Duration, SystemTime};

use ec2::state::{ComAmazonawsEc2Amazonec2State as Ec2State, ImageSpec, MAX_MANAGED_SSH_KEYS};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element};

/// The Region every call here is signed for; it only selects the ec2Query envelope.
const REGION: &str = "us-west-2";

/// How long the wait for the guest to come up may go on for before the test gives up: far
/// above the span the condition needs on any host, so a slow host does not fail a claim about
/// the guest.
const GENEROUS_DEADLINE: Duration = Duration::from_secs(60);

/// How often that wait looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The link-local address the metadata service of a guest answers at, and the category the
/// keys pushed at the instance are published under.
const METADATA_ADDRESS: &str = "http://169.254.169.254";
const ACTIVE_KEYS_CATEGORY: &str = "/latest/meta-data/managed-ssh-keys/active-keys";

/// The span the service that models the push keeps a pushed key usable for ("the key remains
/// for 60 seconds", EC2 Instance Connect's `SendSSHPublicKey`), which that service supplies
/// with every push — stated here so a row can place a push either side of it.
const LIFETIME: Duration = Duration::from_secs(60);

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// One emulator over its own engine, with one AMI of the calling account seeded the way a
/// register operation would store it — answered beside the engine and the image id.
fn emulator() -> (
    MultiServiceRouter,
    std::sync::Arc<engine::InMemoryEngine>,
    String,
) {
    let (router, engine) = super::ec2_query::emulator();
    let image_id = {
        let store = engine.state::<Ec2State>();
        let mut guard = store.lock();
        guard.insert_image(ImageSpec {
            name: "al2023-ami-2023.6.20241111.0-kernel-6.1-x86_64".to_string(),
            ..ImageSpec::default()
        })
    };
    (router, engine, image_id)
}

/// Launch one instance and answer its id.
async fn launch(router: &MultiServiceRouter, case: &str, image_id: &str) -> String {
    let (status, body) = call(
        router,
        REGION,
        "RunInstances",
        &[
            p("ImageId", image_id),
            p("InstanceType", "t3.micro"),
            p("MinCount", "1"),
            p("MaxCount", "1"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: RunInstances must succeed, got {status}: {body}"
    );
    element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances must report an instance: {body}"))
}

/// Wait until the guest's own program can run at all — the instance is `running` and its
/// operating system has come up — looking again until it does or [`GENEROUS_DEADLINE`] passes.
async fn until_the_guest_is_up(engine: &engine::InMemoryEngine, case: &str, instance_id: &str) {
    let deadline = std::time::Instant::now() + GENEROUS_DEADLINE;
    loop {
        let up = {
            let state = ec2::state::service_state(engine).expect("the EC2 store");
            let mut store = state.lock();
            store.materialize_due_transitions();
            store.instance_guest_is_up(instance_id)
        };
        if up {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the guest of {instance_id} never came up"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Run `script` in that instance's guest and answer the lines it wrote, requiring that it ran
/// at all.
fn in_guest(
    engine: &engine::InMemoryEngine,
    case: &str,
    instance_id: &str,
    script: &str,
) -> Vec<String> {
    let state = ec2::state::service_state(engine).expect("the EC2 store");
    let mut store = state.lock();
    let run = store
        .run_in_instance_guest(instance_id, &[script.to_string()])
        .unwrap_or_else(|| panic!("case {case:?}: the guest of {instance_id} must run a program"));
    assert_eq!(
        run.status, 0,
        "case {case:?}: expected the program to succeed, got status {status} with errors \
         {errors:?}",
        status = run.status,
        errors = run.errors
    );
    run.output
}

/// Put one key on the machine, for `os_user`, as pushed `ago` before now — which is the seam
/// EC2 Instance Connect's push writes through.
fn push(
    engine: &engine::InMemoryEngine,
    case: &str,
    instance_id: &str,
    os_user: &str,
    public_key: &str,
    ago: Duration,
) {
    let state = ec2::state::service_state(engine).expect("the EC2 store");
    let mut store = state.lock();
    let pushed_at = SystemTime::now() - ago;
    let landed = store.push_managed_ssh_key(
        instance_id,
        os_user,
        public_key,
        pushed_at,
        pushed_at + LIFETIME,
    );
    assert!(
        landed,
        "case {case:?}: the push must land on the machine {instance_id} names"
    );
}

/// Key material of the form an `authorized_keys` line carries — the algorithm name and a
/// base64 body — carrying `tag` so the key one push supplied tells itself from every other.
fn ssh_key(algorithm: &str, tag: &str, body_length: usize) -> String {
    let filler = "A".repeat(body_length.saturating_sub(tag.len()));
    format!("{algorithm} {filler}{tag}")
}

/// The published keys of `os_user`, as a program inside the guest reads them: one line per
/// key, in the order the category answers with.
fn published_keys(
    engine: &engine::InMemoryEngine,
    case: &str,
    instance_id: &str,
    os_user: &str,
) -> Vec<String> {
    in_guest(
        engine,
        case,
        instance_id,
        &format!("curl -s {METADATA_ADDRESS}{ACTIVE_KEYS_CATEGORY}/{os_user}"),
    )
}

/// One row: the OS user whose published keys are read, and the key material the machine owes
/// that user.
struct Row {
    case: &'static str,
    os_user: &'static str,
    published: Vec<String>,
}

#[tokio::test]
async fn a_guest_reads_the_keys_pushed_at_its_instance_from_its_own_metadata_service() {
    let case = "a machine with keys pushed at it";
    let (router, engine, image_id) = emulator();
    let instance_id = launch(&router, case, &image_id).await;
    until_the_guest_is_up(&engine, case, &instance_id).await;

    // Nothing has been pushed yet: the category is not there, so a read of any user's keys
    // writes nothing at all.
    let before = published_keys(&engine, "before any push", &instance_id, "ec2-user");
    assert!(
        before.is_empty(),
        "before any push: a machine nothing was pushed at publishes no key, got {before:?}"
    );

    // The pushes: two algorithms, bodies of different lengths, three users — one of them
    // pushed twice, and one whose push is already past its lifetime.
    let first = ssh_key("ssh-ed25519", "EDFIRST", 68);
    let replaced = ssh_key("ssh-ed25519", "EDSECOND", 68);
    let other = ssh_key("ssh-rsa", "RSAKEY", 372);
    let stale = ssh_key("ssh-ed25519", "STALE", 68);
    push(&engine, case, &instance_id, "ec2-user", &first, Duration::ZERO);
    push(
        &engine,
        case,
        &instance_id,
        "ec2-user",
        &replaced,
        Duration::ZERO,
    );
    push(&engine, case, &instance_id, "appuser", &other, Duration::ZERO);
    push(
        &engine,
        case,
        &instance_id,
        "staleuser",
        &stale,
        LIFETIME + Duration::from_secs(1),
    );

    let rows = [
        Row {
            case: "the user pushed twice has the key of its later push",
            os_user: "ec2-user",
            published: vec![replaced.clone()],
        },
        Row {
            case: "another user has its own key, whatever its algorithm and length",
            os_user: "appuser",
            published: vec![other.clone()],
        },
        Row {
            case: "a user whose push is past its lifetime has none",
            os_user: "staleuser",
            published: Vec::new(),
        },
        Row {
            case: "a user nothing was pushed for has none",
            os_user: "nobody",
            published: Vec::new(),
        },
    ];
    for row in &rows {
        let read = published_keys(&engine, row.case, &instance_id, row.os_user);
        assert_eq!(
            read, row.published,
            "case {case:?}: expected {os_user} to publish {expected:?}, got {read:?}",
            case = row.case,
            os_user = row.os_user,
            expected = row.published
        );
    }

    // The category above them names the users that have a key, and nothing else — a directory
    // listing, so each entry names a path under it.
    let listed = in_guest(
        &engine,
        "the listing of the users",
        &instance_id,
        &format!("curl -s {METADATA_ADDRESS}{ACTIVE_KEYS_CATEGORY}/"),
    );
    assert_eq!(
        listed,
        vec!["ec2-user/".to_string(), "appuser/".to_string()],
        "the listing must name the users that have an active key, got {listed:?}"
    );
}

/// The machine's ceiling: a machine pushed more keys than it keys holds the most recent ones,
/// so what its guest reads is bounded whatever a client pushes at it — the oldest push, which
/// has the least of its lifetime left, is the one that goes.
#[tokio::test]
async fn a_machine_keeps_only_its_most_recent_pushes() {
    let case = "pushes past the machine's ceiling";
    let (router, engine, image_id) = emulator();
    let instance_id = launch(&router, case, &image_id).await;
    until_the_guest_is_up(&engine, case, &instance_id).await;

    // Two more users than the machine keeps, each with a key of its own.
    let users: Vec<String> = (0..MAX_MANAGED_SSH_KEYS + 2)
        .map(|index| format!("user{index}"))
        .collect();
    for (index, os_user) in users.iter().enumerate() {
        let key = ssh_key("ssh-ed25519", &format!("KEY{index}"), 68);
        push(&engine, case, &instance_id, os_user, &key, Duration::ZERO);
    }

    let listed = in_guest(
        &engine,
        case,
        &instance_id,
        &format!("curl -s {METADATA_ADDRESS}{ACTIVE_KEYS_CATEGORY}/"),
    );
    let expected: Vec<String> = users
        .iter()
        .skip(2)
        .map(|os_user| format!("{os_user}/"))
        .collect();
    assert_eq!(
        listed, expected,
        "case {case:?}: expected the {MAX_MANAGED_SSH_KEYS} most recent pushes, got {listed:?}"
    );
    for (case, os_user, published) in [
        ("the oldest push, which the ceiling dropped", &users[0], false),
        ("the most recent push", users.last().expect("a user"), true),
    ] {
        let read = published_keys(&engine, case, &instance_id, os_user);
        assert_eq!(
            !read.is_empty(),
            published,
            "case {case:?}: expected {os_user} to publish a key: {published}, got {read:?}"
        );
    }
}
