// SPDX-License-Identifier: CC0-1.0

//! Tests for the ONE decision every status-dependent branch of the vendor
//! association makes: it is the CLOCK-derived status that decides, not the raw
//! stored one.
//!
//! A child module of [`crate::third_party_firewall_association`], which owns the
//! designation these rows vary and declares this file: this crate roots its one
//! test target at a hand-written `tests/all.rs`, so a suite that belongs to an
//! existing one is declared by that suite rather than beside it.
//!
//! The rule under test is one sentence: a record carrying a pending transition
//! `(settles_to, settles_at)` answers every status-dependent question — on the
//! read side and on the write side alike — from the status that pending pair
//! makes due at the deciding instant, so a caller that has not materialised the
//! due transition is told exactly what one that has is told.
//!
//! The rows below are the class the rule ranges over: every value of the model's
//! `ThirdPartyFirewallAssociationStatus` enum that a record can hold, each
//! paired with no pending transition, with one the deciding instant is already
//! past (a minute, a millisecond, and the due instant itself) and with one still
//! ahead. Each row is asserted twice: against the record type's own derivation,
//! which is where the decision lives, and end-to-end through the four
//! operations that make it — `GetThirdPartyFirewallAssociationStatus` reporting
//! the status, `ListThirdPartyFirewallFirewallPolicies` deciding whether the
//! vendor's tenant is reachable at all, and `AssociateThirdPartyFirewall` /
//! `DisassociateThirdPartyFirewall` deciding whether there is anything left to
//! start. Every vendor the model's `ThirdPartyFirewall` enum carries is covered.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::json;
use service_com_amazonaws_fms_awsfms_20180101::ops::types::{
    THIRD_PARTY_FIREWALL_ASSOCIATION_STATUS_VALUES, THIRD_PARTY_FIREWALL_VALUES,
};
use service_com_amazonaws_fms_awsfms_20180101::state;
use smithy_server_runtime::MultiServiceRouter;

// The wire harness and the store seam live in one place for this test target, so
// no two suites can drift in how a request is signed or the store is seeded.
use crate::administrator_gated_operations::{associate_admin, with_store};
use crate::policy_lifecycle::{call, emulator_with_engine, error_code};

/// One row of the table: the association a store holds when a reader or a writer
/// decides, and the status the clock makes due for it at the deciding instant.
struct Row {
    /// The row's name, carried into every assertion message.
    name: &'static str,
    /// The RAW stored `ThirdPartyFirewallAssociationStatus`.
    status: &'static str,
    /// The transition the record owes the clock, and how far its due instant is
    /// from the deciding instant: negative milliseconds for one already past,
    /// positive for one still ahead.
    settles: Option<(&'static str, i64)>,
    /// The status the clock makes due at the deciding instant — what every
    /// branch must decide from.
    derived: &'static str,
}

/// The table: every status a record can hold, against a pending transition that
/// is absent, past (by a minute, by a millisecond, and at the deciding instant
/// itself) or still ahead.
///
/// The statuses are the model's own `ThirdPartyFirewallAssociationStatus` enum
/// as `ops::types::THIRD_PARTY_FIREWALL_ASSOCIATION_STATUS_VALUES` lists it —
/// covered below — minus `NOT_EXIST`, which is the answer for a vendor with no
/// record at all and so no record's stored status.
fn rows() -> Vec<Row> {
    vec![
        Row {
            name: "onboarding, nothing owed",
            status: state::THIRD_PARTY_FIREWALL_ONBOARDING,
            settles: None,
            derived: state::THIRD_PARTY_FIREWALL_ONBOARDING,
        },
        Row {
            name: "onboarding, completion due a minute ago",
            status: state::THIRD_PARTY_FIREWALL_ONBOARDING,
            settles: Some((state::THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE, -60_000)),
            derived: state::THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE,
        },
        Row {
            name: "onboarding, completion due a millisecond ago",
            status: state::THIRD_PARTY_FIREWALL_ONBOARDING,
            settles: Some((state::THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE, -1)),
            derived: state::THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE,
        },
        Row {
            name: "onboarding, completion due at this very instant",
            status: state::THIRD_PARTY_FIREWALL_ONBOARDING,
            settles: Some((state::THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE, 0)),
            derived: state::THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE,
        },
        Row {
            name: "onboarding, completion due in a minute",
            status: state::THIRD_PARTY_FIREWALL_ONBOARDING,
            settles: Some((state::THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE, 60_000)),
            derived: state::THIRD_PARTY_FIREWALL_ONBOARDING,
        },
        Row {
            name: "onboarded",
            status: state::THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE,
            settles: None,
            derived: state::THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE,
        },
        Row {
            name: "offboarding, nothing owed",
            status: state::THIRD_PARTY_FIREWALL_OFFBOARDING,
            settles: None,
            derived: state::THIRD_PARTY_FIREWALL_OFFBOARDING,
        },
        Row {
            name: "offboarding, completion due a minute ago",
            status: state::THIRD_PARTY_FIREWALL_OFFBOARDING,
            settles: Some((state::THIRD_PARTY_FIREWALL_OFFBOARD_COMPLETE, -60_000)),
            derived: state::THIRD_PARTY_FIREWALL_OFFBOARD_COMPLETE,
        },
        Row {
            name: "offboarding, completion due at this very instant",
            status: state::THIRD_PARTY_FIREWALL_OFFBOARDING,
            settles: Some((state::THIRD_PARTY_FIREWALL_OFFBOARD_COMPLETE, 0)),
            derived: state::THIRD_PARTY_FIREWALL_OFFBOARD_COMPLETE,
        },
        Row {
            name: "offboarding, completion due in a minute",
            status: state::THIRD_PARTY_FIREWALL_OFFBOARDING,
            settles: Some((state::THIRD_PARTY_FIREWALL_OFFBOARD_COMPLETE, 60_000)),
            derived: state::THIRD_PARTY_FIREWALL_OFFBOARDING,
        },
        Row {
            name: "offboarded",
            status: state::THIRD_PARTY_FIREWALL_OFFBOARD_COMPLETE,
            settles: None,
            derived: state::THIRD_PARTY_FIREWALL_OFFBOARD_COMPLETE,
        },
    ]
}

/// The subscription a row is seeded with: in flight while the designation this
/// row's RAW status says is in flight, active otherwise — so the rows that
/// supersede a designation the clock had already completed start out WITHOUT the
/// active subscription that completion owed them.
fn seeded_subscription(row: &Row) -> &'static str {
    if row.status == state::THIRD_PARTY_FIREWALL_ONBOARDING {
        state::MARKETPLACE_ONBOARDING_NOT_COMPLETE
    } else {
        state::MARKETPLACE_ONBOARDING_COMPLETE
    }
}

