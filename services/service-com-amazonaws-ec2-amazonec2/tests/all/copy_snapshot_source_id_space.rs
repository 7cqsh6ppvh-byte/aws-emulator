// SPDX-License-Identifier: CC0-1.0

//! WHICH `SourceSnapshotId` a `CopySnapshot` may name, driven end to end over `ec2Query`
//! through the crate's shared [`super::ec2_query`] harness.
//!
//! RULE: the copy's source has to be a snapshot id of THIS ACCOUNT. The identifiers the
//! account has been issued are the ones its mint has counted, so a LONG-form identifier
//! above that count was handed to nothing and names no snapshot that could ever have
//! existed here: it is refused synchronously, 400 `InvalidParameterValue` with the
//! operation's one unreadable-source sentence, and nothing is stored. An identifier at or
//! below that count is one the account could hold or could have held — a snapshot of
//! another Region, or one it held and deleted — and this call resolves neither, so the copy
//! is ACCEPTED and its failure surfaces asynchronously, as the copy's own `error` state
//! carrying the cause.
//!
//! The rows span what the rule generalises over: how far above the count the identifier
//! sits (the next one the mint would issue, the shape a probe writes, the widest the form
//! holds), the SHORT id form, which carries no identifier to read against that count, and —
//! on the accepted side — an id the account really was issued and has since deleted, the
//! live snapshot itself, and an identifier inside the count that nothing holds. `DryRun` is
//! carried by one row of each side, because the flag reports what the request WOULD have
//! done and so cannot turn a refusal into a success.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use ec2::state::{SNAPSHOT_STATE_ERROR, SNAPSHOT_STATE_PENDING};

use super::ec2_query::{element, error_code, error_message};
use super::volume_lifecycle::{p, zone_name, REGION};

/// The sentence EC2 answers a `CopySnapshot` whose `SourceSnapshotId` it cannot read as a
/// snapshot id of this account. Written out here rather than imported, so the assertion
/// cannot agree with a constant that is wrong.
const UNREADABLE_SOURCE_MESSAGE: &str = "The specified snapshotId is invalid";

/// The `StateMessage` a copy whose source could not be resolved reports.
const MISSING_SOURCE_STATE_MESSAGE: &str = "Source snapshot is not found";

/// How long a poll keeps asking for a copy to settle out of `pending`. Generous: the move
/// is owed a transition span after the call, so a loaded host still settles inside it.
const SETTLE_BUDGET: std::time::Duration = std::time::Duration::from_secs(60);

/// How long a poll waits between asks.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(25);

/// One `action` call signed for the Region this suite works in.
async fn op(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    super::ec2_query::call(router, REGION, action, params).await
}

/// One snapshot of a fresh 1 GiB volume, through `CreateSnapshot` — so the id it answers is
/// one this account's mint really issued.
async fn issued_snapshot(router: &MultiServiceRouter, case: &str) -> String {
    let (status, body) = op(
        router,
        "CreateVolume",
        &[p("AvailabilityZone", zone_name(0)), p("Size", "1")],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: creating the source volume must answer 200, got {status} with {body}"
    );
    let volume_id = element(&body, "volumeId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateVolume reports the volume it minted"));

    let (status, body) = op(router, "CreateSnapshot", &[p("VolumeId", volume_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: creating the source snapshot must answer 200, got {status} with {body}"
    );
    element(&body, "snapshotId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateSnapshot reports the snapshot it minted"))
}

