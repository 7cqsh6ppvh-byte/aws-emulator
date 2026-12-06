// SPDX-License-Identifier: CC0-1.0

//! `DeleteCertificateAuthority`: which statuses a private CA can be deleted from, the
//! restoration window the deletion opens, and what the end of that window means.
//!
//! The rules under test are the ones the operation documents: "A private CA can be
//! deleted if it is in the PENDING_CERTIFICATE, CREATING, EXPIRED, DISABLED, or FAILED
//! state"; "By default, if you do not set the PermanentDeletionTimeInDays parameter, the
//! CA remains restorable for 30 days. You can set the parameter from 7 to 30 days"; and
//! "A private CA deleted in the CREATING or FAILED state has no assigned restoration
//! period and cannot be restored." A delete of a CA whose deletion is already pending has
//! nothing left to delete, so it is idempotent rather than refused. And a deletion of a CA
//! that is the REPLICA of a multi-Region CA withdraws it from its primary's replica
//! listing: "the response does not include deleted replicas"
//! (`ListCertificateAuthorityReplicas` docs).
//!
//! The wire harness is the one `private_ca_lifecycle` builds: the same router, the same
//! awsJson1_1 calls.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_acmpca_acmprivateca::ops::types::CERTIFICATE_AUTHORITY_STATUS_VALUES;
use service_com_amazonaws_acmpca_acmprivateca::state::{
    MIN_PERMANENT_DELETION_TIME_IN_DAYS, ONE_DAY, STATUS_ACTIVE, STATUS_CREATING, STATUS_DELETED,
    STATUS_DISABLED, STATUS_EXPIRED, STATUS_FAILED, STATUS_PENDING_CERTIFICATE,
};

use crate::private_ca_lifecycle::{
    active_ca, expected_replica_arn, listed_replicas, poll_until, replica_regions,
    root_ca_request, string, wait_for_the_clock, Emulator,
};

/// Seconds in a day, the unit `PermanentDeletionTimeInDays` counts in, as the crate
/// publishes it.
const DAY_SECONDS: f64 = ONE_DAY.as_secs() as f64;

/// A CA created through the wire, named after `label`.
async fn create_ca(emulator: &Emulator, case: &str, label: &str) -> String {
    let created = emulator
        .ok(case, "CreateCertificateAuthority", &root_ca_request(label))
        .await;
    string(&created, "CertificateAuthorityArn", case)
}

/// The `CertificateAuthority` structure `DescribeCertificateAuthority` reports for `arn`.
async fn describe(emulator: &Emulator, arn: &str, case: &str) -> Value {
    let described = emulator
        .ok(
            case,
            "DescribeCertificateAuthority",
            &json!({"CertificateAuthorityArn": arn}),
        )
        .await;
    described
        .get("CertificateAuthority")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no CertificateAuthority in {described:?}"))
}

/// A modelled timestamp member as the epoch seconds awsJson1_1 carries it as.
fn seconds(value: &Value, member: &str, case: &str) -> f64 {
    value
        .get(member)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("case {case:?}: no numeric {member:?} in {value:?}"))
}

/// What the store holds for `arn`: its status, the status a deletion recorded, and the
/// end of its restoration window.
fn stored(
    emulator: &Emulator,
    arn: &str,
    case: &str,
) -> (String, Option<String>, Option<SystemTime>) {
    let state = emulator.state();
    let state = state.lock();
    let record = state
        .certificate_authorities
        .get(arn)
        .unwrap_or_else(|| panic!("case {case:?}: the store holds no CA at {arn}"));
    (
        record.status.clone(),
        record.status_before_deletion.clone(),
        record.restorable_until,
    )
}

/// Put the stored CA into `status`.
///
/// Three of the seven declared statuses are reachable over no implemented operation (this
/// emulator never fails or expires a CA of its own accord), so the table below reaches
/// them through the store the handlers read. The CA's due instant is pushed ahead at the
/// same time, so a `CREATING` row is not settled out from under the test by the
/// transition the clock would otherwise owe.
pub(crate) fn force_status(emulator: &Emulator, arn: &str, status: &str, case: &str) {
    let now = SystemTime::now();
    let state = emulator.state();
    let mut state = state.lock();
    let record = state
        .certificate_authorities
        .get_mut(arn)
        .unwrap_or_else(|| panic!("case {case:?}: the store holds no CA at {arn}"));
    record.status = status.to_string();
    record.settles_at = now + ONE_DAY;
    record.restorable_until = (status == STATUS_DELETED).then(|| now + ONE_DAY);
}