/// The record one row describes, relative to the instant the decision is made
/// at. Nothing is settled: the point of the table is what an UNMATERIALISED
/// pending transition answers.
fn seeded_record(row: &Row, now: SystemTime) -> state::ThirdPartyFirewallRecord {
    let (settles_to, settles_at) = match row.settles {
        Some((settles_to, offset_millis)) => {
            let offset = Duration::from_millis(offset_millis.unsigned_abs());
            let at = if offset_millis < 0 {
                now - offset
            } else {
                now + offset
            };
            (Some(settles_to.to_string()), Some(at))
        }
        None => (None, None),
    };
    state::ThirdPartyFirewallRecord {
        status: row.status.to_string(),
        settles_to,
        settles_at,
        marketplace_onboarding_status: seeded_subscription(row).to_string(),
    }
}

/// Whether the clock-derived status is one a designation has nothing left to
/// start from.
fn designation_under_way_or_done(derived: &str) -> bool {
    derived == state::THIRD_PARTY_FIREWALL_ONBOARDING
        || derived == state::THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE
}

/// Whether the clock-derived status is one a teardown has nothing left to start
/// from.
fn teardown_under_way_or_done(derived: &str) -> bool {
    derived == state::THIRD_PARTY_FIREWALL_OFFBOARDING
        || derived == state::THIRD_PARTY_FIREWALL_OFFBOARD_COMPLETE
}

/// The table covers every `ThirdPartyFirewallAssociationStatus` the model
/// declares — both as a stored status and as a clock-derived one — except
/// `NOT_EXIST`, which belongs to a vendor with no record at all.
#[test]
fn the_table_covers_every_modeled_association_status() {
    for value in THIRD_PARTY_FIREWALL_ASSOCIATION_STATUS_VALUES
        .iter()
        .copied()
        .filter(|value| *value != state::THIRD_PARTY_FIREWALL_NOT_EXIST)
    {
        assert!(
            rows().iter().any(|row| row.status == value),
            "case {value:?}: the table must hold a row whose STORED status is this modeled \
             value, and none does"
        );
        assert!(
            rows().iter().any(|row| row.derived == value),
            "case {value:?}: the table must hold a row whose CLOCK-DERIVED status is this \
             modeled value, and none does"
        );
    }
}

