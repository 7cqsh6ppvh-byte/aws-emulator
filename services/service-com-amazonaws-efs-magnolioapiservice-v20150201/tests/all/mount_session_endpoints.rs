// SPDX-License-Identifier: CC0-1.0

//! `CreateMountSession`: the endpoints a client is handed to mount a file system with.
//!
//! RULE under test: a mount session of an `available` file system reports ONE endpoint per
//! mount target of that file system whose address is serving — the address the control
//! plane reports for it, the port the file system's NFS server answers on, the Availability
//! Zone that mount target resides in, and a mount token of its own — narrowed to the
//! preferred Availability Zone when that zone has such a mount target and left unnarrowed
//! when it has none ("This preference is best effort: if Amazon EFS can't provide an
//! endpoint in the preferred Availability Zone, it returns endpoints in another Availability
//! Zone instead of failing the request"). A file system this account does not hold, one
//! whose lifecycle state is not `available`, a network origin that is not supported and a
//! preferred zone outside the file system's Region are refused with the modelled error for
//! each.
//!
//! Nothing here is written out for one recorded call: every address, zone id and VPC a row
//! names is read back from the control plane's own reads (`DescribeMountTargets`) or from
//! Amazon EC2, the owner of the subnets the mount targets are placed in, and the rows span
//! what the rule generalises over — how many zones the file system is served in, which zone
//! is preferred (one that has a mount target, one of the Region that has none, one of
//! another Region, a value that is no zone id at all), which network origin is asked for,
//! which form the `FileSystemId` takes (a bare id and an ARN) and which lifecycle state the
//! file system is in.

use std::collections::BTreeSet;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_efs_magnolioapiservice_v20150201::state;

use crate::harness::{Emulator, SubnetFacts};

/// How long a poll loop waits before looking again, and the generous deadline it gives the
/// condition it polls. The deadline bounds nothing a case measures: it only turns a
/// transition that never comes into a failure instead of a hang.
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const DEADLINE: Duration = Duration::from_secs(60);

/// One mount target of the file system, as the control plane reports it once it is
/// `available` — which is the instant its address serves.
#[derive(Debug, Clone)]
struct ServingMountTarget {
    mount_target_id: String,
    address: String,
    availability_zone_id: String,
    vpc_id: String,
}

