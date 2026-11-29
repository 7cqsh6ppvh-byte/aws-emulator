// SPDX-License-Identifier: CC0-1.0

//! The AUTOSCALING THRESHOLD a DB instance may be given: how far above its allocated storage
//! `MaxAllocatedStorage` has to sit.
//!
//! THE RULE: `MaxAllocatedStorage` is "the upper limit in gibibytes (GiB) to which Amazon RDS can
//! automatically scale the storage of the DB instance", and the threshold must be at least 10
//! percent above the storage the instance ends up with (Amazon RDS User Guide, "Managing capacity
//! automatically with Amazon RDS storage autoscaling", the page the member points at). A value
//! that leaves less headroom than that is refused with `InvalidParameterCombination` (HTTP 400)
//! and the fixed sentence Amazon RDS answers — which names neither the value nor the allocation,
//! because the one way out is a higher threshold — and the refused call stores nothing.
//!
//! One rule, held wherever the pair is carried: the create that provisions the instance and the
//! modification that re-aims it are both tables below. The rows span what the rule generalises
//! over: the size of the allocation (a small volume and two larger ones), and where the threshold
//! sits relative to the headroom it has to clear — below the allocation, at it, inside the
//! headroom, exactly at the bound, and well above it — plus an allocation whose tenth is not a
//! whole number of gibibytes, where the bound rounds UP because the member counts whole GiB.
//!
//! Every call goes over the wire through the harness `db_instances.rs` keeps, and every accepted
//! threshold is read back through `DescribeDBInstances`, so a row that passes passes because the
//! instance really carries it.

use crate::db_instances::{call, emulator, expect_error, expect_ok, optional_text, text};
use crate::lifecycle_poll_loops::poll_until;

/// The code a threshold that does not clear the headroom is refused with: the pair of members
/// cannot hold together, which is this Query API's `InvalidParameterCombination`.
const INVALID_PARAMETER_COMBINATION: &str = "InvalidParameterCombination";

/// The whole sentence that refusal carries, written out here rather than read off the crate
/// under test: the wording is part of what this suite pins, so a drift away from it must fail.
/// It has no variable part at all.
const HEADROOM_MESSAGE: &str = "The maximum allocated storage must be increased by at least 10 percent.";

/// One row of the create table: the storage the instance asks for, the threshold it asks for,
/// and whether that pair is one Amazon RDS accepts.
struct ThresholdRow {
    case: &'static str,
    identifier: &'static str,
    /// `AllocatedStorage`, in GiB.
    allocated: i32,
    /// `MaxAllocatedStorage`, in GiB, or `None` for a create that asks for no autoscaling.
    threshold: Option<i32>,
    /// Whether the create is accepted.
    accepted: bool,
}

/// The rows span the classes the rule generalises over: where the threshold sits relative to the
/// bound (below the allocation, at it, inside the headroom, one GiB short of the bound, exactly
/// at it, far above it), the size of the allocation, an allocation whose tenth is a fraction of a
/// gibibyte, and a create that names no threshold at all.
const CREATE_ROWS: &[ThresholdRow] = &[
    ThresholdRow {
        case: "a threshold below the allocation",
        identifier: "emu-maxstore-below",
        allocated: 20,
        threshold: Some(19),
        accepted: false,
    },
    ThresholdRow {
        case: "a threshold equal to the allocation",
        identifier: "emu-maxstore-equal",
        allocated: 20,
        threshold: Some(20),
        accepted: false,
    },
    ThresholdRow {
        case: "a threshold five percent above the allocation",
        identifier: "emu-maxstore-five",
        allocated: 20,
        threshold: Some(21),
        accepted: false,
    },
    ThresholdRow {
        case: "a threshold exactly ten percent above the allocation",
        identifier: "emu-maxstore-ten",
        allocated: 20,
        threshold: Some(22),
        accepted: true,
    },
    ThresholdRow {
        case: "a threshold far above the allocation",
        identifier: "emu-maxstore-far",
        allocated: 20,
        threshold: Some(1000),
        accepted: true,
    },
    ThresholdRow {
        case: "a larger allocation one GiB short of its bound",
        identifier: "emu-maxstore-large-short",
        allocated: 100,
        threshold: Some(109),
        accepted: false,
    },
    ThresholdRow {
        case: "a larger allocation exactly at its bound",
        identifier: "emu-maxstore-large-bound",
        allocated: 100,
        threshold: Some(110),
        accepted: true,
    },
    ThresholdRow {
        // A tenth of 21 GiB is 2.1 GiB, so the bound is 24 GiB: the member counts whole
        // gibibytes, and 23 GiB does not clear 23.1.
        case: "an allocation whose tenth is a fraction of a gibibyte, short of the bound",
        identifier: "emu-maxstore-fraction-short",
        allocated: 21,
        threshold: Some(23),
        accepted: false,
    },
    ThresholdRow {
        case: "an allocation whose tenth is a fraction of a gibibyte, at the bound",
        identifier: "emu-maxstore-fraction-bound",
        allocated: 21,
        threshold: Some(24),
        accepted: true,
    },
    ThresholdRow {
        case: "a four-hundred gibibyte allocation one GiB short of its bound",
        identifier: "emu-maxstore-400-short",
        allocated: 400,
        threshold: Some(439),
        accepted: false,
    },
    ThresholdRow {
        case: "a four-hundred gibibyte allocation at its bound",
        identifier: "emu-maxstore-400-bound",
        allocated: 400,
        threshold: Some(440),
        accepted: true,
    },
    ThresholdRow {
        case: "no threshold at all, which asks for no autoscaling",
        identifier: "emu-maxstore-none",
        allocated: 20,
        threshold: None,
        accepted: true,
    },
];

