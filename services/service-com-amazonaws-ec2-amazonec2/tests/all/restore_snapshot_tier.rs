// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `RestoreSnapshotTier`, driven over the wire the service actually speaks
//! — `ec2Query`, through the crate's shared [`super::ec2_query`] harness.
//!
//! The rules under test are:
//!
//! 1. A RESTORE IS SERVED ONLY FOR A SNAPSHOT THAT IS ARCHIVED (or whose temporary restore is
//!    still in force, whose period the call then restates): every other snapshot of the account
//!    is refused with the state-conflict class and EC2's fixed sentence for it, and the refused
//!    call leaves the snapshot exactly as it was — still in the standard tier, with no restore
//!    expiry;
//! 2. A RESTORE OF AN ARCHIVED SNAPSHOT RECORDS THAT ACTION and the CLOCK — not a caller —
//!    carries it from `…-restore-in-progress` to `…-restore-completed`, from which the snapshot
//!    is back in the `standard` tier; the receipt and both readers of the snapshot
//!    (`DescribeSnapshots` and `DescribeSnapshotTierStatus`) report the same action;
//! 3. A TEMPORARY RESTORE RUNS OUT: it reports the instant it will be re-archived at, the
//!    restore period the request asked for away, and a PERMANENT one reports none;
//! 4. A SNAPSHOT A RESTORE BROUGHT BACK can be archived again, and restoring it again is
//!    refused by rule 1 — the tier a snapshot is in is the outcome of its last action;
//! 5. A REQUEST THAT CANNOT BE SERVED IS REFUSED WITH EC2'S OWN CODE AND NOTHING IS RECORDED:
//!    an id of no form EC2 issues, a well-formed id the account holds no snapshot for, a
//!    request that asks for a permanent and a temporary restore at once, one that asks for
//!    neither, a restore period that is no period, and a `DryRun` probe.
//!
//! Each table row is a distinct input along what the rule generalises over — the source
//! volume's size and encryption state, whether the snapshot ever reached `completed`, which
//! restore type, which restore period at its published unit and below it, and which refusal —
//! so no row is the specification.

use std::time::{Duration, Instant};

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use ec2::state::{
    DRY_RUN_OPERATION, INVALID_PARAMETER_COMBINATION, INVALID_PARAMETER_VALUE,
    INVALID_SNAPSHOT_ID_MALFORMED, INVALID_SNAPSHOT_ID_NOT_FOUND, INVALID_STATE, MISSING_PARAMETER,
    SNAPSHOT_STATE_COMPLETED, SNAPSHOT_STORAGE_TIER_ARCHIVE, SNAPSHOT_STORAGE_TIER_STANDARD,
    TIERING_OPERATION_ARCHIVAL_COMPLETED, TIERING_OPERATION_PERMANENT_RESTORE_COMPLETED,
    TIERING_OPERATION_PERMANENT_RESTORE_IN_PROGRESS,
    TIERING_OPERATION_TEMPORARY_RESTORE_COMPLETED,
    TIERING_OPERATION_TEMPORARY_RESTORE_IN_PROGRESS, TIERING_PROGRESS_COMPLETED,
    TIERING_PROGRESS_IN_PROGRESS,
};

use super::ec2_query::{as_timestamp, call, element, elements, error_code, error_message, filters};
use super::volume_lifecycle::{REGION, p, zone_name};

/// One request's form parameters, as the ec2Query harness takes them.
type Params = Vec<(String, String)>;

/// One row of the refusal table: `(case, the snapshot the request names, the parameters beside
/// it, the HTTP status, the error code, and the sentence where the rule fixes one)`.
type RefusalRow = (&'static str, String, Params, u16, &'static str, Option<String>);

/// The HTTP status EC2 answers a refusal about the request with.
const REFUSAL_STATUS: u16 = 400;

/// The HTTP status EC2 answers a `DryRun` probe of a request that would have worked with, which
/// is the precondition-failed one rather than a bad-request one: the request itself was fine.
const DRY_RUN_STATUS: u16 = 412;

