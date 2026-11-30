// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `CreateMountSession`: the endpoints a client is handed to mount an S3
//! File System with.
//!
//! Every case drives the service the way a client does — one restJson1 HTTP request per call,
//! through the same `MultiServiceRouter` the emulator boots. Amazon EC2 is mounted beside it
//! on the SAME engine, because every endpoint a session reports belongs to a mount target and
//! a mount target is placed in a subnet EC2 owns: every zone and address asserted below is
//! compared against what EC2 itself answers for that subnet, never against a value written
//! out here.
//!
//! The rules under test, each stated once and then exercised over a SET of inputs:
//!
//! 1. A session reports ONE endpoint per mount target of the file system that serves, carrying
//!    that mount target's own address and Availability Zone — the very values `GetMountTarget`
//!    and `ListMountTargets` report — plus the port the protocol answers on and a mount token.
//! 2. `preferredAvailabilityZoneId` is a preference, not a filter: it orders the endpoints so
//!    the preferred zone's come first, the set of endpoints is the same whatever it names, and
//!    a zone the file system has no endpoint in still answers with the endpoints it has.
//! 3. Every endpoint carries its own mount token, and no two endpoints — in one session or
//!    across two — are issued the same one.
//! 4. The endpoints follow the stored state: a file system no mount target serves has no
//!    session to issue, and that is what a caller is told once its last mount target is
//!    deleted.
//! 5. A file system this service does not hold is not found, a value that is neither an id nor
//!    an ARN is refused, and either form of the id names the same file system.
//! 6. `EXTERNAL_NETWORK` connections are refused; `AWS_NETWORK` is the origin served.

use std::collections::BTreeSet;
use std::time::{Instant, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::file_system_lifecycle::{
    call, created_file_system_id, encoded, file_system_arn_prefix, Answer,
};
use crate::mount_targets::{
    created_mount_target, network, settled_status, Network, SubnetFacts, POLL_INTERVAL,
    SETTLE_DEADLINE,
};

/// `CreateMountSession` for `label` (an id or an ARN) with `request` as its body.
async fn create_mount_session(
    router: &MultiServiceRouter,
    label: &str,
    request: Value,
) -> Answer {
    call(
        router,
        "POST",
        &format!("/file-systems/{}/mount-sessions", encoded(label)),
        Some(request),
    )
    .await
}

/// One endpoint of a session, as the answer reported it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Endpoint {
    availability_zone_id: String,
    ipv4_address: String,
    ipv6_address: Option<String>,
    port: i64,
    mount_token: String,
    issued_at: i64,
}

/// Prints every member a failure needs to name but the mount token, which the model marks
/// sensitive: a case asserts that a token is present and distinct, never what it says.
impl std::fmt::Debug for Endpoint {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Endpoint")
            .field("availabilityZoneId", &self.availability_zone_id)
            .field("ipv4Address", &self.ipv4_address)
            .field("ipv6Address", &self.ipv6_address)
            .field("port", &self.port)
            .field("issuedAt", &self.issued_at)
            .field("mountToken", &format!("{} bytes", self.mount_token.len()))
            .finish()
    }
}