/// The read side: the status a record answers at an instant is the one its
/// pending pair makes due there, and a reader that has not materialised it is
/// told exactly what one that has is told.
#[test]
fn a_reader_is_answered_from_the_clock_derived_status() {
    // A fixed deciding instant, so the rows that put the due instant AT it are
    // decided at that instant and not at whatever the host clock reached.
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    for row in rows() {
        let case = row.name;
        let record = seeded_record(&row, now);
        assert_eq!(
            record.status_at(now),
            row.derived,
            "case {case:?}: expected the derived status {:?}, got {:?}",
            row.derived,
            record.status_at(now)
        );
        let expect_onboarded = row.derived == state::THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE;
        assert_eq!(
            record.is_onboarded_at(now),
            expect_onboarded,
            "case {case:?}: the tenant is reachable only from ONBOARD_COMPLETE, expected \
             {expect_onboarded}, got {}",
            record.is_onboarded_at(now)
        );

        // The derived answer and the materialised one cannot disagree.
        let mut materialised = seeded_record(&row, now);
        materialised.settle(now);
        assert_eq!(
            materialised.status, row.derived,
            "case {case:?}: materialising the due transition must leave the derived status \
             {:?}, got {:?}",
            row.derived, materialised.status
        );
        assert_eq!(
            materialised.is_onboarded_at(now),
            record.is_onboarded_at(now),
            "case {case:?}: a reader that materialised the transition and one that did not must \
             agree, got {} and {}",
            materialised.is_onboarded_at(now),
            record.is_onboarded_at(now)
        );
    }
}

/// The write side: starting a designation decides from the clock-derived status
/// too, so one the clock had already carried to `ONBOARD_COMPLETE` is not reset
/// and its due instant is not pushed back.
#[test]
fn starting_a_designation_decides_from_the_clock_derived_status() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    for row in rows() {
        let case = row.name;
        let before = seeded_record(&row, now);
        let mut record = seeded_record(&row, now);
        record.start_onboarding(now);

        if designation_under_way_or_done(row.derived) {
            assert_eq!(
                record.status_at(now),
                row.derived,
                "case {case:?}: a designation with nothing left to start must leave the derived \
                 status {:?}, got {:?}",
                row.derived,
                record.status_at(now)
            );
            let pushed_back = record
                .settles_at
                .is_some_and(|at| Some(at) != before.settles_at);
            assert!(
                !pushed_back,
                "case {case:?}: a second designation must not push the due instant back, got \
                 {:?} where the record held {:?}",
                record.settles_at, before.settles_at
            );
        } else {
            assert_eq!(
                (
                    record.status.as_str(),
                    record.settles_to.as_deref(),
                    record.settles_at
                ),
                (
                    state::THIRD_PARTY_FIREWALL_ONBOARDING,
                    Some(state::THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE),
                    Some(now + state::ASSOCIATION_SETTLE)
                ),
                "case {case:?}: a designation starting afresh must owe ONBOARD_COMPLETE one \
                 settling span on, got {:?} / {:?} / {:?}",
                record.status,
                record.settles_to,
                record.settles_at
            );
            assert!(
                !record.is_onboarded_at(now),
                "case {case:?}: a designation in flight does not make the tenant reachable, got \
                 {:?}",
                record.status_at(now)
            );
            assert!(
                record.is_onboarded_at(now + state::ASSOCIATION_SETTLE),
                "case {case:?}: the clock must carry the fresh designation to ONBOARD_COMPLETE, \
                 got {:?}",
                record.status_at(now + state::ASSOCIATION_SETTLE)
            );
        }
    }
}

/// The other write side: starting a teardown decides from the clock-derived
/// status as well, and the completion it supersedes still leaves behind the
/// subscription that completion owed.
#[test]
fn starting_a_teardown_decides_from_the_clock_derived_status() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    for row in rows() {
        let case = row.name;
        let before = seeded_record(&row, now);
        let mut record = seeded_record(&row, now);
        record.start_offboarding(now);

        if teardown_under_way_or_done(row.derived) {
            assert_eq!(
                record.status_at(now),
                row.derived,
                "case {case:?}: a teardown with nothing left to start must leave the derived \
                 status {:?}, got {:?}",
                row.derived,
                record.status_at(now)
            );
            let pushed_back = record
                .settles_at
                .is_some_and(|at| Some(at) != before.settles_at);
            assert!(
                !pushed_back,
                "case {case:?}: a second teardown must not push the due instant back, got {:?} \
                 where the record held {:?}",
                record.settles_at, before.settles_at
            );
        } else {
            assert_eq!(
                (
                    record.status.as_str(),
                    record.settles_to.as_deref(),
                    record.settles_at
                ),
                (
                    state::THIRD_PARTY_FIREWALL_OFFBOARDING,
                    Some(state::THIRD_PARTY_FIREWALL_OFFBOARD_COMPLETE),
                    Some(now + state::ASSOCIATION_SETTLE)
                ),
                "case {case:?}: a teardown starting afresh must owe OFFBOARD_COMPLETE one \
                 settling span on, got {:?} / {:?} / {:?}",
                record.status,
                record.settles_to,
                record.settles_at
            );
        }

        if row.derived == state::THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE {
            assert_eq!(
                record.marketplace_onboarding_status,
                state::MARKETPLACE_ONBOARDING_COMPLETE,
                "case {case:?}: the designation the clock had already completed activated the \
                 subscription, and tearing the association down does not cancel it, got {:?}",
                record.marketplace_onboarding_status
            );
        }
    }
}

