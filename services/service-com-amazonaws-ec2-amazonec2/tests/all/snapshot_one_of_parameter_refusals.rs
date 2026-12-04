// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the ONE-OF PARAMETER RULES of the EBS snapshot surface, driven over the
//! wire the service actually speaks — `ec2Query`, through the crate's shared
//! [`super::ec2_query`] harness.
//!
//! The rule under test is: WHERE A PAIR OF MEMBERS DOCUMENTS "one or the other, but not both",
//! BOTH VIOLATIONS ARE TOLD THAT WHOLE RULE IN EC2'S OWN SENTENCE FOR IT, and the CODE is what
//! tells them apart — a request naming NEITHER member is `MissingParameter`, and one naming BOTH
//! is the code EC2 answers that pair's combination with. The sentence is fixed text end to end:
//! nothing in it comes from the request, and it names the members as the model spells them.
//!
//! The pairs covered are the two this surface has:
//!
//! 1. `AvailabilityZones` / `AvailabilityZoneIds` of `EnableFastSnapshotRestores` and
//!    `DisableFastSnapshotRestores` — "either AvailabilityZone or AvailabilityZoneId must be
//!    specified in the request, but not both";
//! 2. `LockDuration` / `ExpirationDate` of `LockSnapshot` — "you must specify either this
//!    parameter or LockDuration, but not both".
//!
//! Each table row is a distinct input along what the rule generalises over: which operation of
//! the pair's surface the request is made to, and which half of the rule it breaks. A refused
//! request also has to leave the account as it was, which every row checks.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use ec2::state::{
    INVALID_PARAMETER_COMBINATION, LOCK_MODE_GOVERNANCE, MISSING_PARAMETER,
};

use super::ec2_query::{call, element, elements, error_code, error_message, indexed};
use super::volume_lifecycle::{REGION, p, zone_id, zone_name};

/// One request's form parameters, as the ec2Query harness takes them.
type Params = Vec<(String, String)>;

/// The HTTP status EC2 answers a refusal about the request with.
const REFUSAL_STATUS: u16 = 400;

/// EC2's sentence for a fast snapshot restore request that does not name its zones by exactly one
/// of the two identifiers. Spelled out here rather than imported from the crate under test, so a
/// wrong constant in the implementation cannot make this suite pass.
const ZONE_FORM_MESSAGE: &str =
    "AvailabilityZone or AvailabilityZoneId must be specified in the request, but not both.";

/// EC2's sentence for a `LockSnapshot` that does not fix the lock's end with exactly one of the
/// two members that can fix it, spelled out here for the same reason.
const LOCK_SPAN_MESSAGE: &str =
    "You must specify either ExpirationDate or LockDuration in the request, but not both.";

/// The code EC2 answers a `LockSnapshot` it cannot serve as asked: the lock parameters say two
/// things at once, which is the request rather than one parameter's value.
const INVALID_REQUEST: &str = "InvalidRequest";

