// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the `PresignedUrl` parameter of `CopySnapshot`, driven over the wire the
//! service actually speaks — `ec2Query`, through the crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test is: A `PresignedUrl` IS VALIDATED BEFORE THE COPY IS MINTED. "The
//! pre-signed URL that facilitates copying an encrypted snapshot. […] The PresignedUrl should use
//! the snapshot source endpoint" (`CopySnapshotRequest$PresignedUrl`) — an HTTP endpoint, so a
//! value that is not addressed with the `http` or `https` protocol is no presigned URL at all and
//! the call is refused with HTTP 400 `InvalidParameterValue` and EC2's fixed sentence for that
//! member, WITHOUT minting a snapshot or applying the request's tags anywhere. A value that IS
//! addressed with one of those two protocols, in any case, is accepted, as is a request that
//! carries no presigned URL at all — the member is optional, and a copy inside one Region needs
//! none.
//!
//! Each table row is a distinct input along what the rule generalises over: which protocol the
//! value carries (none at all, one that is not HTTP, each of the two that are), the case it is
//! spelled in, and whether the member is carried at all.

use std::time::{Duration, Instant};

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use ec2::state::{INVALID_PARAMETER_VALUE, SNAPSHOT_STATE_COMPLETED};

use super::ec2_query::{call, element, elements, error_code, error_message, filters, tag_specification};
use super::volume_lifecycle::{REGION, p, zone_name};

/// The HTTP status EC2 answers a refusal about the request with.
const REFUSAL_STATUS: u16 = 400;

/// EC2's sentence for a `PresignedUrl` that is not addressed with a protocol a presigned URL can
/// be fetched over. Spelled out here rather than imported from the crate under test, so a wrong
/// constant in the implementation cannot make this suite pass.
const PROTOCOL_MESSAGE: &str = "The protocol in PresignedUrl should be http or https";

/// The tag key every copy below asks for, so a copy that was minted can be found by it.
const MARKER_KEY: &str = "copy-snapshot-presigned-url-suite";

