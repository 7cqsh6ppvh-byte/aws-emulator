// SPDX-License-Identifier: CC0-1.0

//! What a GUI (Amazon DCV) session operation answers when its `resourceName`
//! resolves to NO virtual computer of the account — a name the account holds as
//! some OTHER kind of resource, or a computer it held and has deleted — driven
//! over the wire through the same front door a client uses: `POST /` with
//! `X-Amz-Target: Lightsail_20161128.<Operation>` and an `awsJson1_1` body, so
//! the modelled-constraint walk, the handler and the awsJson error envelope are
//! all exercised rather than bypassed.
//!
//! The rule under test: a GUI-session call (`StartGUISession`,
//! `StopGUISession`, `CreateGUISessionAccessDetails`) whose `resourceName`
//! resolves to no virtual computer this account holds is refused with HTTP 400,
//! the modelled `InvalidInputException` in both the wire error and the body
//! `code`, and a message that is entirely fixed text — it names no resource, no
//! resource type and no identifier. The refusal is about the RESOLUTION, so it
//! is the same answer whatever the name once named, whatever lifecycle state
//! the computer was in when it stopped being one, and whether or not a session
//! was ever opened on it; and it is NOT the resource readers' envelope, which
//! keeps naming the resource type and the identifier for exactly the same
//! condition.
//!
//! The never-created and malformed rows, and the plain deleted name, are
//! `missing_resource_refusal_class.rs`'s (whose table, refusal assertion and
//! reader control this suite takes rather than copying); the rows here are the
//! two that table leaves out — a name the account holds as another KIND of
//! resource, and a Research computer deleted out from under a caller that was
//! already using the session it held, in each lifecycle phase the delete can
//! catch.
//!
//! Each case is a TABLE whose rows differ along what the rule generalises over:
//! the operation called, the kind of resource the name is held as, the
//! computer's blueprint platform, its bundle size, its Region, its IP address
//! type, and the phase the computer was deleted in.
//!
//! The HTTP harness is the one `instance_lifecycle.rs` already has; the
//! computer table and the Research fixtures are `gui_session_start.rs`'s.

use serde_json::{json, Value};

use crate::gui_session_start::{
    create_body, create_research_computer, logged_types_for, start_session, stored_session,
    wait_until_session_started, HOST, ROWS,
};
use crate::instance_lifecycle::{wait_for_state, Emulator};
use crate::missing_resource_refusal_class::{
    assert_fixed_text_refusal, assert_instance_reader_does_not_exist, GUI_SESSION_OPERATIONS,
};

/// The availability zone the other-kind resources of the first case are created
/// in.
const ZONE: &str = "us-east-1a";

/// How one row of the other-kind table builds a request body carrying its
/// identifier.
type Body = fn(&str) -> Value;

/// One kind of resource that is NOT a virtual computer: how it is created, and
/// how it is read back so the case can show the account really does hold the
/// name.
struct HeldKind {
    case: &'static str,
    name: &'static str,
    create: &'static str,
    create_body: Body,
    read: &'static str,
    read_body: Body,
}

fn disk_create_body(name: &str) -> Value {
    json!({"diskName": name, "availabilityZone": ZONE, "sizeInGb": 8})
}

fn by_disk_name(name: &str) -> Value {
    json!({"diskName": name})
}

fn by_key_pair_name(name: &str) -> Value {
    json!({"keyPairName": name})
}

fn by_static_ip_name(name: &str) -> Value {
    json!({"staticIpName": name})
}

/// The kinds the first case spans: a zone-scoped block storage disk, a key pair
/// and a reserved address — three different modelled `ResourceType`s, each
/// created and read by its own operations, and none of them a virtual computer.
const HELD_KINDS: &[HeldKind] = &[
    HeldKind {
        case: "the name is held as a block storage disk",
        name: "stale-gui-target-disk",
        create: "CreateDisk",
        create_body: disk_create_body,
        read: "GetDisk",
        read_body: by_disk_name,
    },
    HeldKind {
        case: "the name is held as a key pair",
        name: "Stale_GUI_Target_KeyPair_2",
        create: "CreateKeyPair",
        create_body: by_key_pair_name,
        read: "GetKeyPair",
        read_body: by_key_pair_name,
    },
    HeldKind {
        case: "the name is held as a reserved address",
        name: "stale-gui-target-static-ip-3",
        create: "AllocateStaticIp",
        create_body: by_static_ip_name,
        read: "GetStaticIp",
        read_body: by_static_ip_name,
    },
];

/// The lifecycle phase the delete catches the virtual computer in.
#[derive(Debug, Clone, Copy)]
enum Phase {
    /// Deleted while it is still coming up, before the clock owes it its
    /// running state — so nothing was ever opened on it.
    ComingUp,
    /// Deleted while it is serving and holds a live GUI session, which is the
    /// stale-target path a caller hits: the session it was using is gone with
    /// the computer.
    ServingWithLiveSession,
    /// Deleted after it was stopped, so the computer held no session at the
    /// moment of the delete either.
    Stopped,
}

impl Phase {
    fn case(self) -> &'static str {
        match self {
            Self::ComingUp => "deleted while still coming up",
            Self::ServingWithLiveSession => "deleted while serving a live session",
            Self::Stopped => "deleted after being stopped",
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            Self::ComingUp => "pending",
            Self::ServingWithLiveSession => "live",
            Self::Stopped => "stopped",
        }
    }
}

/// Every phase, so each row of the computer table is deleted out of each of
/// them.
const PHASES: &[Phase] = &[
    Phase::ComingUp,
    Phase::ServingWithLiveSession,
    Phase::Stopped,
];

// ---------------------------------------------------------------------------
// A name the account holds as another kind of resource
// ---------------------------------------------------------------------------