/// What a delete does to a CA in a given status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deleting {
    /// The status is one the operation documents a delete from, so the CA is deleted.
    Deletes,
    /// The CA's deletion is already pending, so the delete is an idempotent success that
    /// changes nothing.
    AlreadyPending,
    /// The status allows no delete at all.
    Refused,
}

/// Every `CertificateAuthorityStatus` the model declares, against what a delete does from
/// it and whether that deletion opens a restoration window.
#[tokio::test]
async fn delete_is_allowed_only_from_the_statuses_the_operation_documents() {
    let emulator = Emulator::new();

    // (status, what a delete does, opens a restoration window)
    let rows: &[(&str, Deleting, bool)] = &[
        (STATUS_CREATING, Deleting::Deletes, false),
        (STATUS_PENDING_CERTIFICATE, Deleting::Deletes, true),
        (STATUS_ACTIVE, Deleting::Refused, false),
        (STATUS_DISABLED, Deleting::Deletes, true),
        (STATUS_EXPIRED, Deleting::Deletes, true),
        (STATUS_FAILED, Deleting::Deletes, false),
        (STATUS_DELETED, Deleting::AlreadyPending, true),
    ];

    // The table spans the whole enum, so a member the model gains cannot go untested.
    let mut covered: Vec<&str> = rows.iter().map(|(status, _, _)| *status).collect();
    covered.sort_unstable();
    let mut declared: Vec<&str> = CERTIFICATE_AUTHORITY_STATUS_VALUES.to_vec();
    declared.sort_unstable();
    assert_eq!(
        covered, declared,
        "the table must span every CertificateAuthorityStatus the model declares, got \
         {covered:?} against {declared:?}"
    );

    for (index, (status, deleting, opens_window)) in rows.iter().enumerate() {
        let case = format!("delete from {status}");
        let arn = create_ca(&emulator, &case, &format!("delete-status-{index}")).await;
        force_status(&emulator, &arn, status, &case);

        if *deleting == Deleting::Deletes {
            emulator
                .ok(
                    &case,
                    "DeleteCertificateAuthority",
                    &json!({"CertificateAuthorityArn": arn}),
                )
                .await;
            let (stored_status, deleted_from, restorable_until) = stored(&emulator, &arn, &case);
            assert_eq!(
                stored_status, STATUS_DELETED,
                "case {case:?}: expected the CA to be left in DELETED, got {stored_status:?}"
            );
            assert_eq!(
                deleted_from.as_deref(),
                Some(*status),
                "case {case:?}: expected the deletion to record {status:?} as the \
                 pre-deletion status, got {deleted_from:?}"
            );
            assert_eq!(
                restorable_until.is_some(),
                *opens_window,
                "case {case:?}: expected a restoration window present={opens_window}, got \
                 {restorable_until:?}"
            );

            // The same thing the wire reports.
            let described = describe(&emulator, &arn, &case).await;
            assert_eq!(
                string(&described, "Status", &case),
                STATUS_DELETED,
                "case {case:?}: expected a described status of DELETED, got {described:?}"
            );
            assert_eq!(
                described.get("RestorableUntil").is_some(),
                *opens_window,
                "case {case:?}: expected RestorableUntil present={opens_window}, got \
                 {described:?}"
            );
        } else if *deleting == Deleting::AlreadyPending {
            // The CA's deletion is already pending, so a repeat delete is an idempotent
            // success that leaves every part of that pending deletion where it was.
            let before = stored(&emulator, &arn, &case);
            emulator
                .ok(
                    &case,
                    "DeleteCertificateAuthority",
                    &json!({"CertificateAuthorityArn": arn}),
                )
                .await;
            let after = stored(&emulator, &arn, &case);
            assert_eq!(
                after, before,
                "case {case:?}: a repeat delete must leave the pending deletion exactly as \
                 it was, got {after:?} against {before:?}"
            );
            let described = describe(&emulator, &arn, &case).await;
            assert_eq!(
                string(&described, "Status", &case),
                STATUS_DELETED,
                "case {case:?}: expected a described status of DELETED, got {described:?}"
            );
            assert_eq!(
                described.get("RestorableUntil").is_some(),
                *opens_window,
                "case {case:?}: expected RestorableUntil present={opens_window}, got \
                 {described:?}"
            );
        } else {
            emulator
                .refused(
                    &case,
                    "DeleteCertificateAuthority",
                    &json!({"CertificateAuthorityArn": arn}),
                    "InvalidStateException",
                )
                .await;
            let (stored_status, deleted_from, _) = stored(&emulator, &arn, &case);
            assert_eq!(
                stored_status, *status,
                "case {case:?}: a refused deletion must leave the status alone, got \
                 {stored_status:?}"
            );
            assert_eq!(
                deleted_from, None,
                "case {case:?}: a refused deletion must record no pre-deletion status, got \
                 {deleted_from:?}"
            );
        }
    }
}