/// How long a poll waits for the source snapshot to hold all of its data before giving up.
/// Generous: what is under test is the validation, not how fast the host runs a transfer.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// One look inside that deadline, so the deadline costs many looks rather than one.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One `action` call signed for the Region this suite works in.
async fn op(router: &MultiServiceRouter, action: &str, params: &[(String, String)]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// A completed snapshot of a freshly created volume, which is the source every row copies.
async fn completed_source(router: &MultiServiceRouter, case: &str) -> String {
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
    let snapshot_id = element(&body, "snapshotId")
        .unwrap_or_else(|| panic!("case {case:?}: no snapshotId in {body}"));

    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, body) = op(
            router,
            "DescribeSnapshots",
            &[p("SnapshotId.1", &snapshot_id)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeSnapshots must report the source, got {status} with body {body}"
        );
        let state = element(&body, "status");
        if state.as_deref() == Some(SNAPSHOT_STATE_COMPLETED) {
            return snapshot_id;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the source must reach {SNAPSHOT_STATE_COMPLETED}, last saw {state:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One `CopySnapshot` of `source`, tagged with the suite's marker under `marker_value`, carrying
/// `presigned_url` when the row names one.
async fn copy(
    router: &MultiServiceRouter,
    source: &str,
    marker_value: &str,
    presigned_url: Option<&str>,
) -> (u16, String) {
    let mut params = vec![p("SourceRegion", REGION), p("SourceSnapshotId", source)];
    params.extend(tag_specification("snapshot", &[(MARKER_KEY, marker_value)]));
    if let Some(url) = presigned_url {
        params.push(p("PresignedUrl", url));
    }
    op(router, "CopySnapshot", &params).await
}

/// The ids of the snapshots the account holds that carry the suite's marker under `marker_value`.
async fn tagged_snapshots(router: &MultiServiceRouter, case: &str, marker_value: &str) -> Vec<String> {
    let marker = format!("tag:{MARKER_KEY}");
    let (status, body) = op(
        router,
        "DescribeSnapshots",
        &filters(&[(marker.as_str(), &[marker_value])]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeSnapshots must succeed, got {status} with body {body}"
    );
    elements(&body, "snapshotId")
}

/// RULE: a `PresignedUrl` whose protocol is not one a presigned URL can be fetched over is
/// refused before any copy is made, and the request's tags are applied to nothing.
///
/// The rows differ along what is wrong with the value: no protocol separator at all, a value that
/// is only a host and a path, an empty protocol, and three protocols that are not HTTP.
#[tokio::test]
async fn a_presigned_url_with_another_protocol_is_refused_before_a_copy_is_made() {
    let case = "the protocol table";
    let (router, _engine) = super::ec2_query::emulator();
    let source = completed_source(&router, case).await;
    let held_before = tagged_snapshots(&router, case, "refused").await;

    for (row, url) in [
        ("a value that is no URL at all", "not-a-valid-presigned-url"),
        (
            "a host and a path with no protocol",
            "ec2.us-west-2.amazonaws.com/?Action=CopySnapshot",
        ),
        ("an empty protocol", "://ec2.us-west-2.amazonaws.com/"),
        ("the FTP protocol", "ftp://ec2.us-west-2.amazonaws.com/"),
        (
            "an Amazon S3 URI",
            "s3://a-bucket/a-presigned-url-written-to-a-key",
        ),
        ("a local file", "file:///tmp/presigned-url"),
    ] {
        let (status, body) = copy(&router, &source, "refused", Some(url)).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {row:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_PARAMETER_VALUE,
            "case {row:?}: expected {INVALID_PARAMETER_VALUE}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            PROTOCOL_MESSAGE,
            "case {row:?}: expected the sentence EC2 refuses the member with, got {body}"
        );
        assert_eq!(
            element(&body, "snapshotId"),
            None,
            "case {row:?}: a refused copy answers no snapshot id, got {body}"
        );

        // THE EFFECT IS ABSENT: no snapshot carrying the request's tag exists, so neither the
        // copy nor its tags were ever written.
        let held = tagged_snapshots(&router, case, "refused").await;
        assert_eq!(
            held, held_before,
            "case {row:?}: a refused copy must mint no snapshot, got {held:?}"
        );
        assert!(
            held.is_empty(),
            "case {row:?}: the request's tags must be applied to nothing, got {held:?}"
        );
    }
}

/// RULE, the other half: a `PresignedUrl` that IS addressed with one of the two protocols — in
/// whichever case it is spelled, the protocol being case-insensitive — is accepted and the copy
/// is minted, as is a request that carries no presigned URL at all.
///
/// The rows differ along the protocol, its case, and whether the member is carried.
#[tokio::test]
async fn a_presigned_url_addressed_over_http_or_https_is_served() {
    for (row, url) in [
        ("no presigned URL at all", None),
        ("an empty presigned URL, which names none either", Some("")),
        (
            "an HTTPS endpoint",
            Some("https://ec2.us-west-2.amazonaws.com/?Action=CopySnapshot"),
        ),
        (
            "an HTTP endpoint",
            Some("http://ec2.us-west-2.amazonaws.com/?Action=CopySnapshot"),
        ),
        (
            "an HTTPS endpoint with the protocol in capitals",
            Some("HTTPS://EC2.US-WEST-2.AMAZONAWS.COM/?Action=CopySnapshot"),
        ),
    ] {
        let (router, _engine) = super::ec2_query::emulator();
        let source = completed_source(&router, row).await;

        let (status, body) = copy(&router, &source, "served", url).await;
        assert_eq!(
            status, 200,
            "case {row:?}: expected HTTP 200, got {status} with body {body}"
        );
        let copy_id = element(&body, "snapshotId")
            .unwrap_or_else(|| panic!("case {row:?}: no snapshotId in {body}"));
        assert_ne!(
            copy_id, source,
            "case {row:?}: a copy is a new snapshot, got the source's own id"
        );

        // The copy is READ BACK through the inventory, by the tag the request asked for.
        let held = tagged_snapshots(&router, row, "served").await;
        assert_eq!(
            held,
            vec![copy_id.clone()],
            "case {row:?}: the copy must be reported with the request's tag, got {held:?}"
        );
    }
}
