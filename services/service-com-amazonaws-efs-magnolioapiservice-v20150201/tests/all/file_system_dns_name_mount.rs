// SPDX-License-Identifier: CC0-1.0

//! Mounting a file system by the NAME Amazon EFS publishes for it, from each Availability Zone
//! that has a mount target of it.
//!
//! RULE under test: an `available` mount target serves the file system at every name the server
//! is reached by from inside its VPC, not only at the address the control plane reports — the
//! DNS name Amazon EFS publishes per file system (`<file-system-id>.efs.<region>.amazonaws.com`,
//! which "resolves to the IP address of the mount target in the same Availability Zone as the
//! client", so it is served to a client standing in a zone that HAS a mount target of it and to
//! no other) and the zone-specific name of one mount target
//! (`<availability-zone>.<file-system-id>.efs.<region>.amazonaws.com`, which names that zone's
//! mount target wherever the client stands, as an address does). Every name that resolves
//! reaches the file system's ONE tree; a name no mount target of the client's own VPC answers
//! as reaches nothing, exactly as an address nothing answers at does.
//!
//! The two names are written out in this suite from the form the Amazon EFS User Guide
//! documents ("Mounting file systems using DNS names"), out of values this emulator minted —
//! the file system id the control plane handed back, the Region the request was signed in and
//! the zone EC2 reports for the subnet — so a name built the wrong way is a failing row rather
//! than a pair of matching formats.
//!
//! The mount is performed the way a client performs it: as a SCRIPT in a shell session over a
//! machine's own tree, with the mount client this service hands the component that reaches into
//! a machine. Nothing here sleeps for a lifecycle span or asserts on elapsed time: the exports
//! are read AT an instant this suite names, and the one wait is the harness's own poll of a
//! CONDITION.
//!
//! The rows span what the rule generalises over: which kind of name the source carries (the
//! file system's own, a zone's, an address, the bare id), which zone the client stands in,
//! which case the name is written in, which Region the name names, and whether any mount target
//! of the client's VPC answers as that name at all.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use serde_json::json;
use service_com_amazonaws_ec2_amazonec2::state::guest_mounts::mount_programs;
use service_com_amazonaws_efs_magnolioapiservice_v20150201::state;
use service_common::posix_shell_session::{
    layered, EnvironmentPrograms, OutputLimits, SessionConfig, ShellSession,
};
use service_common::posix_shell_volume::{ShellVolume, VolumeLimits};

use crate::harness::{Emulator, SubnetFacts};

/// The status a script ends on when every command of it did what it was asked.
const SUCCESS: i32 = 0;

/// The status `mount` fails with: "32 mount failure" (`mount(8)`, EXIT STATUS), which under
/// `set -e` is the status the script below ends on when nothing answers as the name it mounted.
const MOUNT_FAILURE: i32 = 32;

/// The directory the script mounts the file system at.
const MOUNT_POINT: &str = "/mnt/efs-by-name";

/// The options the documented Amazon EFS mount command carries.
const MOUNT_OPTIONS: &str =
    "nfsvers=4.1,rsize=1048576,wsize=1048576,hard,timeo=600,retrans=2,noresvport";

/// The file every row reads back through its own mount, and the bytes one client wrote into it
/// through a mount of the same file system: what proves the name reached the file system's own
/// tree and not an empty one.
const SHARED_FILE: &str = "shared-by-name";
const SHARED_CONTENT: &str = "written-through-the-published-name";

/// How much of one machine's own tree a case is given. Far above what a script writes.
const MACHINE_LIMITS: VolumeLimits = VolumeLimits {
    files: 64,
    bytes: 64 * 1024,
    path_bytes: 4096,
    directories: 64,
    device_lines: 0,
    device_line_bytes: 0,
};

/// What performing one script in a guest came to.
#[derive(Debug)]
struct GuestRun {
    status: i32,
    output: Vec<String>,
}

impl GuestRun {
    /// Whether the script wrote `line` on standard output, exactly.
    fn wrote(&self, line: &str) -> bool {
        self.output.iter().any(|written| written == line)
    }
}

