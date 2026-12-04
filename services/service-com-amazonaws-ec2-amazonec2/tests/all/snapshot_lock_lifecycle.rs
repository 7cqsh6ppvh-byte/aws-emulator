// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the LOCK one EBS snapshot is held by, driven over the wire the
//! service actually speaks — `ec2Query`, through the crate's shared [`super::ec2_query`]
//! harness.
//!
//! The rule under test is that A SNAPSHOT LOCK IS A RECORD OF THAT SNAPSHOT WHOSE STATE THE
//! CLOCK DECIDES: `LockSnapshot` stores the mode and the instants the request fixed,
//! `DescribeLockedSnapshots` reports exactly the snapshots a lock holds (narrowed by
//! `lock-state`, the one filter that member documents), a locked snapshot cannot be deleted,
//! `UnlockSnapshot` takes the lock off a snapshot whose mode allows it, and a snapshot NO
//! lock holds is refused `SnapshotLockNotFound` rather than answered with a success that
//! unlocked nothing.
//!
//! Each table row is a distinct input along what the rule generalises over — the lock mode,
//! whether the span was given as a duration or as an expiration date, whether a compliance
//! lock carries a cooling-off period, and whether the span has already run out — so no single
//! call is the specification.

use super::ec2_query::{call, element, elements, error_code, error_message, filters};
use super::volume_lifecycle::{p, zone_name, REGION};