/// The restoration window a deletion opens is the `PermanentDeletionTimeInDays` the
/// request asked for, counted in days from the deletion, and 30 days when the request
/// names no value at all.
///
/// The rows are both bounds the member publishes (`range 7..30`), a day inside the range,
/// and the absent member the default covers.
#[tokio::test]
async fn a_deletion_opens_the_restoration_window_the_request_asked_for() {
    let emulator = Emulator::new();

    let rows: &[(&str, Option<i32>, f64)] = &[
        ("no PermanentDeletionTimeInDays", None, 30.0),
        ("the lower bound", Some(7), 7.0),
        ("a day inside the range", Some(14), 14.0),
        ("the upper bound", Some(30), 30.0),
    ];

    // One CA per row, all created before the single wait for the clock that settles them
    // into PENDING_CERTIFICATE.
    let mut arns = Vec::with_capacity(rows.len());
    for (index, (case, _, _)) in rows.iter().enumerate() {
        arns.push(create_ca(&emulator, case, &format!("delete-window-{index}")).await);
    }
    wait_for_the_clock();

    for ((case, days, expected_days), arn) in rows.iter().zip(&arns) {
        let described = describe(&emulator, arn, case).await;
        assert_eq!(
            string(&described, "Status", case),
            STATUS_PENDING_CERTIFICATE,
            "case {case:?}: the CA must be PENDING_CERTIFICATE before it is deleted, got \
             {described:?}"
        );

        let mut body = json!({"CertificateAuthorityArn": arn});
        if let Some(days) = days {
            body["PermanentDeletionTimeInDays"] = json!(days);
        }
        emulator.ok(case, "DeleteCertificateAuthority", &body).await;

        let described = describe(&emulator, arn, case).await;
        assert_eq!(
            string(&described, "Status", case),
            STATUS_DELETED,
            "case {case:?}: expected a described status of DELETED, got {described:?}"
        );
        // The deletion is the CA's last state change, so the window is the span between
        // the two reported instants — no wall-clock reading of the test's own.
        let deleted_at = seconds(&described, "LastStateChangeAt", case);
        let restorable_until = seconds(&described, "RestorableUntil", case);
        let window_days = (restorable_until - deleted_at) / DAY_SECONDS;
        assert!(
            (window_days - expected_days).abs() < 0.001,
            "case {case:?}: expected a {expected_days}-day restoration window, got \
             {window_days} days (RestorableUntil {restorable_until}, LastStateChangeAt \
             {deleted_at})"
        );
    }
}