/// Perform `script` in the guest of ONE machine standing in `vpc_id`, in `zone`, with this
/// service's exports read AT `at`: a shell session over a tree of that machine's own, with the
/// machine's own mount reporters beside the NFS client this service hands the component that
/// reaches into a machine.
fn run_in_guest(
    emulator: &Emulator,
    at: SystemTime,
    client: state::ClientPlacement<'_>,
    script: &str,
) -> GuestRun {
    let programs: Box<dyn EnvironmentPrograms> = layered(
        mount_programs(),
        match client.availability_zone_name {
            Some(zone) => emulator.nfs_client_in_zone(at, client.vpc_id, zone),
            None => emulator.nfs_client(at, client.vpc_id),
        },
    );
    let volume = ShellVolume::new(MACHINE_LIMITS);
    let mut session = ShellSession::in_volume(
        BTreeMap::new(),
        SessionConfig {
            output: Some(OutputLimits {
                lines: 64,
                line_bytes: 4096,
            }),
            ..SessionConfig::default()
        },
        volume,
    )
    .with_environment_programs(programs)
    .reporting_both_streams();
    let mut status = session.run(script);
    if let Some(exited) = session.exit_status() {
        status = exited;
    }
    GuestRun {
        status,
        output: session.output().to_vec(),
    }
}

/// The script a client mounts a file system with and reads one file of it back through: the
/// documented Amazon EFS mount command against `server`, under `set -e`, so a mount nothing
/// answers ends the script on the status `mount` itself failed with.
fn mount_script(server: &str) -> String {
    format!(
        "set -e\n\
         sudo mkdir -p {MOUNT_POINT}\n\
         sudo mount -t nfs4 -o {MOUNT_OPTIONS} {server}:/ {MOUNT_POINT}\n\
         echo SEEN:$(cat {MOUNT_POINT}/{SHARED_FILE})\n\
         echo FSTYPE:$(findmnt -no FSTYPE {MOUNT_POINT})\n\
         sudo umount {MOUNT_POINT}\n"
    )
}

/// The script that WRITES the shared file through a mount of `server`.
fn seed_script(server: &str) -> String {
    format!(
        "set -e\n\
         sudo mkdir -p {MOUNT_POINT}\n\
         sudo mount -t nfs4 -o {MOUNT_OPTIONS} {server}:/ {MOUNT_POINT}\n\
         echo {SHARED_CONTENT} | sudo tee {MOUNT_POINT}/{SHARED_FILE}\n\
         sudo umount {MOUNT_POINT}\n"
    )
}

/// The DNS name Amazon EFS publishes for a FILE SYSTEM, written out from the documented form
/// `<file-system-id>.efs.<region>.amazonaws.com` (Amazon EFS User Guide, "Mounting file systems
/// using DNS names").
fn published_name(file_system_id: &str, region: &str) -> String {
    format!("{file_system_id}.efs.{region}.amazonaws.com")
}

/// The ZONE-SPECIFIC name it publishes beside it, from the documented form
/// `<availability-zone>.<file-system-id>.efs.<region>.amazonaws.com` (same source).
fn published_zone_name(zone: &str, file_system_id: &str, region: &str) -> String {
    format!("{zone}.{}", published_name(file_system_id, region))
}

/// One mount target of `file_system_id` in `subnet`, waited to `available` through the
/// documented read: its id and the address that read reports.
async fn serving_mount_target(
    emulator: &Emulator,
    file_system_id: &str,
    subnet: &SubnetFacts,
) -> (String, String) {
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
    let address = created.string("IpAddress");
    (mount_target_id, address)
}

/// The three zones this suite needs: two that get a mount target of the file system, and one
/// that gets none. Every one of them is a zone EC2 reports a subnet of the account in.
async fn zones(emulator: &Emulator) -> [SubnetFacts; 3] {
    let subnets = emulator.account_subnets().await;
    match subnets.as_slice() {
        [first, second, third, ..] => [first.clone(), second.clone(), third.clone()],
        other => panic!("the account must have subnets in at least three zones, got {other:?}"),
    }
}