use ec2::state::{
    INVALID_SNAPSHOT_ID_MALFORMED, INVALID_SNAPSHOT_ID_NOT_FOUND, LOCK_MODE_COMPLIANCE,
    LOCK_MODE_GOVERNANCE, LOCK_STATE_COMPLIANCE, LOCK_STATE_COMPLIANCE_COOLOFF,
    LOCK_STATE_EXPIRED, LOCK_STATE_GOVERNANCE, SNAPSHOT_LOCK_NOT_FOUND,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

/// The HTTP status EC2 answers a refusal about the request with.
pub(super) const REFUSAL_STATUS: u16 = 400;

/// The code EC2 answers for an action the state of the resource forbids, which is what an
/// unlock of a compliance-mode lock past its cooling-off period is.
const OPERATION_NOT_PERMITTED: &str = "OperationNotPermitted";

/// The code EC2 answers a delete of a snapshot a lock still holds, which is its own class
/// rather than the generic "not permitted": a client branches on it to tell a snapshot it has
/// to unlock first from one it may never delete.
const SNAPSHOT_LOCKED: &str = "SnapshotLocked";

/// EC2's sentence for a `LockSnapshot` that does not fix the lock's end with exactly one of the
/// two members that can fix it. Spelled out here rather than imported from the crate under test,
/// so a wrong constant in the implementation cannot make these rows pass.
const LOCK_SPAN_MESSAGE: &str =
    "You must specify either ExpirationDate or LockDuration in the request, but not both.";

/// One `action` call signed for the Region the snapshot suites work in.
pub(super) async fn op(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One `action` call that has to succeed, and the body it answered.
pub(super) async fn ok(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = op(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// A snapshot of a fresh one-GiB volume of the account, as its id: a lock is a record OF a
/// snapshot, so every row needs one of its own.
pub(super) async fn snapshot(case: &str, router: &MultiServiceRouter) -> String {
    let volume = ok(
        case,
        router,
        "CreateVolume",
        &[p("AvailabilityZone", zone_name(0)), p("Size", "1")],
    )
    .await;
    let volume_id = element(&volume, "volumeId")
        .unwrap_or_else(|| panic!("case {case:?}: no volumeId in {volume}"));
    let created = ok(case, router, "CreateSnapshot", &[p("VolumeId", &volume_id)]).await;
    element(&created, "snapshotId")
        .unwrap_or_else(|| panic!("case {case:?}: no snapshotId in {created}"))
}

/// An ISO 8601 instant `n` days from now, for the rows that give the lock's span as an
/// expiration date instead of a duration. Negative days name an instant already past, which
/// is what an EXPIRED lock's span is.
pub(super) fn expiration_date(days: i64) -> String {
    let at = ::std::time::SystemTime::now();
    let shifted = if days >= 0 {
        at + ::std::time::Duration::from_secs(u64::try_from(days).unwrap_or_default() * 86_400)
    } else {
        at - ::std::time::Duration::from_secs(u64::try_from(-days).unwrap_or_default() * 86_400)
    };
    ::aws_smithy_types::DateTime::from(shifted)
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .expect("an ISO 8601 rendering of the instant")
}

/// What one row locks a snapshot with, and what the lock must then report.
struct Row {
    /// The case name every assertion of the row names.
    case: &'static str,
    /// The members beside `SnapshotId`.
    members: Vec<(String, String)>,
    /// The `LockState` every reader of the lock must report.
    lock_state: &'static str,
    /// Whether `UnlockSnapshot` may take this lock off.
    unlockable: bool,
    /// Whether the lock still protects the snapshot from deletion.
    protects: bool,
}

/// THE RULE: a lock is stored for the snapshot it names, reports the state the clock decides,
/// protects the snapshot from deletion while it holds, and is read back by the report of the
/// account's locked snapshots.
#[tokio::test]
async fn a_lock_holds_the_snapshot_it_names_until_it_is_taken_off() {
    let (router, _engine) = super::ec2_query::emulator();
    let rows = vec![
        Row {
            case: "governance mode for a number of days",
            members: vec![
                p("LockMode", LOCK_MODE_GOVERNANCE),
                p("LockDuration", "30"),
            ],
            lock_state: LOCK_STATE_GOVERNANCE,
            unlockable: true,
            protects: true,
        },
        Row {
            case: "governance mode until an expiration date",
            members: vec![
                p("LockMode", LOCK_MODE_GOVERNANCE),
                p("ExpirationDate", expiration_date(7)),
            ],
            lock_state: LOCK_STATE_GOVERNANCE,
            unlockable: true,
            protects: true,
        },
        Row {
            case: "compliance mode inside its cooling-off period",
            members: vec![
                p("LockMode", LOCK_MODE_COMPLIANCE),
                p("LockDuration", "1"),
                p("CoolOffPeriod", "72"),
            ],
            lock_state: LOCK_STATE_COMPLIANCE_COOLOFF,
            unlockable: true,
            protects: true,
        },
        Row {
            case: "compliance mode with no cooling-off period at all",
            members: vec![
                p("LockMode", LOCK_MODE_COMPLIANCE),
                p("LockDuration", "36500"),
            ],
            lock_state: LOCK_STATE_COMPLIANCE,
            unlockable: false,
            protects: true,
        },
        Row {
            case: "compliance mode until an expiration date, inside its cooling-off period",
            members: vec![
                p("LockMode", LOCK_MODE_COMPLIANCE),
                p("ExpirationDate", expiration_date(1)),
                p("CoolOffPeriod", "1"),
            ],
            lock_state: LOCK_STATE_COMPLIANCE_COOLOFF,
            unlockable: true,
            protects: true,
        },
        Row {
            case: "a span that has already run out",
            members: vec![
                p("LockMode", LOCK_MODE_GOVERNANCE),
                p("ExpirationDate", expiration_date(-1)),
            ],
            lock_state: LOCK_STATE_EXPIRED,
            unlockable: true,
            protects: false,
        },
    ];

    for row in &rows {
        let case = row.case;
        let snapshot_id = snapshot(case, &router).await;
        let mut params = vec![p("SnapshotId", &snapshot_id)];
        params.extend(row.members.clone());
        let locked = ok(case, &router, "LockSnapshot", &params).await;
        assert_eq!(
            element(&locked, "snapshotId").as_deref(),
            Some(snapshot_id.as_str()),
            "case {case:?}: the lock must answer for the snapshot the request named, got \
             {locked}"
        );
        assert_eq!(
            element(&locked, "lockState").as_deref(),
            Some(row.lock_state),
            "case {case:?}: expected the lock state {:?}, got {locked}",
            row.lock_state
        );
        assert!(
            element(&locked, "lockCreatedOn").is_some()
                && element(&locked, "lockExpiresOn").is_some()
                && element(&locked, "lockDurationStartTime").is_some(),
            "case {case:?}: a lock reports when it was created, when its duration started \
             and when it expires, got {locked}"
        );

        // The report of the account's locked snapshots is the same projection of the same
        // record, so it cannot disagree with the answer above.
        let described = ok(
            case,
            &router,
            "DescribeLockedSnapshots",
            &[p("SnapshotId.1", &snapshot_id)],
        )
        .await;
        assert_eq!(
            element(&described, "lockState").as_deref(),
            Some(row.lock_state),
            "case {case:?}: expected the report to carry the lock state {:?}, got {described}",
            row.lock_state
        );
        // ... and the one documented filter narrows it on that very state.
        let matching = ok(
            case,
            &router,
            "DescribeLockedSnapshots",
            &filters(&[("lock-state", &[row.lock_state])]),
        )
        .await;
        assert!(
            elements(&matching, "snapshotId").contains(&snapshot_id),
            "case {case:?}: expected {snapshot_id} among the snapshots in state {:?}, got \
             {matching}",
            row.lock_state
        );
        let other_state = if row.lock_state == LOCK_STATE_EXPIRED {
            LOCK_STATE_GOVERNANCE
        } else {
            LOCK_STATE_EXPIRED
        };
        let not_matching = ok(
            case,
            &router,
            "DescribeLockedSnapshots",
            &filters(&[("lock-state", &[other_state])]),
        )
        .await;
        assert!(
            !elements(&not_matching, "snapshotId").contains(&snapshot_id),
            "case {case:?}: the filter {other_state:?} must not select a lock in state {:?}, \
             got {not_matching}",
            row.lock_state
        );

        // "A locked snapshot can't be deleted" — for as long as the lock holds it.
        let (status, body) = op(&router, "DeleteSnapshot", &[p("SnapshotId", &snapshot_id)]).await;
        if row.protects {
            assert_eq!(
                status, REFUSAL_STATUS,
                "case {case:?}: expected the delete of a locked snapshot to be refused, got \
                 {status} with body {body}"
            );
            assert_eq!(
                error_code(&body),
                SNAPSHOT_LOCKED,
                "case {case:?}: expected {SNAPSHOT_LOCKED}, got {body}"
            );
            assert_eq!(
                error_message(&body),
                format!("The snapshot '{snapshot_id}' is locked."),
                "case {case:?}: expected the sentence EC2 refuses the delete of a locked \
                 snapshot with, got {body}"
            );
        } else {
            assert_eq!(
                status, 200,
                "case {case:?}: a lock whose span has run out protects nothing, so the delete \
                 must succeed, got {status} with body {body}"
            );
            continue;
        }

        // The unlock, which the lock's own mode and state decide.
        let (status, body) = op(&router, "UnlockSnapshot", &[p("SnapshotId", &snapshot_id)]).await;
        if row.unlockable {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the unlock to succeed, got {status} with body {body}"
            );
            assert_eq!(
                element(&body, "snapshotId").as_deref(),
                Some(snapshot_id.as_str()),
                "case {case:?}: the unlock answers for the snapshot it unlocked, got {body}"
            );
            // The lock is GONE for every reader at once: the report no longer holds it, a
            // second unlock has nothing to take off, and the snapshot can be deleted.
            let described = ok(case, &router, "DescribeLockedSnapshots", &[]).await;
            assert!(
                !elements(&described, "snapshotId").contains(&snapshot_id),
                "case {case:?}: an unlocked snapshot is no longer reported as locked, got \
                 {described}"
            );
            let (status, body) =
                op(&router, "UnlockSnapshot", &[p("SnapshotId", &snapshot_id)]).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (REFUSAL_STATUS, SNAPSHOT_LOCK_NOT_FOUND),
                "case {case:?}: a second unlock has no lock to take off, got {status} with \
                 body {body}"
            );
            let (status, body) =
                op(&router, "DeleteSnapshot", &[p("SnapshotId", &snapshot_id)]).await;
            assert_eq!(
                status, 200,
                "case {case:?}: an unlocked snapshot can be deleted, got {status} with body \
                 {body}"
            );
        } else {
            assert_eq!(
                (status, error_code(&body).as_str()),
                (REFUSAL_STATUS, OPERATION_NOT_PERMITTED),
                "case {case:?}: a compliance-mode lock past its cooling-off period cannot be \
                 taken off, got {status} with body {body}"
            );
            let described = ok(case, &router, "DescribeLockedSnapshots", &[]).await;
            assert!(
                elements(&described, "snapshotId").contains(&snapshot_id),
                "case {case:?}: the refused unlock must leave the lock in place, got \
                 {described}"
            );
        }
    }
}

/// One row of the refusal table: the case, the action it calls, the members it carries, the
/// code the refusal must answer, and the sentence it must carry — empty where only the code
/// is that row's subject.
type RefusalRow = (
    &'static str,
    &'static str,
    Vec<(String, String)>,
    &'static str,
    String,
);

/// THE OTHER HALF OF THE RULE: every way a lock request, an unlock request or a report of the
/// account's locks can name something the service cannot serve, each refused with the code
/// and the sentence EC2 words for that cause.
#[tokio::test]
async fn a_lock_request_the_service_cannot_serve_is_refused() {
    let (router, _engine) = super::ec2_query::emulator();
    let unlocked = snapshot("a snapshot nothing has locked", &router).await;
    let future = expiration_date(2);

    // (case, the action, the members, the code, the message — empty where only the code is
    // this row's subject)
    let rows: Vec<RefusalRow> = vec![
        (
            "an unlock of a snapshot nothing has locked",
            "UnlockSnapshot",
            vec![p("SnapshotId", &unlocked)],
            SNAPSHOT_LOCK_NOT_FOUND,
            format!("The specified snapshot '{unlocked}' is not locked."),
        ),
        (
            "an unlock of a snapshot the account does not hold",
            "UnlockSnapshot",
            vec![p("SnapshotId", "snap-0123456789abcdef0")],
            INVALID_SNAPSHOT_ID_NOT_FOUND,
            String::new(),
        ),
        (
            "an unlock of a value that is no snapshot id",
            "UnlockSnapshot",
            vec![p("SnapshotId", "snap-not-an-id")],
            INVALID_SNAPSHOT_ID_MALFORMED,
            String::new(),
        ),
        (
            "a lock of a snapshot the account does not hold",
            "LockSnapshot",
            vec![
                p("SnapshotId", "snap-0123456789abcdef0"),
                p("LockMode", LOCK_MODE_GOVERNANCE),
                p("LockDuration", "1"),
            ],
            INVALID_SNAPSHOT_ID_NOT_FOUND,
            String::new(),
        ),
        (
            "a lock that names both a duration and an expiration date",
            "LockSnapshot",
            vec![
                p("SnapshotId", &unlocked),
                p("LockMode", LOCK_MODE_GOVERNANCE),
                p("LockDuration", "1"),
                p("ExpirationDate", &future),
            ],
            "InvalidRequest",
            LOCK_SPAN_MESSAGE.to_string(),
        ),
        (
            "a lock that names neither a duration nor an expiration date",
            "LockSnapshot",
            vec![
                p("SnapshotId", &unlocked),
                p("LockMode", LOCK_MODE_GOVERNANCE),
            ],
            "MissingParameter",
            LOCK_SPAN_MESSAGE.to_string(),
        ),
        (
            "a cooling-off period on a governance-mode lock",
            "LockSnapshot",
            vec![
                p("SnapshotId", &unlocked),
                p("LockMode", LOCK_MODE_GOVERNANCE),
                p("LockDuration", "1"),
                p("CoolOffPeriod", "1"),
            ],
            "InvalidParameterCombination",
            String::new(),
        ),
        (
            "a report narrowed by a filter this operation does not serve",
            "DescribeLockedSnapshots",
            filters(&[("sim2real-bogus-filter", &["anything"])]),
            "InvalidFilter",
            "'sim2real-bogus-filter' for filter is not valid.".to_string(),
        ),
        (
            "a report of a snapshot the account does not hold",
            "DescribeLockedSnapshots",
            vec![p("SnapshotId.1", "snap-0123456789abcdef0")],
            INVALID_SNAPSHOT_ID_NOT_FOUND,
            String::new(),
        ),
        (
            "a report asked for a page below the smallest the member publishes",
            "DescribeLockedSnapshots",
            vec![p("MaxResults", "1")],
            "InvalidMaxResults",
            String::new(),
        ),
        (
            "a report continued from a token this service did not mint",
            "DescribeLockedSnapshots",
            vec![p("NextToken", "not-a-token-this-service-minted")],
            "InvalidPaginationToken",
            String::new(),
        ),
    ];

    for (case, action, members, expected_code, expected_message) in rows {
        let (status, body) = op(&router, action, &members).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            expected_code,
            "case {case:?}: expected the code {expected_code:?}, got {body}"
        );
        if !expected_message.is_empty() {
            assert_eq!(
                error_message(&body),
                expected_message,
                "case {case:?}: expected the sentence EC2 words for this, got {body}"
            );
        }
    }

    // Nothing above locked anything: the report is still empty, so a refused lock wrote no
    // record.
    let described = ok("after the refusals", &router, "DescribeLockedSnapshots", &[]).await;
    assert!(
        elements(&described, "snapshotId").is_empty(),
        "the refused requests must have locked nothing, got {described}"
    );
}

/// A lock is a record OF its snapshot: a lock request can MODIFY one, and the lock cannot
/// outlive the snapshot it holds.
#[tokio::test]
async fn a_lock_is_modified_in_place_and_goes_with_its_snapshot() {
    let (router, _engine) = super::ec2_query::emulator();
    let snapshot_id = snapshot("the locked snapshot", &router).await;

    // "You can also use this action to modify the lock settings for a snapshot that is
    // already locked": the second lock does not create a second record.
    for (case, mode, duration, expected_state) in [
        (
            "locked in governance mode",
            LOCK_MODE_GOVERNANCE,
            "1",
            LOCK_STATE_GOVERNANCE,
        ),
        (
            "the lock duration increased",
            LOCK_MODE_GOVERNANCE,
            "90",
            LOCK_STATE_GOVERNANCE,
        ),
        (
            "the mode changed to compliance",
            LOCK_MODE_COMPLIANCE,
            "90",
            LOCK_STATE_COMPLIANCE,
        ),
    ] {
        let locked = ok(
            case,
            &router,
            "LockSnapshot",
            &[
                p("SnapshotId", &snapshot_id),
                p("LockMode", mode),
                p("LockDuration", duration),
            ],
        )
        .await;
        assert_eq!(
            element(&locked, "lockState").as_deref(),
            Some(expected_state),
            "case {case:?}: expected the lock state {expected_state:?}, got {locked}"
        );
        assert_eq!(
            element(&locked, "lockDuration").as_deref(),
            Some(duration),
            "case {case:?}: expected the lock duration {duration:?}, got {locked}"
        );
        let described = ok(case, &router, "DescribeLockedSnapshots", &[]).await;
        assert_eq!(
            elements(&described, "snapshotId"),
            vec![snapshot_id.clone()],
            "case {case:?}: one snapshot is locked once however often it is locked, got \
             {described}"
        );
    }

    // A compliance-mode lock past its cooling-off period "can only increase the lock
    // duration", so a request that would shorten it is refused and the record stands.
    let (status, body) = op(
        &router,
        "LockSnapshot",
        &[
            p("SnapshotId", &snapshot_id),
            p("LockMode", LOCK_MODE_COMPLIANCE),
            p("LockDuration", "1"),
        ],
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (REFUSAL_STATUS, OPERATION_NOT_PERMITTED),
        "a compliance lock past its cooling-off period cannot be shortened, got {status} with \
         body {body}"
    );
    let described = ok("after the refusal", &router, "DescribeLockedSnapshots", &[]).await;
    assert_eq!(
        element(&described, "lockDuration").as_deref(),
        Some("90"),
        "the refused modification must leave the stored lock as it was, got {described}"
    );

    // The snapshot the compliance lock holds cannot be unlocked and therefore cannot be
    // deleted: that is what compliance mode is for. A GOVERNANCE lock on another snapshot is
    // the contrast — it comes off, and the snapshot can then be deleted, and the lock cannot
    // outlive the snapshot it held.
    let (status, body) = op(&router, "DeleteSnapshot", &[p("SnapshotId", &snapshot_id)]).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (REFUSAL_STATUS, SNAPSHOT_LOCKED),
        "a snapshot a compliance lock holds cannot be deleted, got {status} with body {body}"
    );

    let governed = snapshot("the governed snapshot", &router).await;
    ok(
        "the governed snapshot",
        &router,
        "LockSnapshot",
        &[
            p("SnapshotId", &governed),
            p("LockMode", LOCK_MODE_GOVERNANCE),
            p("LockDuration", "90"),
        ],
    )
    .await;
    ok(
        "the governed snapshot",
        &router,
        "UnlockSnapshot",
        &[p("SnapshotId", &governed)],
    )
    .await;
    ok(
        "the governed snapshot",
        &router,
        "DeleteSnapshot",
        &[p("SnapshotId", &governed)],
    )
    .await;
    let described = ok("after the delete", &router, "DescribeLockedSnapshots", &[]).await;
    assert_eq!(
        elements(&described, "snapshotId"),
        vec![snapshot_id.clone()],
        "a snapshot that has left the inventory is held by no lock, and the lock that still \
         holds one is still reported, got {described}"
    );
}