/// One `action` call signed for the Region this suite works in.
async fn op(router: &MultiServiceRouter, action: &str, params: &[(String, String)]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// A snapshot of a freshly created volume, which the rows name as their subject.
async fn a_snapshot(router: &MultiServiceRouter, case: &str) -> String {
    let (status, body) = op(
        router,
        "CreateVolume",
        &[p("AvailabilityZone", zone_name(0)), p("Size", "1")],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateVolume must succeed, got {status} with body {body}"
    );
    let volume_id =
        element(&body, "volumeId").unwrap_or_else(|| panic!("case {case:?}: no volumeId in {body}"));
    let (status, body) = op(router, "CreateSnapshot", &[p("VolumeId", &volume_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSnapshot must succeed, got {status} with body {body}"
    );
    element(&body, "snapshotId").unwrap_or_else(|| panic!("case {case:?}: no snapshotId in {body}"))
}

/// RULE, on the pair the fast snapshot restore calls share: a request naming neither zone form
/// and one naming both are both told the whole rule, and nothing is enabled or disabled.
#[tokio::test]
async fn a_fast_snapshot_restore_request_is_told_the_whole_zone_form_rule() {
    let case = "the zone form table";
    let (router, _engine) = super::ec2_query::emulator();
    let snapshot_id = a_snapshot(&router, case).await;
    let snapshot = indexed("SourceSnapshotId", &[snapshot_id.as_str()]);
    let zone = indexed("AvailabilityZone", &[zone_name(0).as_str()]);
    let zone_id_value = zone_id(0);
    let zone_id = indexed("AvailabilityZoneId", &[zone_id_value.as_str()]);

    // (case, the action, the parameters, the error code)
    let mut rows: Vec<(String, &str, Params, &str)> = Vec::new();
    for action in ["EnableFastSnapshotRestores", "DisableFastSnapshotRestores"] {
        rows.push((
            format!("{action} naming neither zone form"),
            action,
            snapshot.clone(),
            MISSING_PARAMETER,
        ));
        let mut both = snapshot.clone();
        both.extend(zone.clone());
        both.extend(zone_id.clone());
        rows.push((
            format!("{action} naming both zone forms"),
            action,
            both,
            INVALID_PARAMETER_COMBINATION,
        ));
    }

    for (row, action, params, expected) in rows {
        let (status, body) = op(&router, action, &params).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {row:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            expected,
            "case {row:?}: expected the code {expected:?}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            ZONE_FORM_MESSAGE,
            "case {row:?}: expected the sentence EC2 states this rule in, got {body}"
        );
    }

    // Nothing above enabled or disabled anything: a refused request wrote no pair.
    let (status, body) = op(&router, "DescribeFastSnapshotRestores", &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeFastSnapshotRestores must succeed, got {status} with body {body}"
    );
    let reported = elements(&body, "snapshotId");
    assert!(
        reported.is_empty(),
        "case {case:?}: the refused requests must have left the account with no fast snapshot \
         restore, got {reported:?}"
    );
}

/// RULE, on the pair `LockSnapshot` fixes a lock's end with: a request naming both members and
/// one naming neither are both told the whole rule — the first as a request EC2 cannot serve as
/// asked, the second as a missing parameter — and nothing is locked.
#[tokio::test]
async fn a_lock_is_told_the_whole_rule_about_the_span_it_names() {
    let case = "the lock span table";
    let (router, _engine) = super::ec2_query::emulator();
    let snapshot_id = a_snapshot(&router, case).await;
    let future = "2099-01-01T00:00:00Z";

    // (case, the parameters beside the snapshot and the mode, the error code)
    let rows: Vec<(&str, Params, &str)> = vec![
        (
            "a lock naming both a duration and an expiration date",
            vec![p("LockDuration", "1"), p("ExpirationDate", future)],
            INVALID_REQUEST,
        ),
        (
            "a lock naming neither a duration nor an expiration date",
            Vec::new(),
            MISSING_PARAMETER,
        ),
    ];

    for (row, extra, expected) in rows {
        let mut params = vec![
            p("SnapshotId", &snapshot_id),
            p("LockMode", LOCK_MODE_GOVERNANCE),
        ];
        params.extend(extra);
        let (status, body) = op(&router, "LockSnapshot", &params).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {row:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            expected,
            "case {row:?}: expected the code {expected:?}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            LOCK_SPAN_MESSAGE,
            "case {row:?}: expected the sentence EC2 states this rule in, got {body}"
        );
    }

    // Nothing above locked anything, so the snapshot is still deletable — which is what a lock
    // would have stopped.
    let (status, body) = op(&router, "DescribeLockedSnapshots", &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeLockedSnapshots must succeed, got {status} with body {body}"
    );
    let locked = elements(&body, "snapshotId");
    assert!(
        locked.is_empty(),
        "case {case:?}: the refused locks must have locked nothing, got {locked:?}"
    );
    let (status, body) = op(&router, "DeleteSnapshot", &[p("SnapshotId", &snapshot_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: a snapshot no lock holds can be deleted, got {status} with body {body}"
    );
}