/// RULE: an `available` mount target serves the file system at every name the server is reached
/// by from inside its VPC — the file system's own published name, to a client standing in a zone
/// that has a mount target of it, and a mount target's zone-specific name or address from any
/// zone — and what every one of them reaches is the file system's ONE tree. A name nothing the
/// client can reach answers as reaches nothing.
#[tokio::test]
async fn a_file_system_is_mounted_by_every_name_it_is_published_under() {
    let emulator = Emulator::new();
    let region = emulator.region().to_string();
    let region = region.as_str();
    let [first, second, third] = zones(&emulator).await;
    let file_system = emulator.available_file_system("mount-by-name").await;
    let (_, first_address) = serving_mount_target(&emulator, &file_system, &first).await;
    serving_mount_target(&emulator, &file_system, &second).await;
    // A file system of the same account with NO mount target at all: its published name names a
    // server nothing answers as.
    let unserved = emulator.available_file_system("mount-by-name-unserved").await;
    let serving_at = SystemTime::now() + state::CREATING_FOR + Duration::from_millis(1);

    // The bytes every row reads back, written through the ADDRESS of the first zone's mount
    // target — the way the data plane was already reachable — so what a row proves is the NAME.
    let seeded = run_in_guest(
        &emulator,
        serving_at,
        state::ClientPlacement {
            vpc_id: Some(first.vpc_id.as_str()),
            availability_zone_name: Some(first.zone_name.as_str()),
        },
        &seed_script(&first_address),
    );
    assert_eq!(
        seeded.status, SUCCESS,
        "the script that writes the shared file must succeed, got {seeded:?}"
    );

    let published = published_name(&file_system, region);
    // Another Region of the same partition, whichever Region this emulator signs in: the name
    // published there names another file system's server, not this one's.
    let other_region = if region == "us-east-2" {
        "us-west-2"
    } else {
        "us-east-2"
    };
    // (case, the server the script mounts, the zone the client stands in, the status)
    let rows: Vec<(&str, String, Option<&str>, i32)> = vec![
        (
            "the file system's published name, from the zone of its first mount target",
            published.clone(),
            Some(first.zone_name.as_str()),
            SUCCESS,
        ),
        (
            "the same name from the zone of its other mount target",
            published.clone(),
            Some(second.zone_name.as_str()),
            SUCCESS,
        ),
        (
            "the same name from a zone with no mount target of this file system",
            published.clone(),
            Some(third.zone_name.as_str()),
            MOUNT_FAILURE,
        ),
        (
            "the same name from a machine this emulator can place in no zone",
            published.clone(),
            None,
            MOUNT_FAILURE,
        ),
        (
            "the name written in upper case, which is the same name resolved",
            published.to_uppercase(),
            Some(first.zone_name.as_str()),
            SUCCESS,
        ),
        (
            "the zone-specific name of the first zone's mount target, from the other zone",
            published_zone_name(&first.zone_name, &file_system, region),
            Some(second.zone_name.as_str()),
            SUCCESS,
        ),
        (
            "the zone-specific name of the other zone's mount target, from the first zone",
            published_zone_name(&second.zone_name, &file_system, region),
            Some(first.zone_name.as_str()),
            SUCCESS,
        ),
        (
            "the address the control plane reported, which is the other way to name it",
            first_address.clone(),
            Some(first.zone_name.as_str()),
            SUCCESS,
        ),
        (
            "the zone-specific name of a zone that holds no mount target of it",
            published_zone_name(&third.zone_name, &file_system, region),
            Some(first.zone_name.as_str()),
            MOUNT_FAILURE,
        ),
        (
            "the published name of a file system with no mount target",
            published_name(&unserved, region),
            Some(first.zone_name.as_str()),
            MOUNT_FAILURE,
        ),
        (
            "the published name of a file system this account does not hold",
            published_name("fs-00000000000000000", region),
            Some(first.zone_name.as_str()),
            MOUNT_FAILURE,
        ),
        (
            "the name in another Region, which is another file system's name",
            published_name(&file_system, other_region),
            Some(first.zone_name.as_str()),
            MOUNT_FAILURE,
        ),
        (
            "the file system's bare id, which is no name that resolves",
            file_system.clone(),
            Some(first.zone_name.as_str()),
            MOUNT_FAILURE,
        ),
        (
            "a host name of the account nothing of this service answers as",
            "ec2.internal".to_string(),
            Some(first.zone_name.as_str()),
            MOUNT_FAILURE,
        ),
    ];

    for (case, server, zone, expected) in rows {
        let run = run_in_guest(
            &emulator,
            serving_at,
            state::ClientPlacement {
                vpc_id: Some(first.vpc_id.as_str()),
                availability_zone_name: zone,
            },
            &mount_script(&server),
        );
        assert_eq!(
            run.status, expected,
            "case {case:?}: expected mounting {server:?} to end the script {expected}, got \
             {run:?}"
        );
        if expected == SUCCESS {
            assert!(
                run.wrote(&format!("SEEN:{SHARED_CONTENT}")),
                "case {case:?}: expected the mount of {server:?} to reach the file system's own \
                 tree, got {run:?}"
            );
            assert!(
                run.wrote(&format!("FSTYPE:{}", state::NFS4_FILE_SYSTEM_TYPE)),
                "case {case:?}: expected the mount of {server:?} to be the network filesystem, \
                 got {run:?}"
            );
        }
    }
}