/// The `status` and `statusMessage` `DescribeSnapshots` reports for `snapshot_id`.
async fn reported_state(
    router: &MultiServiceRouter,
    case: &str,
    snapshot_id: &str,
) -> (String, String) {
    let (status, body) = op(
        router,
        "DescribeSnapshots",
        &[p("SnapshotId.1", snapshot_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeSnapshots for {snapshot_id} must answer 200, got {status} \
         with {body}"
    );
    let document = super::wire::document(case, &body);
    let items = super::wire::set_items(document.root_element(), "snapshotSet");
    assert_eq!(
        items.len(),
        1,
        "case {case:?}: exactly one snapshot is reported for {snapshot_id}, got {body}"
    );
    (
        super::wire::child_text(items[0], "status").unwrap_or_default(),
        super::wire::child_text(items[0], "statusMessage").unwrap_or_default(),
    )
}

/// The state `snapshot_id` settles in once it is out of `pending` — looked for until
/// [`SETTLE_BUDGET`] passes rather than waited out, so the answer is the one the service
/// settled on however fast the host runs.
async fn settled_state(
    router: &MultiServiceRouter,
    case: &str,
    snapshot_id: &str,
) -> (String, String) {
    let deadline = std::time::Instant::now() + SETTLE_BUDGET;
    loop {
        let reported = reported_state(router, case, snapshot_id).await;
        if reported.0 != SNAPSHOT_STATE_PENDING {
            return reported;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: {snapshot_id} must settle out of {SNAPSHOT_STATE_PENDING:?}, got \
             {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE, the refused side: an identifier above every one the account has been issued is
/// refused, and nothing is minted for it — `DryRun` included, since the flag reports what
/// the request would have done.
#[tokio::test]
async fn a_source_identifier_the_account_was_never_issued_is_refused() {
    let (router, engine) = super::ec2_query::emulator();
    // One snapshot the account really holds, so every row below is about the id the request
    // named rather than about an empty store — and it fixes where the mint's count stands.
    let held = issued_snapshot(&router, "the held snapshot").await;

    // (case, the source id, whether the row carries DryRun)
    let next_unissued = {
        let store = engine.state::<ec2::ComAmazonawsEc2Amazonec2State>();
        let counter = store.lock().id_counter;
        // The mint writes `<prefix>-{counter:017x}` and counts upwards, so the identifier
        // one above the count it has reached is the CLOSEST value it has handed to nothing.
        format!("snap-{:017x}", counter + 1)
    };
    let rows: [(&str, &str, bool); 5] = [
        (
            "the identifier the mint has not reached yet",
            next_unissued.as_str(),
            false,
        ),
        (
            "the identifier a probe writes",
            "snap-0123456789abcdef0",
            false,
        ),
        (
            "the widest identifier the long form holds",
            "snap-fffffffffffffffff",
            false,
        ),
        (
            "the identifier a probe writes, under DryRun",
            "snap-0123456789abcdef0",
            true,
        ),
        (
            "a value outside the id form altogether",
            "not-a-snapshot-id",
            false,
        ),
    ];

    for (case, source_snapshot_id, dry_run) in rows {
        let mut params = vec![
            p("SourceSnapshotId", source_snapshot_id),
            p("SourceRegion", REGION),
        ];
        if dry_run {
            params.push(p("DryRun", "true"));
        }
        let (status, body) = op(&router, "CopySnapshot", &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "InvalidParameterValue",
            "case {case:?}: expected InvalidParameterValue, got {body}"
        );
        assert_eq!(
            error_message(&body),
            UNREADABLE_SOURCE_MESSAGE,
            "case {case:?}: expected {UNREADABLE_SOURCE_MESSAGE:?}, got {:?}",
            error_message(&body)
        );
        assert!(
            !error_message(&body).contains(source_snapshot_id),
            "case {case:?}: the sentence names the member and not the value, got {:?}",
            error_message(&body)
        );
    }

    let stored = {
        let store = engine.state::<ec2::ComAmazonawsEc2Amazonec2State>();
        let guard = store.lock();
        guard.snapshots.keys().cloned().collect::<Vec<String>>()
    };
    assert_eq!(
        stored,
        vec![held],
        "no refused row may store a copy, got {stored:?}"
    );
}

/// RULE, the accepted side: an id the account was issued, or one the id form carries no
/// identifier for, is accepted — and a copy whose source does not resolve settles in
/// `error` carrying the cause rather than being refused.
#[tokio::test]
async fn a_source_the_account_could_hold_is_accepted_and_fails_asynchronously() {
    let (router, _engine) = super::ec2_query::emulator();
    let live = issued_snapshot(&router, "the live source").await;
    let deleted = issued_snapshot(&router, "the deleted source").await;
    let (status, body) = op(&router, "DeleteSnapshot", &[p("SnapshotId", &deleted)]).await;
    assert_eq!(
        status, 200,
        "deleting the source must answer 200, got {status} with {body}"
    );

    // (case, the source id, whether the copy must settle in error)
    let rows: Vec<(&str, String, bool)> = vec![
        ("the snapshot the account holds", live.clone(), false),
        (
            "an id the account was issued and has deleted",
            deleted.clone(),
            true,
        ),
        (
            // Inside the count the mint has reached, so it is an identifier the account
            // could have been issued, for whichever resource kind it was spent on.
            "an identifier inside the count that holds no snapshot",
            "snap-00000000000000001".to_string(),
            true,
        ),
        (
            // The short form carries no identifier to read against the count.
            "a short-form id naming no snapshot",
            "snap-1a2b3c4d".to_string(),
            true,
        ),
    ];

    for (case, source_snapshot_id, fails) in rows {
        let (status, body) = op(
            &router,
            "CopySnapshot",
            &[
                p("SourceSnapshotId", &source_snapshot_id),
                p("SourceRegion", REGION),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a source the account could hold is accepted, got {status} with \
             {body}"
        );
        let copy_id = element(&body, "snapshotId")
            .unwrap_or_else(|| panic!("case {case:?}: the copy reports its id, got {body}"));
        let (state, message) = settled_state(&router, case, &copy_id).await;
        if fails {
            assert_eq!(
                (state.as_str(), message.as_str()),
                (SNAPSHOT_STATE_ERROR, MISSING_SOURCE_STATE_MESSAGE),
                "case {case:?}: a copy whose source is not there settles in error carrying \
                 the cause, got {state:?} / {message:?}"
            );
        } else {
            assert_ne!(
                state.as_str(),
                SNAPSHOT_STATE_ERROR,
                "case {case:?}: a copy of a stored source must not fail, got {state:?} / \
                 {message:?}"
            );
        }
    }
}
