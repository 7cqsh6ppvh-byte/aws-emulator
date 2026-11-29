// SPDX-License-Identifier: CC0-1.0

//! HIBERNATING an instance and starting it again, driven over the wire the service speaks
//! (`ec2Query`: an `application/x-www-form-urlencoded` POST answered with XML, README.md /
//! OPERATIONS.md "Wire protocol").
//!
//! ONE RULE is under test: a stop asked to HIBERNATE saves the contents of the instance's
//! memory to its root volume and the start that follows reloads them, so the processes the
//! guest was running are the ones it is running again; a PLAIN stop discards that memory, so
//! the start that follows brings a fresh operating system up — a new boot of the guest, which
//! runs the units the machine has enabled and nothing a caller had started by hand (the Amazon
//! EC2 User Guide's "Hibernate your Amazon EC2 instance", which is what
//! `StopInstancesRequest$Hibernate` asks for). Either stop still reaches `stopped` and either
//! start still reaches `running`, over the service's own span, so what a client observes of the
//! two differs only in what the guest is running afterwards.
//!
//! The rows span what that generalises over — which KIND each stop of a sequence is, and how
//! many of them there are: one hibernating stop, one plain stop, a plain stop after a
//! hibernating resume (the image a stop wrote is reloaded by ONE start, not by every later
//! one) and a hibernating stop after a plain one (a stop that saved nothing leaves nothing for
//! a later stop to restore). So no single recorded stop is the specification.
//!
//! The process under test is a server the guest is LISTENING with, started by hand in a running
//! guest and never enabled: what a boot brings up again is what the machine has enabled
//! (`crate::state::guest_services`), so such a server is exactly the part of the machine that
//! lives in memory. The document it serves is on the guest's STORAGE and survives either stop,
//! which is what makes the listening server the one difference between them.
//!
//! Every wait here is for the CONDITION rather than for a span of the clock: a poll looks again
//! until the instance has moved or a deadline far past the service's own transition span has
//! passed, so a loaded host only waits longer.

use std::time::{Duration, Instant};

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use ec2::state::{ComAmazonawsEc2Amazonec2State as Ec2State, ImageSpec};

use super::ec2_query::{call, element};
use super::wire::{child, child_text, document, param, Param};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The instance type every row launches: hibernation is a published fact of the instance type,
/// and this one is a type it is offered on
/// (`DescribeInstanceTypes`' `hibernationSupported`).
const HIBERNATING_TYPE: &str = "t3.micro";

/// The size, in GiB, of the root volume the seeded image restores: hibernation needs a volume
/// large enough to hold the instance's memory BESIDE what it boots from, and this type has one
/// GiB of memory.
const ROOT_VOLUME_GIB: i32 = 8;

/// The port the server the guest starts listens on — the package's own, read back off the
/// guest rather than assumed anywhere but here.
const SERVER_PORT: i32 = 80;

/// The document the guest's own program writes and its server answers with, so a served body
/// can be told from anything else.
const MARKER: &str = "held-in-memory-4c1d";

/// The `StateReason` code EC2 records for a stop that hibernated the instance, and the one it
/// records for a plain shutdown — read from the service rather than written out here, so the
/// suite and the service cannot spell them two ways.
fn hibernate_reason() -> &'static str {
    ec2::state::INSTANCE_STATE_REASON_USER_INITIATED_HIBERNATE
}

fn shutdown_reason() -> &'static str {
    ec2::state::INSTANCE_STATE_REASON_USER_INITIATED_SHUTDOWN
}

/// How long a poll keeps looking before it gives up: far past the span the service moves an
/// instance over ([`ec2::state::TRANSITION_DELAY`]), so the deadline is generous on any host.
fn poll_deadline() -> Instant {
    Instant::now() + ec2::state::TRANSITION_DELAY * 240
}

/// How long the poll waits between two looks — a fraction of the service's own span, so a move
/// is seen soon after it falls due.
fn poll_interval() -> Duration {
    ec2::state::TRANSITION_DELAY / 20
}

/// One call that must be served, as its body.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One emulator over its own engine, with one AMI of the calling account seeded the way a
/// register operation would store it: its root device is an ENCRYPTED Amazon EBS volume large
/// enough to hold this instance type's memory, which is what a launch asking for hibernation
/// has to be made from.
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
            root_volume_encrypted: true,
            root_volume_size: ROOT_VOLUME_GIB,
            ..ImageSpec::default()
        })
    };
    (router, engine, image_id)
}

/// Launch one instance enabled for hibernation, answering its id.
async fn launch(router: &MultiServiceRouter, case: &str, image_id: &str) -> String {
    let body = ok(
        case,
        router,
        "RunInstances",
        &[
            param("ImageId", image_id),
            param("InstanceType", HIBERNATING_TYPE),
            param("MinCount", "1"),
            param("MaxCount", "1"),
            param("HibernationOptions.Configured", "true"),
        ],
    )
    .await;
    element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: the launch must report its instance: {body}"))
}