/// `CreateDBInstance` for one row, on a storage type Amazon RDS scales.
async fn create(
    router: &smithy_server_runtime::MultiServiceRouter,
    row: &ThresholdRow,
) -> (u16, String) {
    let mut params: Vec<(&str, String)> = vec![
        ("DBInstanceIdentifier", row.identifier.to_string()),
        ("Engine", "postgres".to_string()),
        ("DBInstanceClass", "db.t3.micro".to_string()),
        ("StorageType", "gp2".to_string()),
        ("AllocatedStorage", row.allocated.to_string()),
    ];
    if let Some(threshold) = row.threshold {
        params.push(("MaxAllocatedStorage", threshold.to_string()));
    }
    call(router, "CreateDBInstance", &params).await
}

#[tokio::test]
async fn a_create_holds_the_autoscaling_threshold_to_the_published_headroom() {
    let router = emulator();

    for row in CREATE_ROWS {
        let case = row.case;
        let answer = create(&router, row).await;
        if !row.accepted {
            let body = expect_error(case, answer, 400, INVALID_PARAMETER_COMBINATION);
            let message = text(&body, "Message");
            assert_eq!(
                message, HEADROOM_MESSAGE,
                "case {case:?}: expected the published refusal, got {message:?}"
            );
            // The refusal is a refusal: nothing it named came into existence, so the
            // identifier still resolves to no DB instance.
            expect_error(
                case,
                call(
                    &router,
                    "DescribeDBInstances",
                    &[("DBInstanceIdentifier", row.identifier)],
                )
                .await,
                404,
                "DBInstanceNotFound",
            );
            continue;
        }
        expect_ok(case, answer);
        // An accepted threshold is the one the instance really carries.
        let body = expect_ok(
            case,
            call(
                &router,
                "DescribeDBInstances",
                &[("DBInstanceIdentifier", row.identifier)],
            )
            .await,
        );
        let reported = optional_text(&body, "MaxAllocatedStorage");
        let expected = row.threshold.map(|threshold| threshold.to_string());
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the instance to report the threshold {expected:?}, got \
             {reported:?} in {body}"
        );
        let allocated = text(&body, "AllocatedStorage");
        assert_eq!(
            allocated,
            row.allocated.to_string(),
            "case {case:?}: expected the allocation the create asked for, got {allocated:?}"
        );
    }
}

/// One row of the modification table: the threshold a modification of the SAME instance asks
/// for, and whether it is accepted.
struct ModifyRow {
    case: &'static str,
    /// `MaxAllocatedStorage`, in GiB.
    threshold: i32,
    /// Whether the modification is accepted.
    accepted: bool,
}

/// The storage the instance the modifications run against carries, in GiB.
const MODIFIED_ALLOCATION: i32 = 20;

/// The same classes as the create table, against the allocation the instance already has: the
/// rule is the instance's, not the call's.
const MODIFY_ROWS: &[ModifyRow] = &[
    ModifyRow {
        case: "a modification to a threshold below the allocation",
        threshold: 19,
        accepted: false,
    },
    ModifyRow {
        case: "a modification to a threshold five percent above the allocation",
        threshold: 21,
        accepted: false,
    },
    ModifyRow {
        case: "a modification to a threshold exactly ten percent above the allocation",
        threshold: 22,
        accepted: true,
    },
    ModifyRow {
        case: "a modification to a threshold far above the allocation",
        threshold: 500,
        accepted: true,
    },
];

#[tokio::test]
async fn a_modification_holds_the_threshold_to_the_headroom_over_the_stored_allocation() {
    let router = emulator();
    let identifier = "emu-maxstore-modified";
    expect_ok(
        "the instance the modifications run against",
        create(
            &router,
            &ThresholdRow {
                case: "the instance the modifications run against",
                identifier,
                allocated: MODIFIED_ALLOCATION,
                threshold: None,
                accepted: true,
            },
        )
        .await,
    );
    // A modification is refused on an instance that is still coming up, whatever it asks for,
    // so the table waits for the CONDITION it needs: the instance reporting `available`.
    let read = [("DBInstanceIdentifier", identifier)];
    poll_until(
        "the instance the modifications run against",
        "the instance",
        || call(&router, "DescribeDBInstances", &read),
        |status, body| status == 200 && text(body, "DBInstanceStatus") == "available",
    )
    .await;

    let mut carried: Option<i32> = None;
    for row in MODIFY_ROWS {
        let case = row.case;
        let answer = call(
            &router,
            "ModifyDBInstance",
            &[
                ("DBInstanceIdentifier", identifier.to_string()),
                ("MaxAllocatedStorage", row.threshold.to_string()),
                ("ApplyImmediately", "true".to_string()),
            ],
        )
        .await;
        if row.accepted {
            expect_ok(case, answer);
            carried = Some(row.threshold);
        } else {
            let body = expect_error(case, answer, 400, INVALID_PARAMETER_COMBINATION);
            let message = text(&body, "Message");
            assert_eq!(
                message, HEADROOM_MESSAGE,
                "case {case:?}: expected the published refusal, got {message:?}"
            );
        }
        // Whatever the answer, the instance carries the last threshold a modification was
        // allowed to set — a refused modification stores nothing.
        let body = expect_ok(
            case,
            call(
                &router,
                "DescribeDBInstances",
                &[("DBInstanceIdentifier", identifier)],
            )
            .await,
        );
        let reported = optional_text(&body, "MaxAllocatedStorage");
        let expected = carried.map(|threshold| threshold.to_string());
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the stored threshold {expected:?}, got {reported:?} in \
             {body}"
        );
    }
}