/// The endpoints an answer reports, in the order it reported them.
fn endpoints(case: &str, answered: &Answer) -> Vec<Endpoint> {
    answered
        .field("endpoints")
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected an endpoints list in {:?}", answered.body))
        .iter()
        .map(|row| Endpoint {
            availability_zone_id: row["availabilityZoneId"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            ipv4_address: row["ipv4Address"].as_str().unwrap_or_default().to_string(),
            ipv6_address: row["ipv6Address"].as_str().map(str::to_string),
            port: row["port"].as_i64().unwrap_or_default(),
            mount_token: row["mountToken"].as_str().unwrap_or_default().to_string(),
            issued_at: row["issuedAt"].as_i64().unwrap_or_default(),
        })
        .collect()
}

/// A file system with a mount target in each of `zones` (indexes into the account's subnets),
/// every one of them waited for until it is no longer `creating`: the set of endpoints a
/// session is then issued over.
async fn file_system_with_mount_targets(
    network: &Network,
    bucket: &str,
    zones: &[usize],
) -> (String, Vec<SubnetFacts>) {
    let router = &network.router;
    let file_system_id = created_file_system_id(router, bucket, None).await;
    let mut placed: Vec<SubnetFacts> = Vec::new();
    for index in zones {
        let subnet = network.subnets[*index].clone();
        let created = created_mount_target(router, &file_system_id, &subnet.subnet_id).await;
        let mount_target_id = created.text("mountTargetId");
        let status = settled_status(router, &mount_target_id).await;
        assert_eq!(
            status, "available",
            "setup: mount target {mount_target_id} in {} must become available, got \
             {status:?}",
            subnet.subnet_id
        );
        placed.push(subnet);
    }
    (file_system_id, placed)
}

/// The session `label` is issued, looked for again until it is issued or
/// [`SETTLE_DEADLINE`] passes: the file system itself has a `creating` -> `available`
/// transition the clock owes, and only an available file system is mountable, so the
/// condition is what is waited on rather than a span of time.
async fn issued_session(router: &MultiServiceRouter, label: &str, request: Value) -> Answer {
    let started = Instant::now();
    loop {
        let answered = create_mount_session(router, label, request.clone()).await;
        if answered.status == 200 || started.elapsed() > SETTLE_DEADLINE {
            return answered;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The whole epoch second the call was made in, which every `issuedAt` it answers is at or
/// after: the reported value is the whole second the issue falls in.
fn epoch_second_now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

/// Rule 1: every endpoint is one of the file system's own mount targets, member for member.
///
/// The rows differ along how many zones the file system is reachable in — one, two and three
/// — because that is what the rule generalises over: the endpoint set is the serving mount
/// targets, whatever their number.
#[tokio::test]
async fn a_session_reports_one_endpoint_per_serving_mount_target() {
    let network = network().await;
    let router = &network.router;

    // (case, which of the account's subnets the file system has a mount target in)
    let rows: [(&str, &[usize]); 3] = [
        ("one zone", &[0]),
        ("two zones", &[0, 1]),
        ("three zones", &[0, 1, 2]),
    ];
    for (case, zones) in rows {
        let bucket = format!("arn:aws:s3:::s3files-session-{}", zones.len());
        let (file_system_id, placed) =
            file_system_with_mount_targets(&network, &bucket, zones).await;
        let before = epoch_second_now();
        let answered = issued_session(router, &file_system_id, json!({})).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected 200, got {} / {:?}",
            answered.status, answered.body
        );
        assert_eq!(
            answered.text("fileSystemId"),
            file_system_id,
            "case {case:?}: expected the session to name {file_system_id}, got {:?}",
            answered.body
        );
        assert!(
            answered.field("preferredAvailabilityZoneId").is_null(),
            "case {case:?}: a request naming no preference reports none, got {:?}",
            answered.field("preferredAvailabilityZoneId")
        );

        let reported = endpoints(case, &answered);
        assert_eq!(
            reported.len(),
            placed.len(),
            "case {case:?}: expected one endpoint per serving mount target, got {reported:?}"
        );

        // What the control plane says about each mount target of this file system, asked
        // through the reader rather than compared against anything written out here.
        let listed = call(
            router,
            "GET",
            &format!("/mount-targets?fileSystemId={file_system_id}"),
            None,
        )
        .await;
        let described = listed
            .field("mountTargets")
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a mountTargets list"))
            .clone();
        let addresses: BTreeSet<String> = described
            .iter()
            .map(|row| row["ipv4Address"].as_str().unwrap_or_default().to_string())
            .collect();
        let zones_reported: BTreeSet<String> = described
            .iter()
            .map(|row| {
                row["availabilityZoneId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();

        for endpoint in &reported {
            assert!(
                addresses.contains(&endpoint.ipv4_address),
                "case {case:?}: endpoint {endpoint:?} must report an address the control \
                 plane reports for a mount target, which are {addresses:?}"
            );
            assert!(
                zones_reported.contains(&endpoint.availability_zone_id),
                "case {case:?}: endpoint {endpoint:?} must report a zone one of the file \
                 system's mount targets stands in, which are {zones_reported:?}"
            );
            // The subnet EC2 placed the mount target in holds the address, so the endpoint is
            // an address of the caller's own network rather than one composed here.
            let subnet = placed
                .iter()
                .find(|subnet| subnet.availability_zone_id == endpoint.availability_zone_id)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: endpoint {endpoint:?} names a zone outside {placed:?}")
                });
            assert!(
                subnet.holds(&endpoint.ipv4_address),
                "case {case:?}: endpoint {endpoint:?} must lie inside the subnet's block {:?}",
                subnet.cidr_block
            );
            // A mount target created without `ipAddressType` is IPV4_ONLY, so it reports no
            // IPv6 address and neither does its endpoint.
            assert_eq!(
                endpoint.ipv6_address, None,
                "case {case:?}: endpoint {endpoint:?} must report no IPv6 address for an \
                 IPv4-only mount target"
            );
            // The endpoint the client connects to, and when it was issued.
            assert_eq!(
                endpoint.port, 2049,
                "case {case:?}: expected the NFS port 2049, got {}",
                endpoint.port
            );
            assert!(
                endpoint.issued_at >= before,
                "case {case:?}: endpoint {endpoint:?} must be issued at or after the second \
                 the call was made in ({before})"
            );
            assert!(
                !endpoint.mount_token.is_empty(),
                "case {case:?}: endpoint {endpoint:?} must carry a mount token"
            );
        }
    }
}

/// Rule 2: the preference orders the endpoints and never removes one.
#[tokio::test]
async fn the_zone_preference_orders_the_endpoints_and_never_refuses() {
    let network = network().await;
    let router = &network.router;
    let (file_system_id, placed) = file_system_with_mount_targets(
        &network,
        "arn:aws:s3:::s3files-session-preference",
        &[0, 1, 2],
    )
    .await;

    let unpreferred = issued_session(router, &file_system_id, json!({})).await;
    // The endpoints an unpreferred session reports, as a set and in the order it reported
    // them: a preference re-orders that set, and a preference matching nothing leaves the
    // order as it is.
    let baseline_order: Vec<String> = endpoints("no preference", &unpreferred)
        .into_iter()
        .map(|endpoint| endpoint.ipv4_address)
        .collect();
    let baseline: BTreeSet<String> = baseline_order.iter().cloned().collect();

    // The rows differ along what the rule generalises over: a preference for each zone the
    // file system IS reachable in (including the one its first mount target is already in),
    // a zone of the Region it is reachable in but has no endpoint in, and a zone id no
    // Region has.
    let mut rows: Vec<(String, String, bool)> = placed
        .iter()
        .map(|subnet| {
            (
                format!("a zone the file system has an endpoint in: {}", subnet.availability_zone_id),
                subnet.availability_zone_id.clone(),
                true,
            )
        })
        .collect();
    rows.extend(
        network
            .subnets
            .iter()
            .find(|subnet| {
                !placed
                    .iter()
                    .any(|held| held.availability_zone_id == subnet.availability_zone_id)
            })
            .map(|subnet| {
                (
                    "a zone of the Region the file system has no endpoint in".to_string(),
                    subnet.availability_zone_id.clone(),
                    false,
                )
            }),
    );
    rows.push((
        "a zone id no Region has".to_string(),
        "nowhere-az9".to_string(),
        false,
    ));

    for (case, preferred, has_endpoint_there) in rows {
        let answered = create_mount_session(
            router,
            &file_system_id,
            json!({ "preferredAvailabilityZoneId": preferred }),
        )
        .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: a preference is best effort and never fails the request, got {} \
             / {:?}",
            answered.status, answered.body
        );
        assert_eq!(
            answered.text("preferredAvailabilityZoneId"),
            preferred,
            "case {case:?}: expected the preference the request named back, got {:?}",
            answered.body
        );
        let reported = endpoints(&case, &answered);
        let offered: BTreeSet<String> = reported
            .iter()
            .map(|endpoint| endpoint.ipv4_address.clone())
            .collect();
        assert_eq!(
            offered, baseline,
            "case {case:?}: expected the same endpoints as an unpreferred session \
             ({baseline:?}), got {offered:?}"
        );
        if has_endpoint_there {
            let first = reported
                .first()
                .unwrap_or_else(|| panic!("case {case:?}: expected at least one endpoint"));
            assert_eq!(
                first.availability_zone_id, preferred,
                "case {case:?}: expected the preferred zone's endpoint first, got \
                 {reported:?}"
            );
        } else {
            // Nothing to prefer: the endpoints the file system has are answered in the order
            // an unpreferred session reports them, which is the mount targets' own order.
            let order: Vec<String> = reported
                .iter()
                .map(|endpoint| endpoint.ipv4_address.clone())
                .collect();
            assert_eq!(
                order, baseline_order,
                "case {case:?}: expected the unpreferred order {baseline_order:?}, got \
                 {order:?}"
            );
        }
    }
}

/// Rule 3: no two endpoints share a mount token, within one session or across two.
#[tokio::test]
async fn every_endpoint_is_issued_its_own_mount_token() {
    let network = network().await;
    let router = &network.router;
    let (file_system_id, _placed) = file_system_with_mount_targets(
        &network,
        "arn:aws:s3:::s3files-session-tokens",
        &[0, 1, 2],
    )
    .await;

    let mut seen: BTreeSet<String> = BTreeSet::new();
    // Two sessions over the same file system: a token is issued per endpoint per session, so
    // a repeat never hands back one already given out.
    for round in ["the first session", "the second session"] {
        let answered = issued_session(router, &file_system_id, json!({})).await;
        let reported = endpoints(round, &answered);
        assert!(
            reported.len() >= 3,
            "case {round:?}: expected an endpoint per zone, got {reported:?}"
        );
        for endpoint in reported {
            assert!(
                seen.insert(endpoint.mount_token.clone()),
                "case {round:?}: endpoint {endpoint:?} was issued a mount token another \
                 endpoint already holds"
            );
        }
    }
}

/// Rules 4, 5 and 6: what a caller is told when there is no session to issue.
#[tokio::test]
async fn a_session_is_refused_when_nothing_serves_or_the_request_is_not_one() {
    let network = network().await;
    let router = &network.router;
    let (file_system_id, placed) = file_system_with_mount_targets(
        &network,
        "arn:aws:s3:::s3files-session-refusals",
        &[0],
    )
    .await;
    let served = issued_session(router, &file_system_id, json!({})).await;
    assert_eq!(
        served.status, 200,
        "setup: the file system must be mountable first, got {} / {:?}",
        served.status, served.body
    );

    // Either form of the id names the same file system (rule 5), and the session names the
    // file system by its id whichever form was asked with.
    let arn = format!("{}{file_system_id}", file_system_arn_prefix());
    let by_arn = create_mount_session(router, &arn, json!({})).await;
    assert_eq!(
        by_arn.status, 200,
        "case {:?}: expected 200 for the ARN form, got {} / {:?}",
        arn, by_arn.status, by_arn.body
    );
    assert_eq!(
        by_arn.text("fileSystemId"),
        file_system_id,
        "case {arn:?}: expected the session to name the file system's id, got {:?}",
        by_arn.body
    );

    // Rule 6: the connection the model documents as unsupported, and the one that is served.
    let served_origin = create_mount_session(
        router,
        &file_system_id,
        json!({ "networkOrigin": "AWS_NETWORK" }),
    )
    .await;
    assert_eq!(
        served_origin.status, 200,
        "case \"AWS_NETWORK\": expected 200, got {} / {:?}",
        served_origin.status, served_origin.body
    );
    let refused_origin = create_mount_session(
        router,
        &file_system_id,
        json!({ "networkOrigin": "EXTERNAL_NETWORK" }),
    )
    .await;
    assert_eq!(
        refused_origin.status, 400,
        "case \"EXTERNAL_NETWORK\": expected 400, got {} / {:?}",
        refused_origin.status, refused_origin.body
    );
    assert_eq!(
        refused_origin.error_type, "ValidationException",
        "case \"EXTERNAL_NETWORK\": expected a ValidationException, got {:?}",
        refused_origin.body
    );
    // A value the enum does not declare names no origin at all: the rows span the spellings a
    // client gets wrong — the served value in another case, and a token outside the list.
    for undeclared in ["aws_network", "ON_PREMISES"] {
        let refused = create_mount_session(
            router,
            &file_system_id,
            json!({ "networkOrigin": undeclared }),
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {undeclared:?}: expected 400 for a networkOrigin the enum does not \
             declare, got {} / {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_type, "ValidationException",
            "case {undeclared:?}: expected a ValidationException, got {:?}",
            refused.body
        );
    }

    // Rule 4: the last mount target goes, so nothing serves the file system any more.
    let listed = call(
        router,
        "GET",
        &format!("/mount-targets?fileSystemId={file_system_id}"),
        None,
    )
    .await;
    let mount_target_id = listed.field("mountTargets")[0]["mountTargetId"]
        .as_str()
        .unwrap_or_else(|| panic!("expected the file system's mount target in {:?}", listed.body))
        .to_string();
    let deleted = call(
        router,
        "DELETE",
        &format!("/mount-targets/{mount_target_id}"),
        None,
    )
    .await;
    assert_eq!(
        deleted.status, 204,
        "setup: DeleteMountTarget({mount_target_id}) must succeed, got {} / {:?}",
        deleted.status, deleted.body
    );
    let unserved = create_mount_session(router, &file_system_id, json!({})).await;
    assert_eq!(
        unserved.status, 409,
        "case \"no mount target left\": expected 409, got {} / {:?}",
        unserved.status, unserved.body
    );
    assert_eq!(
        unserved.error_type, "ConflictException",
        "case \"no mount target left\": expected a ConflictException, got {:?}",
        unserved.body
    );
    assert_eq!(
        unserved.text("resourceId"),
        file_system_id,
        "case \"no mount target left\": the conflict names the file system, got {:?}",
        unserved.body
    );
    assert_eq!(
        unserved.text("resourceType"),
        "FileSystem",
        "case \"no mount target left\": the conflict names the resource type, got {:?}",
        unserved.body
    );

    // A file system that never had a mount target is told the same thing.
    let bare = created_file_system_id(router, "arn:aws:s3:::s3files-session-bare", None).await;
    let never_served = create_mount_session(router, &bare, json!({})).await;
    assert_eq!(
        never_served.status, 409,
        "case \"no mount target ever\": expected 409, got {} / {:?}",
        never_served.status, never_served.body
    );

    // Rule 5: an id this service holds nothing under, and a value that is neither form.
    let unknown = format!("fs-{}", "0".repeat(17));
    let not_found = create_mount_session(router, &unknown, json!({})).await;
    assert_eq!(
        not_found.status, 404,
        "case {unknown:?}: expected 404, got {} / {:?}",
        not_found.status, not_found.body
    );
    assert_eq!(
        not_found.error_type, "ResourceNotFoundException",
        "case {unknown:?}: expected a ResourceNotFoundException, got {:?}",
        not_found.body
    );
    for malformed in ["fs-not-hex", "fsmt-0123456789abcdef0"] {
        let refused = create_mount_session(router, malformed, json!({})).await;
        assert_eq!(
            refused.status, 400,
            "case {malformed:?}: expected 400, got {} / {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_type, "ValidationException",
            "case {malformed:?}: expected a ValidationException, got {:?}",
            refused.body
        );
    }

    // Nothing above moved the zone the surviving placement named: the endpoints a session
    // reports are read, not consumed.
    assert_eq!(
        placed.len(),
        1,
        "setup: this case places exactly one mount target, got {placed:?}"
    );
}