/// What one instance reports about its state and the reason it is in it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct InstanceView {
    state: String,
    reason_code: Option<String>,
}

/// What `DescribeInstances` reports for one instance.
async fn described(case: &str, router: &MultiServiceRouter, instance_id: &str) -> InstanceView {
    let body = ok(
        case,
        router,
        "DescribeInstances",
        &[param("InstanceId.1", instance_id)],
    )
    .await;
    let parsed = document(case, &body);
    let instance = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "instanceId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: {instance_id} must be reported: {body}"));
    InstanceView {
        state: child(instance, "instanceState")
            .and_then(|state| child_text(state, "name"))
            .unwrap_or_default(),
        reason_code: child(instance, "stateReason")
            .and_then(|reason| child_text(reason, "code")),
    }
}

/// Look again until `instance_id` reports `wanted`, or a generous deadline passes.
///
/// `DescribeInstances` is the look, so every move the clock owes the instance is materialised
/// exactly as it is for any other caller — including the guest boot a start owes, which the
/// same sweep applies.
async fn until_state(
    case: &str,
    router: &MultiServiceRouter,
    instance_id: &str,
    wanted: &str,
) -> InstanceView {
    let deadline = poll_deadline();
    loop {
        let view = described(case, router, instance_id).await;
        if view.state == wanted {
            return view;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {instance_id} must reach {wanted:?}, got {view:?}"
        );
        tokio::time::sleep(poll_interval()).await;
    }
}

/// What one machine is running, as a client of it observes it: how many boots its guest has
/// had, the ports it is listening on and what its server answers for the document it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GuestView {
    boots: usize,
    ports: Vec<i32>,
    served: Option<String>,
}

/// The machine `instance_id` is now, read off this service's own store: nothing of the EC2 API
/// reports what a guest is listening on, and the one way another service reaches such a server
/// is the seam read here.
fn guest(engine: &std::sync::Arc<engine::InMemoryEngine>, instance_id: &str) -> GuestView {
    let store = engine.state::<Ec2State>();
    let guard = store.lock();
    GuestView {
        boots: guard
            .instances
            .get(instance_id)
            .map_or(0, |instance| instance.boots.len()),
        ports: guard.instance_guest_server_ports(instance_id),
        served: guard
            .serve_instance_guest_http(instance_id, SERVER_PORT, "GET", "/index.html")
            .map(|answered| {
                String::from_utf8_lossy(&answered.body)
                    .trim_end()
                    .to_string()
            }),
    }
}

/// Look at the instance through the API until its guest has BOOTED, which is the write that
/// makes a machine one a program can be run in.
async fn until_booted(
    case: &str,
    router: &MultiServiceRouter,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    instance_id: &str,
) -> GuestView {
    let deadline = poll_deadline();
    loop {
        let view = described(case, router, instance_id).await;
        let guest = guest(engine, instance_id);
        if guest.boots > 0 {
            return guest;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the guest of {instance_id} must come up, got {view:?} and {guest:?}"
        );
        tokio::time::sleep(poll_interval()).await;
    }
}

/// Start a server in the RUNNING guest of `instance_id` by hand — installed and started, never
/// ENABLED, so it is the part of the machine that lives in memory — and write the document it
/// serves onto the guest's own storage.
fn start_server_by_hand(
    case: &str,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    instance_id: &str,
) {
    let run = {
        let store = engine.state::<Ec2State>();
        let mut guard = store.lock();
        guard.run_in_instance_guest(
            instance_id,
            &[
                "yum install -y nginx".to_string(),
                "systemctl start nginx".to_string(),
                format!("echo \"{MARKER}\" > /usr/share/nginx/html/index.html"),
            ],
        )
    };
    let run = run.unwrap_or_else(|| {
        panic!("case {case:?}: the running guest of {instance_id} must perform the commands")
    });
    assert_eq!(
        run.status, 0,
        "case {case:?}: the commands must run to success, got {} and {:?}",
        run.status, run.output
    );
}

/// One stop of a row's sequence, and the start that follows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// `StopInstances` with `Hibernate=true`.
    Hibernating,
    /// `StopInstances` with no `Hibernate` at all, which is a plain shutdown.
    Plain,
}

impl Stop {
    /// The `Hibernate` parameter this stop carries, if any.
    fn params(self) -> Vec<Param> {
        match self {
            Self::Hibernating => vec![param("Hibernate", "true")],
            Self::Plain => Vec::new(),
        }
    }

    /// The `StateReason` code the stopped instance reports for it.
    fn reason_code(self) -> &'static str {
        match self {
            Self::Hibernating => hibernate_reason(),
            Self::Plain => shutdown_reason(),
        }
    }
}