/// An emulator whose store holds one row for one vendor, with the row's due
/// instant placed relative to the instant it is seeded at.
async fn seeded(
    vendor: &str,
    row: &Row,
) -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (router, engine) = emulator_with_engine();
    associate_admin(&router).await;
    let now = SystemTime::now();
    with_store(&engine, |store| {
        store
            .third_party_firewalls
            .insert(vendor.to_string(), seeded_record(row, now));
    });
    (router, engine)
}

/// Every operation that decides on the association's status answers from the
/// clock-derived one, end-to-end over the wire: a transition that was owed
/// before the call counts whether or not anybody had materialised it.
#[tokio::test]
async fn every_operation_answers_from_the_clock_derived_status() {
    for vendor in THIRD_PARTY_FIREWALL_VALUES.iter().copied() {
        for row in rows() {
            let case = format!("{vendor} / {}", row.name);

            // The reporting read: the derived status, and the subscription that
            // follows a completed designation.
            let (router, _engine) = seeded(vendor, &row).await;
            let (status, body) = call(
                &router,
                "GetThirdPartyFirewallAssociationStatus",
                &json!({ "ThirdPartyFirewall": vendor }),
            )
            .await;
            let expected_subscription =
                if row.derived == state::THIRD_PARTY_FIREWALL_ONBOARDING {
                    state::MARKETPLACE_ONBOARDING_NOT_COMPLETE
                } else {
                    state::MARKETPLACE_ONBOARDING_COMPLETE
                };
            assert_eq!(
                (
                    status,
                    body["ThirdPartyFirewallStatus"].as_str(),
                    body["MarketplaceOnboardingStatus"].as_str()
                ),
                (200, Some(row.derived), Some(expected_subscription)),
                "case {case:?}: the report must be the clock-derived status, got {status} with \
                 {body}"
            );

            // The reachability decision: only a completed designation makes the
            // vendor's tenant reachable.
            let (router, _engine) = seeded(vendor, &row).await;
            let (status, body) = call(
                &router,
                "ListThirdPartyFirewallFirewallPolicies",
                &json!({ "ThirdPartyFirewall": vendor, "MaxResults": 10 }),
            )
            .await;
            if row.derived == state::THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE {
                assert_eq!(
                    (status, body["ThirdPartyFirewallFirewallPolicies"].as_array()),
                    (200, Some(&Vec::new())),
                    "case {case:?}: a designation the clock has completed makes the tenant \
                     reachable, got {status} with {body}"
                );
            } else {
                assert_eq!(
                    (status, error_code(&body).as_str()),
                    (400, "ResourceNotFoundException"),
                    "case {case:?}: without a completed designation there is no tenant to \
                     enumerate, got {status} with {body}"
                );
            }

            // The designation: nothing left to start once the clock says it is
            // under way or complete.
            let (router, _engine) = seeded(vendor, &row).await;
            let (status, body) = call(
                &router,
                "AssociateThirdPartyFirewall",
                &json!({ "ThirdPartyFirewall": vendor }),
            )
            .await;
            let expected = if designation_under_way_or_done(row.derived) {
                row.derived
            } else {
                state::THIRD_PARTY_FIREWALL_ONBOARDING
            };
            assert_eq!(
                (status, body["ThirdPartyFirewallStatus"].as_str()),
                (200, Some(expected)),
                "case {case:?}: expected the designation to answer {expected:?}, got {status} \
                 with {body}"
            );

            // The teardown, the mirror of it.
            let (router, _engine) = seeded(vendor, &row).await;
            let (status, body) = call(
                &router,
                "DisassociateThirdPartyFirewall",
                &json!({ "ThirdPartyFirewall": vendor }),
            )
            .await;
            let expected = if teardown_under_way_or_done(row.derived) {
                row.derived
            } else {
                state::THIRD_PARTY_FIREWALL_OFFBOARDING
            };
            assert_eq!(
                (status, body["ThirdPartyFirewallStatus"].as_str()),
                (200, Some(expected)),
                "case {case:?}: expected the teardown to answer {expected:?}, got {status} with \
                 {body}"
            );
        }
    }
}