/// `PermanentDeletionTimeInDays` is modelled `range 7..30`, so a day count outside it is
/// refused before the handler runs and deletes nothing.
#[tokio::test]
async fn a_restoration_period_outside_the_modelled_range_is_refused() {
    let emulator = Emulator::new();

    for (case, days) in [("one day below the range", 6), ("one day above it", 31)] {
        let arn = create_ca(&emulator, case, &format!("delete-range-{days}")).await;
        emulator
            .refused(
                case,
                "DeleteCertificateAuthority",
                &json!({
                    "CertificateAuthorityArn": arn,
                    "PermanentDeletionTimeInDays": days,
                }),
                "ValidationException",
            )
            .await;
        let (status, deleted_from, _) = stored(&emulator, &arn, case);
        assert_ne!(
            status, STATUS_DELETED,
            "case {case:?}: a refused request must delete nothing, got {status:?}"
        );
        assert_eq!(
            deleted_from, None,
            "case {case:?}: a refused request must record no pre-deletion status, got \
             {deleted_from:?}"
        );

        // And it was the day count that was refused, not the CA: the same CA deletes once
        // the request asks for a period inside the range.
        emulator
            .ok(
                case,
                "DeleteCertificateAuthority",
                &json!({
                    "CertificateAuthorityArn": arn,
                    "PermanentDeletionTimeInDays": 7,
                }),
            )
            .await;
        let (status, deleted_from, _) = stored(&emulator, &arn, case);
        assert_eq!(
            status, STATUS_DELETED,
            "case {case:?}: a day count inside the range deletes the CA, got {status:?}"
        );
        assert!(
            deleted_from.is_some(),
            "case {case:?}: the accepted deletion must record the pre-deletion status"
        );
    }
}

/// "the CA won't be permanently deleted until the restoration period has passed": once it
/// has, the CA is a resource no longer, and every call that names it says so.
#[tokio::test]
async fn a_deleted_ca_is_gone_once_its_restoration_window_has_closed() {
    let emulator = Emulator::new();
    let case = "a closed restoration window";

    let arn = create_ca(&emulator, case, "delete-window-closes").await;
    wait_for_the_clock();
    emulator
        .ok(
            case,
            "DeleteCertificateAuthority",
            &json!({"CertificateAuthorityArn": arn, "PermanentDeletionTimeInDays": 7}),
        )
        .await;

    // While the window is open the CA still answers, as DELETED.
    let described = describe(&emulator, &arn, case).await;
    assert_eq!(
        string(&described, "Status", case),
        STATUS_DELETED,
        "case {case:?}: a CA inside its restoration window is DELETED, got {described:?}"
    );

    // Move the end of the window into the past: the permanent deletion was due the
    // instant the window closed, and waiting seven days for it is the one thing a test
    // cannot do.
    {
        let state = emulator.state();
        let mut state = state.lock();
        let record = state
            .certificate_authorities
            .get_mut(&arn)
            .unwrap_or_else(|| panic!("case {case:?}: the store holds no CA at {arn}"));
        record.restorable_until = Some(SystemTime::now() - Duration::from_secs(1));
    }

    emulator
        .refused(
            case,
            "DescribeCertificateAuthority",
            &json!({"CertificateAuthorityArn": arn}),
            "ResourceNotFoundException",
        )
        .await;
    emulator
        .refused(
            case,
            "DeleteCertificateAuthority",
            &json!({"CertificateAuthorityArn": arn}),
            "ResourceNotFoundException",
        )
        .await;

    // Every reader agrees: the listing does not report it either.
    let listed = emulator
        .ok(case, "ListCertificateAuthorities", &json!({}))
        .await;
    let reported: Vec<String> = listed
        .get("CertificateAuthorities")
        .and_then(Value::as_array)
        .unwrap_or(&Vec::new())
        .iter()
        .filter_map(|authority| authority.get("Arn").and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    assert!(
        !reported.contains(&arn),
        "case {case:?}: a permanently deleted CA must not be listed, got {reported:?}"
    );
    assert!(
        !emulator
            .state()
            .lock()
            .certificate_authorities
            .contains_key(&arn),
        "case {case:?}: a permanently deleted CA must be gone from the store"
    );
}

/// The statuses `Replica$Status` publishes: "The status of the replica. Valid values:
/// CREATING ... ACTIVE ... DISABLED ... FAILED" (`Replica$Status`, read with
/// `smithy_query(query="shape",shape="Replica")`). `DELETED` is not one of them.
const REPLICA_STATUS_VALUES: &[&str] = &[
    STATUS_CREATING,
    STATUS_ACTIVE,
    STATUS_DISABLED,
    STATUS_FAILED,
];

/// What one row's replica is put through after it has been created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Withdrawal {
    /// Nothing: the replica stays the replica the clock settled it into.
    Kept,
    /// Disabled and then deleted, asking for the `PermanentDeletionTimeInDays` the row
    /// names — `None` for a request that names none, which takes the documented default.
    DeletedFromDisabled(Option<i32>),
    /// Deleted while its creation was still in progress, which assigns no restoration
    /// period at all, so nothing ever reaps the record the deletion leaves behind.
    DeletedWhileCreating,
    /// Disabled, deleted, and then restored inside the window that deletion opened.
    Restored,
}