/// RULE: the refusal is about resolving the name to a VIRTUAL COMPUTER, so a
/// name the account holds as some other kind of resource earns exactly the
/// refusal a name it holds nothing under does — the GUI-session calls never
/// reach another kind of resource.
#[tokio::test]
async fn a_name_held_as_another_resource_kind_is_refused_as_invalid_input() {
    let emulator = Emulator::new();

    for kind in HELD_KINDS {
        emulator
            .ok(kind.create, (kind.create_body)(kind.name))
            .await;
        // The account really does hold the name — as something that is not a
        // virtual computer — so the refusals below are about the KIND and not
        // about an empty store.
        let before = emulator.ok(kind.read, (kind.read_body)(kind.name)).await;

        for operation in GUI_SESSION_OPERATIONS {
            let case = format!("{} — {operation} on {:?}", kind.case, kind.name);
            let (status, body) = emulator
                .call(operation, json!({"resourceName": kind.name}))
                .await;
            assert_fixed_text_refusal(&case, status, &body, kind.name);
        }

        // And the resource of that other kind is untouched by the refused
        // calls: a refusal writes nothing, so the reader reports exactly what it
        // did before them.
        let after = emulator.ok(kind.read, (kind.read_body)(kind.name)).await;
        assert_eq!(
            after, before,
            "case {}: the refused GUI-session calls must leave the resource {:?} exactly as it \
             was",
            kind.case, kind.name
        );
    }
}

// ---------------------------------------------------------------------------
// A Research computer the account no longer holds
// ---------------------------------------------------------------------------

/// RULE: a Research virtual computer that has been deleted resolves to nothing,
/// so every GUI-session call on its name earns the fixed-text refusal — whatever
/// the computer was, wherever it was, whatever phase the delete caught it in,
/// and even when a caller was using the session it held — while the resource
/// reader of the same name keeps its own envelope.
#[tokio::test]
async fn a_deleted_research_computer_is_refused_whatever_phase_the_delete_caught_it_in() {
    let emulator = Emulator::new();

    for row in ROWS {
        for phase in PHASES {
            let case = format!("{} — {}", row.case, phase.case());
            let name = format!("{}-stale-{}", row.name, phase.suffix());
            create_research_computer(&emulator, row.region, create_body(row, &name), &name).await;

            match phase {
                // Caught before the clock owes the computer its running state:
                // nothing has been opened on it.
                Phase::ComingUp => {}
                Phase::ServingWithLiveSession => {
                    wait_for_state(&emulator, &name, "running").await;
                    start_session(&emulator, row.region, &name).await;
                    wait_until_session_started(&emulator, row.region, &name).await;
                    assert!(
                        stored_session(&emulator, &name).is_some(),
                        "case {case}: the fixture must have opened a session on {name}"
                    );
                }
                Phase::Stopped => {
                    wait_for_state(&emulator, &name, "running").await;
                    emulator
                        .ok_at(
                            Some(HOST),
                            Some(row.region),
                            "StopInstance",
                            json!({"instanceName": name}),
                        )
                        .await;
                    wait_for_state(&emulator, &name, "stopped").await;
                }
            }

            emulator
                .ok_at(
                    Some(HOST),
                    Some(row.region),
                    "DeleteInstance",
                    json!({"instanceName": name, "forceDeleteAddOns": true}),
                )
                .await;
            // What the log holds for the name once the computer is gone, so the
            // refusals below can be shown to append nothing to it.
            let logged_before = logged_types_for(&emulator, row.region, &name).await;

            for operation in GUI_SESSION_OPERATIONS {
                let case = format!("{case} — {operation} on {name:?}");
                let (status, body) = emulator
                    .call_at(
                        Some(HOST),
                        Some(row.region),
                        operation,
                        json!({"resourceName": &name}),
                    )
                    .await;
                assert_fixed_text_refusal(&case, status, &body, &name);
            }

            assert_instance_reader_does_not_exist(&case, &emulator, &name).await;

            // A refused call records nothing: no entry joins the log of a name
            // the account holds no computer under.
            let logged_after = logged_types_for(&emulator, row.region, &name).await;
            assert_eq!(
                logged_after, logged_before,
                "case {case}: the refused GUI-session calls must append nothing to the log of \
                 {name}"
            );
        }
    }
}

/// RULE: the refusal does not go stale — a name re-created as a computer is
/// served again, and refused again once that computer is deleted, because each
/// answer comes from resolving the name against the store at the time of the
/// call.
#[tokio::test]
async fn the_refusal_follows_the_store_across_a_re_create_and_a_second_delete() {
    let emulator = Emulator::new();
    let row = &ROWS[0];
    let name = format!("{}-stale-recreated", row.name);

    for round in 1..=2 {
        let case = format!("{} — round {round} on {name:?}", row.case);
        create_research_computer(&emulator, row.region, create_body(row, &name), &name).await;
        wait_for_state(&emulator, &name, "running").await;
        // Served while the account holds the computer.
        start_session(&emulator, row.region, &name).await;

        emulator
            .ok_at(
                Some(HOST),
                Some(row.region),
                "DeleteInstance",
                json!({"instanceName": name, "forceDeleteAddOns": true}),
            )
            .await;

        for operation in GUI_SESSION_OPERATIONS {
            let case = format!("{case} — {operation}");
            let (status, body) = emulator
                .call_at(
                    Some(HOST),
                    Some(row.region),
                    operation,
                    json!({"resourceName": &name}),
                )
                .await;
            assert_fixed_text_refusal(&case, status, &body, &name);
        }
        assert_instance_reader_does_not_exist(&case, &emulator, &name).await;
    }
}