/// Perform one stop/start cycle of `kind` over `instance_id`, answering the machine it is once
/// it is running again.
async fn cycled(
    case: &str,
    router: &MultiServiceRouter,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    instance_id: &str,
    kind: Stop,
) -> GuestView {
    let mut params = vec![param("InstanceId.1", instance_id)];
    params.extend(kind.params());
    ok(case, router, "StopInstances", &params).await;
    let stopped = until_state(case, router, instance_id, "stopped").await;
    // Which KIND of stop this was is a fact the instance reports: the reason EC2 records for a
    // hibernating stop is its own.
    assert_eq!(
        stopped.reason_code.as_deref(),
        Some(kind.reason_code()),
        "case {case:?}: a {kind:?} stop must record its own reason, got {stopped:?}"
    );
    ok(
        case,
        router,
        "StartInstances",
        &[param("InstanceId.1", instance_id)],
    )
    .await;
    // The sweep that first reports `running` is the one that applies every other move the
    // clock owed the instance at that instant — the guest boot a start that cannot resume owes
    // among them — so what the machine is then is what this start left it as.
    until_state(case, router, instance_id, "running").await;
    guest(engine, instance_id)
}

/// One row: the sequence of stop/start cycles, and whether the server the guest was running
/// before them is running after the last one.
struct Row {
    case: &'static str,
    cycles: &'static [Stop],
    /// How many boots the guest has had by the end: one per start that could not reload a
    /// memory image, beside the launch's own.
    boots: usize,
    /// Whether the server started by hand is still listening.
    running: bool,
}

/// RULE: the memory a hibernating stop saved is the memory the start that follows reloads, so a
/// process the guest was running is running still; a plain stop discards it, so the start that
/// follows boots the guest instead and only what the machine has on its storage is left.
#[tokio::test]
async fn a_hibernating_stop_saves_the_memory_the_next_start_reloads() {
    let rows: &[Row] = &[
        Row {
            case: "a hibernating stop",
            cycles: &[Stop::Hibernating],
            boots: 1,
            running: true,
        },
        Row {
            case: "a plain shutdown",
            cycles: &[Stop::Plain],
            boots: 2,
            running: false,
        },
        Row {
            case: "a plain shutdown after a hibernating resume",
            cycles: &[Stop::Hibernating, Stop::Plain],
            boots: 2,
            running: false,
        },
        Row {
            case: "a hibernating stop after a plain one",
            cycles: &[Stop::Plain, Stop::Hibernating],
            boots: 2,
            running: false,
        },
        Row {
            case: "two hibernating stops",
            cycles: &[Stop::Hibernating, Stop::Hibernating],
            boots: 1,
            running: true,
        },
    ];

    let (router, engine, image_id) = emulator();
    for row in rows {
        let case = row.case;
        let instance_id = launch(&router, case, &image_id).await;
        let launched = until_booted(case, &router, &engine, &instance_id).await;
        assert_eq!(
            (launched.boots, launched.ports.as_slice()),
            (1, [].as_slice()),
            "case {case:?}: a launched guest has had one boot and is listening on nothing, got \
             {launched:?}"
        );
        // The process under test: a server started by hand in the running guest, which is
        // therefore part of that machine's MEMORY and not of its storage.
        start_server_by_hand(case, &engine, &instance_id);
        let started = guest(&engine, &instance_id);
        assert_eq!(
            (started.ports.as_slice(), started.served.as_deref()),
            ([SERVER_PORT].as_slice(), Some(MARKER)),
            "case {case:?}: the server started by hand must be listening and serving its \
             document, got {started:?}"
        );

        let mut observed = started;
        for kind in row.cycles {
            observed = cycled(case, &router, &engine, &instance_id, *kind).await;
        }

        assert_eq!(
            observed.boots, row.boots,
            "case {case:?}: expected {} boot(s) of the guest after {:?}, got {observed:?}",
            row.boots, row.cycles
        );
        let expected_ports: &[i32] = if row.running { &[SERVER_PORT] } else { &[] };
        assert_eq!(
            observed.ports.as_slice(),
            expected_ports,
            "case {case:?}: expected the guest to be listening on {expected_ports:?} after \
             {:?}, got {observed:?}",
            row.cycles
        );
        assert_eq!(
            observed.served.as_deref(),
            row.running.then_some(MARKER),
            "case {case:?}: expected the server to answer {:?} after {:?}, got {observed:?}",
            row.running.then_some(MARKER),
            row.cycles
        );
        // The document itself is on the machine's STORAGE, so it is there whichever stop the
        // instance went through: what the two stops differ in is the process serving it.
        let held = {
            let store = engine.state::<Ec2State>();
            let guard = store.lock();
            guard
                .read_in_instance_guest(&instance_id, "/usr/share/nginx/html/index.html")
                .map(|contents| contents.trim_end().to_string())
        };
        assert_eq!(
            held.as_deref(),
            Some(MARKER),
            "case {case:?}: the document the guest wrote is on its storage, so every stop \
             leaves it there, got {held:?}"
        );
    }
}