/// "The response does not include deleted replicas."
/// (`ListCertificateAuthorityReplicas` docs.)
///
/// A deletion withdraws the CA and leaves its record in place — restorable inside the
/// window it opened, and kept for good when the status it was deleted from opened none —
/// so a replica is reported on it not being deleted, never on its record still being
/// there. However a replica was withdrawn it drops out of its primary's listing, no
/// reported replica carries a status [`REPLICA_STATUS_VALUES`] does not publish, and a
/// replica a restore put back is reported again, in the status it was deleted from.
#[tokio::test]
async fn a_deleted_replica_is_not_reported_however_it_was_deleted() {
    let emulator = Emulator::new();
    let case = "replica deletions";
    let (primary_arn, _) = active_ca(&emulator, "replica-deletion-root").await;

    // The rows differ along HOW the replica was withdrawn: a deletion that named its own
    // restoration period, one that took the default, one from a status that opens no
    // restoration period at all, a restore that takes the withdrawal back, and the replica
    // nothing was asked of.
    let rows: &[(&str, Withdrawal)] = &[
        ("us-west-2", Withdrawal::DeletedFromDisabled(Some(7))),
        ("ap-southeast-1", Withdrawal::DeletedFromDisabled(None)),
        ("eu-central-1", Withdrawal::DeletedWhileCreating),
        ("us-east-2", Withdrawal::Restored),
        ("ca-central-1", Withdrawal::Kept),
    ];

    for (region, withdrawal) in rows {
        let case = format!("replica in {region}");
        emulator
            .ok(
                &case,
                "CreateCertificateAuthorityReplica",
                &json!({"CertificateAuthorityArn": primary_arn, "ReplicaRegion": region}),
            )
            .await;
        if *withdrawal != Withdrawal::DeletedWhileCreating {
            continue;
        }
        // A new replica is CREATING until the clock settles it, so a deletion asked for
        // right away is the one that assigns no restoration period.
        let arn = expected_replica_arn(&primary_arn, region);
        emulator
            .ok(
                &case,
                "DeleteCertificateAuthority",
                &json!({"CertificateAuthorityArn": arn}),
            )
            .await;
        let (status, deleted_from, restorable_until) = stored(&emulator, &arn, &case);
        assert_eq!(
            status, STATUS_DELETED,
            "case {case:?}: expected the replica to be left in DELETED, got {status:?}"
        );
        assert_eq!(
            deleted_from.as_deref(),
            Some(STATUS_CREATING),
            "case {case:?}: expected the deletion to record CREATING as the pre-deletion \
             status, got {deleted_from:?}"
        );
        assert_eq!(
            restorable_until, None,
            "case {case:?}: a deletion from CREATING opens no restoration window, so \
             nothing reaps the record, got {restorable_until:?}"
        );
    }

    // What the clock owes every replica it is still creating is the status of the ACTIVE CA
    // it copies; the one deleted while CREATING is already out of the listing.
    let settling: Vec<&str> = rows
        .iter()
        .filter(|(_, withdrawal)| *withdrawal != Withdrawal::DeletedWhileCreating)
        .map(|(region, _)| *region)
        .collect();
    let settled = poll_until(
        &emulator,
        case,
        "ListCertificateAuthorityReplicas",
        &json!({"CertificateAuthorityArn": primary_arn}),
        |status, body| {
            status == 200
                && body
                    .get("Replicas")
                    .and_then(Value::as_array)
                    .is_some_and(|replicas| {
                        replicas.len() == settling.len()
                            && replicas.iter().all(|replica| {
                                replica.get("Status").and_then(Value::as_str)
                                    == Some(STATUS_ACTIVE)
                            })
                    })
        },
    )
    .await;
    let mut expected_settled: Vec<String> =
        settling.iter().map(|region| region.to_string()).collect();
    expected_settled.sort();
    let settled = settled
        .get("Replicas")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: no Replicas list in {settled:?}"))
        .clone();
    assert_eq!(
        replica_regions(&settled, case),
        expected_settled,
        "case {case:?}: expected every replica that was not deleted while CREATING, got \
         {settled:?}"
    );

    // Then each row's withdrawal, over the replica's own ARN: "To delete a CA in the ACTIVE
    // state, you must first disable it" (`DeleteCertificateAuthority` docs).
    for (region, withdrawal) in rows {
        let case = format!("replica in {region}");
        let days = match withdrawal {
            Withdrawal::DeletedFromDisabled(days) => *days,
            Withdrawal::Restored => Some(MIN_PERMANENT_DELETION_TIME_IN_DAYS),
            Withdrawal::DeletedWhileCreating | Withdrawal::Kept => continue,
        };
        let arn = expected_replica_arn(&primary_arn, region);
        emulator
            .ok(
                &case,
                "UpdateCertificateAuthority",
                &json!({"CertificateAuthorityArn": arn, "Status": STATUS_DISABLED}),
            )
            .await;
        let mut body = json!({"CertificateAuthorityArn": arn});
        if let Some(days) = days {
            body["PermanentDeletionTimeInDays"] = json!(days);
        }
        emulator
            .ok(&case, "DeleteCertificateAuthority", &body)
            .await;
        if *withdrawal == Withdrawal::Restored {
            emulator
                .ok(
                    &case,
                    "RestoreCertificateAuthority",
                    &json!({"CertificateAuthorityArn": arn}),
                )
                .await;
        }
    }

    // The listing reports the replicas that are replicas still, and nothing else.
    let (replicas, next) = listed_replicas(&emulator, case, &primary_arn, json!({})).await;
    assert_eq!(
        next, None,
        "case {case:?}: a listing that reported every replica issues no cursor, got \
         {next:?}"
    );
    let mut expected: Vec<String> = rows
        .iter()
        .filter(|(_, withdrawal)| {
            matches!(withdrawal, Withdrawal::Kept | Withdrawal::Restored)
        })
        .map(|(region, _)| region.to_string())
        .collect();
    expected.sort();
    assert_eq!(
        replica_regions(&replicas, case),
        expected,
        "case {case:?}: expected only the replicas that were not deleted, got {replicas:?}"
    );

    for (region, withdrawal) in rows {
        let case = format!("replica in {region}");
        let reported = replicas
            .iter()
            .find(|replica| string(replica, "Region", &case) == *region)
            .cloned();
        let expected_status = match withdrawal {
            Withdrawal::Kept => Some(STATUS_ACTIVE),
            // A restore "puts the CA back into the state it was in before the deletion",
            // which is the status this row disabled it into.
            Withdrawal::Restored => Some(STATUS_DISABLED),
            Withdrawal::DeletedFromDisabled(_) | Withdrawal::DeletedWhileCreating => None,
        };
        match expected_status {
            Some(expected_status) => {
                let reported = reported.unwrap_or_else(|| {
                    panic!("case {case:?}: the listing must report this replica, got {replicas:?}")
                });
                assert_eq!(
                    string(&reported, "Status", &case),
                    expected_status,
                    "case {case:?}: expected a reported status of {expected_status}, got \
                     {reported:?}"
                );
            }
            None => {
                assert!(
                    reported.is_none(),
                    "case {case:?}: a deleted replica must not be reported, got {reported:?}"
                );
                // And it is the DELETION that withdrew it, not the record going away: the
                // record is still there, and still answers as DELETED.
                let arn = expected_replica_arn(&primary_arn, region);
                let described = describe(&emulator, &arn, &case).await;
                assert_eq!(
                    string(&described, "Status", &case),
                    STATUS_DELETED,
                    "case {case:?}: the deleted replica's own record must still answer as \
                     DELETED, got {described:?}"
                );
            }
        }
    }

    // So no reported replica ever carries a status `Replica$Status` does not publish.
    for replica in &replicas {
        let status = string(replica, "Status", case);
        assert!(
            REPLICA_STATUS_VALUES.contains(&status.as_str()),
            "case {case:?}: a reported replica carries one of {REPLICA_STATUS_VALUES:?}, \
             got {status:?} in {replica:?}"
        );
    }
}