/// The tier `ModifySnapshotTier` can be asked for: "you must specify `archive`"
/// (`ModifySnapshotTierRequest$StorageTier`), the only member of the `TargetStorageTier` catalog.
const TARGET_STORAGE_TIER: &str = SNAPSHOT_STORAGE_TIER_ARCHIVE;

/// How long a poll below waits for a move the clock owes before it gives up. Generous: what is
/// under test is the state the move leaves behind, not how fast the host runs it, so the
/// deadline only turns a hang into a failure.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// One look inside that deadline, so the deadline costs many looks rather than one.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// The seconds one day of a temporary restore period holds, for checking the expiry instant the
/// service reports against the period the request asked for.
const SECONDS_PER_DAY: f64 = 24.0 * 60.0 * 60.0;

/// How far the reported expiry may sit from exactly `days` after the restore started: the two
/// instants are the service's own, taken microseconds apart, so the slack only has to cover the
/// call itself — generously.
const EXPIRY_SLACK_SECONDS: f64 = 600.0;

/// EC2's sentence for a restore that does not ask for exactly one kind of restore. Spelled out
/// here rather than imported from the crate under test, so a wrong constant in the
/// implementation cannot make this suite pass.
const RESTORE_TYPE_MESSAGE: &str =
    "You must specify either PermanentRestore or TemporaryRestoreDays in the request, but not \
     both.";

/// EC2's sentence for a restore of a snapshot that is not archived, spelled out here for the
/// same reason.
const NOT_ARCHIVED_MESSAGE: &str = "Cannot restore snapshot that has not been archived";

/// The sentence a restore period outside the published range is refused with: EC2's
/// `Invalid value '<value>' for <member>` template, the form this service words every
/// value-out-of-range refusal in, naming the period it allows.
fn out_of_range_message(days: i32) -> String {
    format!(
        "Invalid value '{days}' for temporaryRestoreDays. \
         A temporary restore lasts from 1 to 180 days"
    )
}