/// RULE: a client in another VPC has no network path to the mount target, so the name of a file
/// system served only in a VPC it does not stand in reaches nothing there either — the name
/// widens WHICH names reach an export, never WHO reaches it.
#[tokio::test]
async fn the_published_name_reaches_nothing_from_another_vpc() {
    let emulator = Emulator::new();
    let region = emulator.region().to_string();
    let region = region.as_str();
    let subnet = emulator.account_subnet(0).await;
    let file_system = emulator.available_file_system("mount-by-name-other-vpc").await;
    serving_mount_target(&emulator, &file_system, &subnet).await;
    let serving_at = SystemTime::now() + state::CREATING_FOR + Duration::from_millis(1);
    let elsewhere = emulator
        .ec2()
        .create_vpc()
        .cidr_block("10.94.0.0/16")
        .send()
        .await
        .expect("EC2 must create a VPC")
        .vpc
        .and_then(|vpc| vpc.vpc_id)
        .expect("the created VPC must report its id");

    let run = run_in_guest(
        &emulator,
        serving_at,
        state::ClientPlacement {
            vpc_id: Some(elsewhere.as_str()),
            availability_zone_name: Some(subnet.zone_name.as_str()),
        },
        &mount_script(&published_name(&file_system, region)),
    );
    assert_eq!(
        run.status, MOUNT_FAILURE,
        "a client in VPC {elsewhere} must reach nothing by the name of a file system served only \
         in VPC {}, got {run:?}",
        subnet.vpc_id
    );
}

/// RULE: the file system's published name resolves to the mount target in the CLIENT's own
/// Availability Zone and to nothing where that zone holds none of its mount targets, while a
/// zone-specific name and an address resolve to the mount target they name wherever the client
/// stands.
#[tokio::test]
async fn the_published_name_resolves_to_the_mount_target_of_the_clients_own_zone() {
    let emulator = Emulator::new();
    let region = emulator.region().to_string();
    let region = region.as_str();
    let [first, second, third] = zones(&emulator).await;
    let file_system = emulator.available_file_system("name-resolution").await;
    let (first_target, first_address) =
        serving_mount_target(&emulator, &file_system, &first).await;
    let (second_target, _) = serving_mount_target(&emulator, &file_system, &second).await;
    let serving_at = SystemTime::now() + state::CREATING_FOR + Duration::from_millis(1);

    let published = published_name(&file_system, region);
    // (case, the zone the client stands in, the name it resolves, the mount target that serves
    // it — or `None` for a name nothing serves from where that client stands)
    let rows: Vec<(&str, Option<&str>, String, Option<&str>)> = vec![
        (
            "the file system's name from the first zone",
            Some(first.zone_name.as_str()),
            published.clone(),
            Some(first_target.as_str()),
        ),
        (
            "the file system's name from the other zone",
            Some(second.zone_name.as_str()),
            published.clone(),
            Some(second_target.as_str()),
        ),
        (
            "the file system's name from a zone it has no mount target in",
            Some(third.zone_name.as_str()),
            published.clone(),
            None,
        ),
        (
            "the file system's name where the client's zone is not known",
            None,
            published.clone(),
            None,
        ),
        (
            "the zone-specific name of the other zone, from the first",
            Some(first.zone_name.as_str()),
            published_zone_name(&second.zone_name, &file_system, region),
            Some(second_target.as_str()),
        ),
        (
            "the zone-specific name of the first zone, from the other",
            Some(second.zone_name.as_str()),
            published_zone_name(&first.zone_name, &file_system, region),
            Some(first_target.as_str()),
        ),
        (
            "the zone-specific name of a zone with no mount target of it",
            Some(first.zone_name.as_str()),
            published_zone_name(&third.zone_name, &file_system, region),
            None,
        ),
        (
            "the address of the first zone's mount target",
            Some(second.zone_name.as_str()),
            first_address.clone(),
            Some(first_target.as_str()),
        ),
    ];

    for (case, zone, named, expected) in rows {
        let client = emulator.nfs_client_handle(
            serving_at,
            state::ClientPlacement {
                vpc_id: Some(first.vpc_id.as_str()),
                availability_zone_name: zone,
            },
        );
        let reached = client.export_named(&named);
        let expected = expected.map(|mount_target| (file_system.as_str(), mount_target));
        assert_eq!(
            reached, expected,
            "case {case:?}: expected {named:?} to reach {expected:?}, got {reached:?}"
        );
    }
}