/// Create one mount target of `file_system_id` in `subnet` and look again through
/// `DescribeMountTargets` until it reports `available`, answering what that read reported.
async fn serving_mount_target(
    emulator: &Emulator,
    file_system_id: &str,
    subnet: &SubnetFacts,
) -> ServingMountTarget {
    let created = emulator
        .create_mount_target(json!({
            "FileSystemId": file_system_id,
            "SubnetId": subnet.subnet_id,
        }))
        .await;
    assert_eq!(
        created.status, 200,
        "CreateMountTarget in {} must be served, got {} {:?}",
        subnet.subnet_id, created.status, created.body
    );
    let mount_target_id = created.string("MountTargetId");
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = emulator
            .describe_mount_targets(&format!("MountTargetId={mount_target_id}"))
            .await;
        let reported = &described.get("MountTargets")[0];
        if reported["LifeCycleState"].as_str() == Some("available") {
            return ServingMountTarget {
                mount_target_id,
                address: reported["IpAddress"].as_str().unwrap_or_default().to_string(),
                availability_zone_id: reported["AvailabilityZoneId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                vpc_id: reported["VpcId"].as_str().unwrap_or_default().to_string(),
            };
        }
        assert!(
            Instant::now() < deadline,
            "mount target {mount_target_id} never reached available, last read {:?}",
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One endpoint as a row compares it: the Availability Zone it is in, the address it is
/// reached at and the port it answers on.
type Endpoint = (String, String, i64);

/// One row of the session table below: the case, the `FileSystemId` the request names, the
/// request body, and the endpoints the reply must report.
type SessionRow = (&'static str, String, Value, Vec<Endpoint>);

/// The endpoints one reply reports, reduced to what a row compares: the zone, the address
/// and the port of each, in the order the reply lists them.
fn reported_endpoints(endpoints: &Value) -> Vec<Endpoint> {
    endpoints
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|endpoint| {
            (
                endpoint["AvailabilityZoneId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                endpoint["Ipv4Address"].as_str().unwrap_or_default().to_string(),
                endpoint["Port"].as_i64().unwrap_or_default(),
            )
        })
        .collect()
}

/// RULE: the endpoints of a mount session are the serving mount targets of the file system,
/// each reported at the address and in the zone the control plane reports for it and at the
/// port its NFS server answers on, narrowed to the preferred zone only when that zone has
/// one; every endpoint carries a mount token no other endpoint of any session carries.
#[tokio::test]
async fn a_mount_session_reports_one_endpoint_per_serving_mount_target() {
    let emulator = Emulator::new();
    let subnets = emulator.account_subnets().await;
    let [first, second, third] = match subnets.as_slice() {
        [first, second, third, ..] => [first.clone(), second.clone(), third.clone()],
        other => panic!("the account must have subnets in at least three zones, got {other:?}"),
    };
    let file_system = emulator.available_file_system("mount-session-endpoints").await;
    let served_first = serving_mount_target(&emulator, &file_system, &first).await;
    let served_second = serving_mount_target(&emulator, &file_system, &second).await;
    // The endpoint each zone's mount target must be reported as: its own address, its own
    // zone, and the port Amazon EFS's NFS server answers on ("you need to allow inbound
    // traffic on TCP port 2049", Amazon EFS User Guide, "Creating security groups").
    let port = i64::from(state::NFS_PORT);
    let endpoint_of = |served: &ServingMountTarget| {
        (
            served.availability_zone_id.clone(),
            served.address.clone(),
            port,
        )
    };
    let both = vec![endpoint_of(&served_first), endpoint_of(&served_second)];
    // The ARN form of the `FileSystemId` member ("either a file system ID or ARN"), read
    // back from the control plane's own description rather than written out here.
    let described = emulator
        .describe_file_systems(&format!("FileSystemId={file_system}"))
        .await;
    let file_system_arn = described.get("FileSystems")[0]["FileSystemArn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        file_system_arn.ends_with(&file_system),
        "the description must report the file system's ARN, got {:?}",
        described.body
    );
    // An AWS SDK percent-encodes the one character a non-greedy `@httpLabel` may not carry
    // — the path separator — and leaves the rest of the ARN as it stands, so this is the
    // request a client naming the file system by its ARN really sends.
    let file_system_arn_label = file_system_arn.replace('/', "%2F");

    // (case, the FileSystemId the request names, the request body, the endpoints expected)
    let rows: Vec<SessionRow> = vec![
        (
            "no Availability Zone preference",
            file_system.clone(),
            json!({}),
            both.clone(),
        ),
        (
            "the client's own network origin, no preference",
            file_system.clone(),
            json!({ "NetworkOrigin": "AWS_NETWORK" }),
            both.clone(),
        ),
        (
            "the first zone preferred, which has a mount target",
            file_system.clone(),
            json!({ "PreferredAvailabilityZoneId": served_first.availability_zone_id }),
            vec![endpoint_of(&served_first)],
        ),
        (
            "the other zone preferred, which has a mount target",
            file_system.clone(),
            json!({ "PreferredAvailabilityZoneId": served_second.availability_zone_id }),
            vec![endpoint_of(&served_second)],
        ),
        (
            "a zone of the Region with no mount target of this file system, which is best \
             effort",
            file_system.clone(),
            json!({ "PreferredAvailabilityZoneId": third.availability_zone_id }),
            both.clone(),
        ),
        (
            "the file system named by its ARN",
            file_system_arn_label.clone(),
            json!({}),
            both.clone(),
        ),
    ];

    // Every mount token this suite has been handed: a token is a credential of one
    // endpoint, so no two endpoints — of one session or of two — may share one.
    let mut tokens: BTreeSet<String> = BTreeSet::new();
    for (case, named, body, expected) in rows {
        let reply = emulator.create_mount_session(&named, body.clone()).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected CreateMountSession to be served, got {} {:?}",
            reply.status, reply.body
        );
        let reported = reported_endpoints(reply.get("Endpoints"));
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the endpoints {expected:?}, got {reported:?}"
        );
        assert_eq!(
            reply.string("FileSystemId"),
            file_system,
            "case {case:?}: expected the session to name file system {file_system}, got {:?}",
            reply.body
        );
        // "The ID of the preferred Availability Zone that was specified in the request, if
        // any": the member is reported exactly when the request carried one.
        let requested_zone = body["PreferredAvailabilityZoneId"].as_str();
        assert_eq!(
            reply.get("PreferredAvailabilityZoneId").as_str(),
            requested_zone,
            "case {case:?}: expected the preferred zone {requested_zone:?} to be reported, \
             got {:?}",
            reply.body
        );
        let endpoints = reply.get("Endpoints").as_array().cloned().unwrap_or_default();
        for endpoint in &endpoints {
            let token = endpoint["MountToken"].as_str().unwrap_or_default().to_string();
            assert!(
                !token.is_empty(),
                "case {case:?}: expected every endpoint to carry a mount token, got {endpoint:?}"
            );
            assert!(
                tokens.insert(token.clone()),
                "case {case:?}: expected a mount token no other endpoint carries, got a repeat \
                 in {endpoint:?}"
            );
            assert!(
                endpoint["IssuedAt"].is_number(),
                "case {case:?}: expected the endpoint to report when it was issued, got \
                 {endpoint:?}"
            );
        }
    }

    // The session issued endpoints; it moved nothing: both mount targets are still
    // `available` at the addresses the sessions reported.
    for served in [&served_first, &served_second] {
        let described = emulator
            .describe_mount_targets(&format!("MountTargetId={}", served.mount_target_id))
            .await;
        let reported = &described.get("MountTargets")[0];
        assert_eq!(
            (
                reported["LifeCycleState"].as_str(),
                reported["IpAddress"].as_str()
            ),
            (Some("available"), Some(served.address.as_str())),
            "mount target {} must be unchanged by the sessions, got {:?}",
            served.mount_target_id,
            described.body
        );
    }
}

/// RULE: an endpoint a mount session reports is an address the file system is really served
/// at — a client of that mount target's VPC reaches the file system's own export through it,
/// and reaches nothing at an address no mount target of its VPC answers at.
#[tokio::test]
async fn an_endpoint_of_a_session_reaches_the_file_systems_export() {
    let emulator = Emulator::new();
    let subnet = emulator.account_subnet(0).await;
    let file_system = emulator.available_file_system("mount-session-data-plane").await;
    let served = serving_mount_target(&emulator, &file_system, &subnet).await;
    let reply = emulator.create_mount_session(&file_system, json!({})).await;
    assert_eq!(
        reply.status, 200,
        "CreateMountSession must be served, got {} {:?}",
        reply.status, reply.body
    );
    let endpoints = reply.get("Endpoints").as_array().cloned().unwrap_or_default();
    assert!(
        !endpoints.is_empty(),
        "a file system with a serving mount target must report an endpoint, got {:?}",
        reply.body
    );
    let at = SystemTime::now();
    let client = emulator.nfs_client_handle(
        at,
        state::ClientPlacement {
            vpc_id: Some(served.vpc_id.as_str()),
            availability_zone_name: Some(subnet.zone_name.as_str()),
        },
    );

    // (case, the address mounted, the export it reaches)
    let unanswered = subnet.address_at(207);
    type MountRow<'a> = (&'a str, String, Option<(&'a str, &'a str)>);
    let rows: Vec<MountRow<'_>> = vec![
        (
            "the address the session's endpoint reports",
            endpoints[0]["Ipv4Address"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            Some((file_system.as_str(), served.mount_target_id.as_str())),
        ),
        (
            "an address of the same subnet no mount target answers at",
            unanswered.clone(),
            None,
        ),
    ];
    for (case, address, expected) in rows {
        let reached = client.export_named(&address);
        assert_eq!(
            reached, expected,
            "case {case:?}: expected {address:?} to reach {expected:?}, got {reached:?}"
        );
    }
}

/// RULE: a file system with no serving mount target has no address a client could connect
/// to, so its mount session reports no endpoint — and reports one as soon as a mount target
/// of it is serving.
#[tokio::test]
async fn a_file_system_with_no_mount_target_reports_no_endpoint() {
    let emulator = Emulator::new();
    let subnet = emulator.account_subnet(0).await;
    let file_system = emulator.available_file_system("mount-session-unserved").await;

    let before = emulator.create_mount_session(&file_system, json!({})).await;
    assert_eq!(
        before.status, 200,
        "CreateMountSession must be served, got {} {:?}",
        before.status, before.body
    );
    assert_eq!(
        reported_endpoints(before.get("Endpoints")),
        Vec::<Endpoint>::new(),
        "a file system with no mount target must report no endpoint, got {:?}",
        before.body
    );

    let served = serving_mount_target(&emulator, &file_system, &subnet).await;
    let after = emulator.create_mount_session(&file_system, json!({})).await;
    assert_eq!(
        reported_endpoints(after.get("Endpoints")),
        vec![(
            served.availability_zone_id.clone(),
            served.address.clone(),
            i64::from(state::NFS_PORT)
        )],
        "the session must report the mount target that is now serving, got {:?}",
        after.body
    );
}

/// RULE: a mount session is refused with the modelled error for each of the four things
/// that can be wrong — a file system this account does not hold, a file system whose
/// lifecycle state is not `available`, a network origin Amazon EFS does not support, and a
/// preferred Availability Zone that is not one of the file system's own Region.
#[tokio::test]
async fn a_mount_session_is_refused_with_the_modelled_error() {
    let emulator = Emulator::new();
    let available = emulator.available_file_system("mount-session-refusals").await;
    // A file system still in its `creating` span: the span is clock-owed, so this record
    // reports `creating` to the call that follows it.
    let creating = emulator
        .create_file_system(json!({ "CreationToken": "mount-session-creating" }))
        .await;
    assert_eq!(
        creating.status, 201,
        "CreateFileSystem must be served, got {} {:?}",
        creating.status, creating.body
    );
    let creating = creating.string("FileSystemId");
    // The Availability Zone ID of another Region, built the way an AZ ID is built from a
    // zone name ([`state::availability_zone_id`]) — `us-west-2a` is in no Region this
    // emulator's requests are signed in.
    let other_region_zone = state::availability_zone_id("us-west-2a");
    let own_zone = state::availability_zone_id(&format!("{}a", emulator.region()));
    assert_ne!(
        other_region_zone, own_zone,
        "the row's zone must be outside {}",
        emulator.region()
    );

    // (case, the FileSystemId the request names, the body, the status, the error type)
    let rows: Vec<(&str, String, Value, u16, &str)> = vec![
        (
            "a file system this account does not hold",
            "fs-00000000000000000".to_string(),
            json!({}),
            404,
            "FileSystemNotFound",
        ),
        (
            "a file system whose lifecycle state is not available",
            creating.clone(),
            json!({}),
            409,
            "IncorrectFileSystemLifeCycleState",
        ),
        (
            "an external network origin, which is not supported",
            available.clone(),
            json!({ "NetworkOrigin": "EXTERNAL_NETWORK" }),
            400,
            "BadRequest",
        ),
        (
            "a preferred Availability Zone of another Region",
            available.clone(),
            json!({ "PreferredAvailabilityZoneId": other_region_zone }),
            400,
            "BadRequest",
        ),
        (
            "a preferred Availability Zone that is no zone id at all",
            available.clone(),
            json!({ "PreferredAvailabilityZoneId": "the-office-basement" }),
            400,
            "BadRequest",
        ),
    ];

    for (case, named, body, status, error_type) in rows {
        let reply = emulator.create_mount_session(&named, body).await;
        assert_eq!(
            reply.status, status,
            "case {case:?}: expected HTTP {status}, got {} {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error_type.as_deref(),
            Some(error_type),
            "case {case:?}: expected the error type {error_type}, got {:?}",
            reply.error_type
        );
        let message = reply.body["Message"].as_str().unwrap_or_default();
        assert!(
            !message.is_empty(),
            "case {case:?}: expected the refusal to say what was wrong, got {:?}",
            reply.body
        );
    }
}