/// One `action` call signed for the Region this suite works in.
async fn op(router: &MultiServiceRouter, action: &str, params: &[(String, String)]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One row of the snapshot table: the volume a snapshot is taken of, and how the snapshot is
/// described.
struct SnapshotCase {
    case: &'static str,
    size: i32,
    encrypted: bool,
    description: Option<&'static str>,
}

/// The class rule 1 and rule 2 cover: a snapshot of any volume of the account, described or not.
fn snapshot_cases() -> Vec<SnapshotCase> {
    vec![
        SnapshotCase {
            case: "a one GiB plain volume, no description",
            size: 1,
            encrypted: false,
            description: None,
        },
        SnapshotCase {
            case: "an eight GiB encrypted volume, described",
            size: 8,
            encrypted: true,
            description: Some("cold quarter"),
        },
    ]
}

/// Create one volume of `size` GiB in the Region's first zone and answer its id.
async fn create_volume(router: &MultiServiceRouter, case: &str, size: i32, encrypted: bool) -> String {
    let mut params = vec![p("AvailabilityZone", zone_name(0)), p("Size", size.to_string())];
    if encrypted {
        params.push(p("Encrypted", "true"));
    }
    let (status, body) = op(router, "CreateVolume", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateVolume must succeed, got {status} with body {body}"
    );
    element(&body, "volumeId").unwrap_or_else(|| panic!("case {case:?}: no volumeId in {body}"))
}

/// Take one snapshot of `volume_id` and answer its id, without waiting for anything.
async fn snapshot_of(
    router: &MultiServiceRouter,
    case: &str,
    volume_id: &str,
    description: Option<&str>,
) -> String {
    let mut params = vec![p("VolumeId", volume_id)];
    if let Some(description) = description {
        params.push(p("Description", description));
    }
    let (status, body) = op(router, "CreateSnapshot", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSnapshot must succeed, got {status} with body {body}"
    );
    element(&body, "snapshotId").unwrap_or_else(|| panic!("case {case:?}: no snapshotId in {body}"))
}

/// The member `name` of the one snapshot `DescribeSnapshots` reports for `snapshot_id`.
async fn described(
    router: &MultiServiceRouter,
    case: &str,
    snapshot_id: &str,
    name: &str,
) -> Option<String> {
    let (status, body) = op(router, "DescribeSnapshots", &[p("SnapshotId.1", snapshot_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeSnapshots must report {snapshot_id}, got {status} with body {body}"
    );
    element(&body, name)
}

/// Look again until `DescribeSnapshots` reports `snapshot_id` as `completed`, or a generous
/// deadline passes — the condition is waited for, never a span.
async fn poll_until_completed(router: &MultiServiceRouter, case: &str, snapshot_id: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let state = described(router, case, snapshot_id, "status").await;
        if state.as_deref() == Some(SNAPSHOT_STATE_COMPLETED) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {snapshot_id} must reach {SNAPSHOT_STATE_COMPLETED}, last saw {state:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The member `name` of the one tier status row `DescribeSnapshotTierStatus` reports for
/// `snapshot_id`, and `None` when it reports no row for it at all.
async fn tier_status(
    router: &MultiServiceRouter,
    case: &str,
    snapshot_id: &str,
    name: &str,
) -> Option<String> {
    let (status, body) = op(
        router,
        "DescribeSnapshotTierStatus",
        &filters(&[("snapshot-id", &[snapshot_id])]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeSnapshotTierStatus must succeed, got {status} with body {body}"
    );
    element(&body, name)
}

/// How many tier status rows the account has for `snapshot_id`.
async fn tier_status_rows(router: &MultiServiceRouter, case: &str, snapshot_id: &str) -> usize {
    let (status, body) = op(
        router,
        "DescribeSnapshotTierStatus",
        &filters(&[("snapshot-id", &[snapshot_id])]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeSnapshotTierStatus must succeed, got {status} with body {body}"
    );
    elements(&body, "snapshotId").len()
}

/// Look again until the last tiering operation of `snapshot_id` is `wanted`, or a generous
/// deadline passes.
async fn poll_until_tiering(router: &MultiServiceRouter, case: &str, snapshot_id: &str, wanted: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let seen = tier_status(router, case, snapshot_id, "lastTieringOperationStatus").await;
        if seen.as_deref() == Some(wanted) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the tiering operation of {snapshot_id} must reach {wanted:?}, last \
             saw {seen:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Ask for `snapshot_id` to be archived, and answer once the clock has put it in the archive
/// tier — the state a restore can be asked from.
async fn archived_snapshot(router: &MultiServiceRouter, case: &str, snapshot_id: &str) {
    let (status, body) = op(
        router,
        "ModifySnapshotTier",
        &[p("SnapshotId", snapshot_id), p("StorageTier", TARGET_STORAGE_TIER)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: archiving {snapshot_id} must succeed, got {status} with body {body}"
    );
    poll_until_tiering(router, case, snapshot_id, TIERING_OPERATION_ARCHIVAL_COMPLETED).await;
}

/// One `RestoreSnapshotTier` call.
async fn restore(
    router: &MultiServiceRouter,
    snapshot_id: &str,
    extra: &[(String, String)],
) -> (u16, String) {
    let mut params = vec![p("SnapshotId", snapshot_id)];
    params.extend(extra.iter().cloned());
    op(router, "RestoreSnapshotTier", &params).await
}

/// The parameters that ask for a PERMANENT restore.
fn permanent() -> Params {
    vec![p("PermanentRestore", "true")]
}

/// The parameters that ask for a TEMPORARY restore of `days` days.
fn temporary(days: i32) -> Params {
    vec![p("TemporaryRestoreDays", days.to_string())]
}

/// RULE 1: a restore is served only for a snapshot that is ARCHIVED, so one that nothing
/// archived — however it was created and whether or not it holds all of its data yet — is
/// refused with the state-conflict class, and the refused call records nothing.
///
/// The rows differ along the snapshot (one taken of a plain and of an encrypted volume, one that
/// has reached `completed` and one just created) and along the restore asked for (permanent, and
/// a temporary one at the shortest and at a long period). A snapshot a restore has already
/// brought back is the same rule one state further on, covered where that restore is.
#[tokio::test]
async fn a_restore_of_a_snapshot_that_is_not_archived_is_refused_and_records_nothing() {
    for row in snapshot_cases() {
        let case = row.case;
        let (router, _engine) = super::ec2_query::emulator();
        let volume_id = create_volume(&router, case, row.size, row.encrypted).await;

        // A snapshot that holds all of its data, and one that is still transferring: neither has
        // ever been archived.
        let completed = snapshot_of(&router, case, &volume_id, row.description).await;
        poll_until_completed(&router, case, &completed).await;
        let transferring = snapshot_of(&router, case, &volume_id, row.description).await;

        for (snapshot_case, snapshot_id) in [
            ("a snapshot that holds all of its data", &completed),
            ("a snapshot that was only just created", &transferring),
        ] {
            for (asked, params) in [
                ("a permanent restore", permanent()),
                ("a temporary restore of one day", temporary(1)),
                ("a temporary restore of 180 days", temporary(180)),
            ] {
                let (status, body) = restore(&router, snapshot_id, &params).await;
                assert_eq!(
                    status, REFUSAL_STATUS,
                    "case {case:?} ({snapshot_case}, {asked}): expected HTTP {REFUSAL_STATUS}, \
                     got {status} with body {body}"
                );
                assert_eq!(
                    error_code(&body),
                    INVALID_STATE,
                    "case {case:?} ({snapshot_case}, {asked}): expected {INVALID_STATE}, got \
                     {body}"
                );
                assert_eq!(
                    error_message(&body),
                    NOT_ARCHIVED_MESSAGE,
                    "case {case:?} ({snapshot_case}, {asked}): expected the sentence EC2 refuses \
                     a restore of a snapshot that was never archived with, got {body}"
                );

                // THE EFFECT IS ABSENT: the snapshot is still in the standard tier, carries no
                // restore expiry, and has no archive-or-restore action to describe.
                let tier = described(&router, case, snapshot_id, "storageTier").await;
                assert_eq!(
                    tier.as_deref(),
                    Some(SNAPSHOT_STORAGE_TIER_STANDARD),
                    "case {case:?} ({snapshot_case}, {asked}): the snapshot must still be in the \
                     standard tier, got {tier:?}"
                );
                let expiry = described(&router, case, snapshot_id, "restoreExpiryTime").await;
                assert_eq!(
                    expiry, None,
                    "case {case:?} ({snapshot_case}, {asked}): a snapshot no restore touched has \
                     no restore expiry, got {expiry:?}"
                );
                let rows = tier_status_rows(&router, case, snapshot_id).await;
                assert_eq!(
                    rows, 0,
                    "case {case:?} ({snapshot_case}, {asked}): a refused restore records no \
                     tiering action, got {rows} row(s)"
                );
            }
        }
    }
}

/// RULE 2 and RULE 4: a restore of an ARCHIVED snapshot is recorded, the clock carries it to
/// completion, both readers of the snapshot report the same action, and the snapshot it brought
/// back is archivable again while a second restore of it is refused.
#[tokio::test]
async fn a_permanent_restore_brings_an_archived_snapshot_back_under_the_clock() {
    for row in snapshot_cases() {
        let case = row.case;
        let (router, _engine) = super::ec2_query::emulator();
        let volume_id = create_volume(&router, case, row.size, row.encrypted).await;
        let snapshot_id = snapshot_of(&router, case, &volume_id, row.description).await;
        poll_until_completed(&router, case, &snapshot_id).await;
        archived_snapshot(&router, case, &snapshot_id).await;

        let (status, body) = restore(&router, &snapshot_id, &permanent()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: restoring an archived snapshot must succeed, got {status} with body \
             {body}"
        );
        assert_eq!(
            element(&body, "snapshotId").as_deref(),
            Some(snapshot_id.as_str()),
            "case {case:?}: the restore answers for the snapshot it was asked for, got {body}"
        );
        assert_eq!(
            element(&body, "isPermanentRestore").as_deref(),
            Some("true"),
            "case {case:?}: a restore asked for permanently is a permanent one, got {body}"
        );
        assert_eq!(
            element(&body, "restoreDuration"),
            None,
            "case {case:?}: a permanent restore has no restore period, got {body}"
        );
        let start_time = element(&body, "restoreStartTime")
            .unwrap_or_else(|| panic!("case {case:?}: no restoreStartTime in {body}"));
        assert!(
            as_timestamp(&start_time).is_some(),
            "case {case:?}: the restore start time must be a timestamp, got {start_time:?}"
        );

        // The action as it stands the moment the call answers: still running, nothing
        // transferred, and the snapshot still ARCHIVED — the clock has not brought it back yet.
        for (name, expected) in [
            (
                "lastTieringOperationStatus",
                TIERING_OPERATION_PERMANENT_RESTORE_IN_PROGRESS.to_string(),
            ),
            (
                "lastTieringProgress",
                TIERING_PROGRESS_IN_PROGRESS.to_string(),
            ),
            ("storageTier", SNAPSHOT_STORAGE_TIER_ARCHIVE.to_string()),
            ("lastTieringStartTime", start_time.clone()),
        ] {
            let seen = tier_status(&router, case, &snapshot_id, name).await;
            assert_eq!(
                seen.as_deref(),
                Some(expected.as_str()),
                "case {case:?}: the running restore's {name} must be {expected:?}, got {seen:?}"
            );
        }
        // The last ARCHIVE process of this snapshot still completed when it completed: the
        // restore does not unsay it.
        let archived_at = tier_status(&router, case, &snapshot_id, "archivalCompleteTime").await;
        assert!(
            archived_at.as_deref().and_then(as_timestamp).is_some(),
            "case {case:?}: the row must still report when the archival completed, got \
             {archived_at:?}"
        );

        // The move back is the CLOCK's. Once it has fallen due the snapshot is in the standard
        // tier, by both readers, and still carries no restore expiry: a permanent restore does
        // not run out.
        poll_until_tiering(
            &router,
            case,
            &snapshot_id,
            TIERING_OPERATION_PERMANENT_RESTORE_COMPLETED,
        )
        .await;
        for (reader, tier) in [
            (
                "DescribeSnapshotTierStatus",
                tier_status(&router, case, &snapshot_id, "storageTier").await,
            ),
            (
                "DescribeSnapshots",
                described(&router, case, &snapshot_id, "storageTier").await,
            ),
        ] {
            assert_eq!(
                tier.as_deref(),
                Some(SNAPSHOT_STORAGE_TIER_STANDARD),
                "case {case:?}: {reader} must report the restored snapshot in the standard tier, \
                 got {tier:?}"
            );
        }
        let progress = tier_status(&router, case, &snapshot_id, "lastTieringProgress").await;
        assert_eq!(
            progress.as_deref(),
            Some(TIERING_PROGRESS_COMPLETED.to_string().as_str()),
            "case {case:?}: a completed restore has moved all of the data, got {progress:?}"
        );
        let expiry = described(&router, case, &snapshot_id, "restoreExpiryTime").await;
        assert_eq!(
            expiry, None,
            "case {case:?}: a permanent restore reports no re-archive instant, got {expiry:?}"
        );

        // RULE 4: the snapshot is back, so restoring it again has nothing to restore — and
        // archiving it again is served, because the tier it is in is the outcome of its last
        // action rather than the fact that it has had one.
        let (status, body) = restore(&router, &snapshot_id, &permanent()).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (REFUSAL_STATUS, INVALID_STATE),
            "case {case:?}: a restore of a restored snapshot has nothing to restore, got {status} \
             with body {body}"
        );
        let (status, body) = op(
            &router,
            "ModifySnapshotTier",
            &[
                p("SnapshotId", &snapshot_id),
                p("StorageTier", TARGET_STORAGE_TIER),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a snapshot a restore brought back can be archived again, got \
             {status} with body {body}"
        );
    }
}

/// RULE 3: a temporary restore reports the period it was asked for and the instant the snapshot
/// is re-archived at, that period away from the restore's own start.
///
/// The rows are the restore periods: each published bound of the period Amazon EBS allows — 1 and
/// 180 days, per "Restore an archived snapshot" in the Amazon EBS User Guide — and one between
/// them. A period outside those bounds is refused, which the refusal table covers.
#[tokio::test]
async fn a_temporary_restore_reports_the_period_and_the_instant_it_runs_out() {
    for days in [1, 7, 180] {
        let case = format!("a temporary restore of {days} day(s)");
        let case = case.as_str();
        let (router, _engine) = super::ec2_query::emulator();
        let volume_id = create_volume(&router, case, 1, false).await;
        let snapshot_id = snapshot_of(&router, case, &volume_id, None).await;
        poll_until_completed(&router, case, &snapshot_id).await;
        archived_snapshot(&router, case, &snapshot_id).await;

        let (status, body) = restore(&router, &snapshot_id, &temporary(days)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: restoring an archived snapshot must succeed, got {status} with body \
             {body}"
        );
        assert_eq!(
            element(&body, "isPermanentRestore").as_deref(),
            Some("false"),
            "case {case:?}: a restore asked for a period is a temporary one, got {body}"
        );
        assert_eq!(
            element(&body, "restoreDuration").as_deref(),
            Some(days.to_string().as_str()),
            "case {case:?}: the receipt echoes the period the request asked for, got {body}"
        );
        let start_time = element(&body, "restoreStartTime")
            .unwrap_or_else(|| panic!("case {case:?}: no restoreStartTime in {body}"));
        let started = as_timestamp(&start_time)
            .unwrap_or_else(|| panic!("case {case:?}: {start_time:?} is no timestamp"));

        assert_eq!(
            tier_status(&router, case, &snapshot_id, "lastTieringOperationStatus")
                .await
                .as_deref(),
            Some(TIERING_OPERATION_TEMPORARY_RESTORE_IN_PROGRESS),
            "case {case:?}: the running action must be the temporary restore"
        );

        poll_until_tiering(
            &router,
            case,
            &snapshot_id,
            TIERING_OPERATION_TEMPORARY_RESTORE_COMPLETED,
        )
        .await;

        // Both readers report the one expiry, the period the request asked for after the restore
        // started.
        for (reader, reported) in [
            (
                "DescribeSnapshots",
                described(&router, case, &snapshot_id, "restoreExpiryTime").await,
            ),
            (
                "DescribeSnapshotTierStatus",
                tier_status(&router, case, &snapshot_id, "restoreExpiryTime").await,
            ),
        ] {
            let reported =
                reported.unwrap_or_else(|| panic!("case {case:?}: {reader} reported no expiry"));
            let expires = as_timestamp(&reported)
                .unwrap_or_else(|| panic!("case {case:?}: {reported:?} is no timestamp"));
            let period = expires - started;
            let asked = f64::from(days) * SECONDS_PER_DAY;
            assert!(
                (period - asked).abs() <= EXPIRY_SLACK_SECONDS,
                "case {case:?}: {reader} must report the re-archive {asked} seconds after the \
                 restore started, got {period} ({reported:?} against {start_time:?})"
            );
        }
        let tier = described(&router, case, &snapshot_id, "storageTier").await;
        assert_eq!(
            tier.as_deref(),
            Some(SNAPSHOT_STORAGE_TIER_STANDARD),
            "case {case:?}: a completed temporary restore leaves the snapshot usable, got {tier:?}"
        );

        // "Or MODIFIES the restore period or restore type for a snapshot that was previously
        // temporarily restored": the snapshot is in the standard tier, and a restore of it is
        // served all the same for as long as that temporary restore is in force.
        let (status, body) = restore(&router, &snapshot_id, &temporary(days)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: restating the period of a temporary restore must be served, got \
             {status} with body {body}"
        );
    }
}

/// RULE 5: a request the service cannot serve is refused with EC2's own code for what is wrong
/// with it, and nothing is recorded.
///
/// The rows differ along what makes it unservable: the id's form, an id the account holds
/// nothing for, both restore types at once, neither of them, a period below the unit it is
/// stated in, and a `DryRun` of a request that would otherwise have run.
#[tokio::test]
async fn an_unservable_restore_is_refused_with_the_ec2_code_for_it() {
    let case = "the refusal table";
    let (router, _engine) = super::ec2_query::emulator();
    let volume_id = create_volume(&router, case, 1, false).await;
    let archived = snapshot_of(&router, case, &volume_id, None).await;
    poll_until_completed(&router, case, &archived).await;
    archived_snapshot(&router, case, &archived).await;

    // (case, the snapshot the request names, the parameters beside it, the HTTP status, the
    // error code, and the sentence where the rule fixes one)
    let rows: Vec<RefusalRow> = vec![
        (
            "a value of no form EC2 issues",
            "not-a-snapshot-id".to_string(),
            permanent(),
            REFUSAL_STATUS,
            INVALID_SNAPSHOT_ID_MALFORMED,
            None,
        ),
        (
            "the all-zero placeholder, which no snapshot can hold",
            "snap-00000000000000000".to_string(),
            permanent(),
            REFUSAL_STATUS,
            INVALID_SNAPSHOT_ID_MALFORMED,
            None,
        ),
        (
            "a well-formed id the account holds no snapshot for",
            "snap-0123456789abcdef0".to_string(),
            permanent(),
            REFUSAL_STATUS,
            INVALID_SNAPSHOT_ID_NOT_FOUND,
            None,
        ),
        (
            "a permanent and a temporary restore at once",
            archived.clone(),
            {
                let mut params = permanent();
                params.extend(temporary(1));
                params
            },
            REFUSAL_STATUS,
            INVALID_PARAMETER_COMBINATION,
            Some(RESTORE_TYPE_MESSAGE.to_string()),
        ),
        (
            "neither a permanent nor a temporary restore",
            archived.clone(),
            Vec::new(),
            REFUSAL_STATUS,
            MISSING_PARAMETER,
            Some(RESTORE_TYPE_MESSAGE.to_string()),
        ),
        (
            "a permanent restore turned off, naming no period either",
            archived.clone(),
            vec![p("PermanentRestore", "false")],
            REFUSAL_STATUS,
            MISSING_PARAMETER,
            Some(RESTORE_TYPE_MESSAGE.to_string()),
        ),
        (
            "a restore period of no days at all",
            archived.clone(),
            temporary(0),
            REFUSAL_STATUS,
            INVALID_PARAMETER_VALUE,
            Some(out_of_range_message(0)),
        ),
        (
            "a restore period below zero",
            archived.clone(),
            temporary(-3),
            REFUSAL_STATUS,
            INVALID_PARAMETER_VALUE,
            Some(out_of_range_message(-3)),
        ),
        (
            "a restore period one day past the longest published",
            archived.clone(),
            temporary(181),
            REFUSAL_STATUS,
            INVALID_PARAMETER_VALUE,
            Some(out_of_range_message(181)),
        ),
        (
            // "If you have the required permissions, the error response is DryRunOperation"
            // (`DryRun`), which EC2 answers with the precondition-failed status every DryRun
            // probe of this service is answered with.
            "a probe of a restore that would have run",
            archived.clone(),
            {
                let mut params = permanent();
                params.push(p("DryRun", "true"));
                params
            },
            DRY_RUN_STATUS,
            DRY_RUN_OPERATION,
            None,
        ),
    ];

    for (row_case, snapshot_id, params, expected_status, expected, expected_message) in rows {
        let (status, body) = restore(&router, &snapshot_id, &params).await;
        assert_eq!(
            status, expected_status,
            "case {row_case:?}: expected HTTP {expected_status}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            expected,
            "case {row_case:?}: expected the code {expected:?}, got {body}"
        );
        if let Some(expected_message) = expected_message {
            assert_eq!(
                error_message(&body),
                expected_message,
                "case {row_case:?}: expected the sentence EC2 states this rule in, got {body}"
            );
        }
    }

    // Nothing above restored anything: the archived snapshot is still archived, and the action
    // the account has for it is still the archival.
    let tier = described(&router, case, &archived, "storageTier").await;
    assert_eq!(
        tier.as_deref(),
        Some(SNAPSHOT_STORAGE_TIER_ARCHIVE),
        "case {case:?}: the refused requests must have restored nothing, got {tier:?}"
    );
    let action = tier_status(&router, case, &archived, "lastTieringOperationStatus").await;
    assert_eq!(
        action.as_deref(),
        Some(TIERING_OPERATION_ARCHIVAL_COMPLETED),
        "case {case:?}: the refused requests must have recorded no restore, got {action:?}"
    );
}
