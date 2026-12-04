// SPDX-License-Identifier: CC0-1.0

//! The NATIVE data plane of this service: the NFS server a mount target answers on, and the
//! client programs a machine inside the VPC mounts it with.
//!
//! # The rule this module implements
//!
//! A mount target is the ADDRESS a file system is reached at: "after creating the mount
//! target, Amazon EFS returns a response that includes a MountTargetId and an IpAddress. You
//! use this IP address when mounting the file system in an EC2 instance"
//! (`CreateMountTarget`), and the lifecycle state the control plane reports for it is what
//! says the address is serving — a mount target is `available` once "the mount target is
//! ready for use" (`MountTargetDescription$LifeCycleState`). So a mount target reported
//! `available` answers a client mounting it at the address it reports, and one still
//! `creating` answers nothing: that is the whole promise `available` carries, and a control
//! plane that reports it while nothing answers has handed the client a file system it cannot
//! use.
//!
//! What is reached THROUGH that address is the file system's own tree, held beside the record
//! that names it ([`super::file_system_data`]) — never a copy — so what one client writes
//! through its own mount, every other client that mounted the same file system reads through
//! theirs. That is what makes the file system "a file system for use with Amazon Web Services
//! cloud services" rather than per-client scratch space, and it is why the mount hands the
//! session the one shared tree ([`MountedFileSystem::mounted_tree`]) instead of seeding it
//! with a copy.
//!
//! An address is reachable only from INSIDE the VPC the mount target was placed in: the mount
//! target holds a network interface in a subnet of that VPC, and its address is a private
//! address of it. So the exports a client is offered here are the mount targets of the VPC
//! that client's own machine is in, and a client this emulator cannot place in a VPC at all
//! is offered none — a mount of an address nothing answers from where the client stands fails
//! the way `mount` fails, rather than succeeding against a file system the client has no
//! network path to.
//!
//! # How a client NAMES the server
//!
//! An address is one of two ways to name that server, and the documented one is the other:
//! Amazon EFS publishes a DNS name per FILE SYSTEM — `<file-system-id>.efs.<region>.
//! amazonaws.com`, which "resolves to the IP address of the mount target in the same
//! Availability Zone as the client" — and a zone-specific name beside it,
//! `<availability-zone>.<file-system-id>.efs.<region>.amazonaws.com`, which names ONE zone's
//! mount target (Amazon EFS User Guide, "Mounting file systems using DNS names"). That name is
//! what a console command, an `/etc/fstab` entry and the mount helper all write, so a mount
//! target answering only at its raw address would leave the documented mount failing.
//!
//! An export therefore answers at every name the server is reached by from where this client
//! stands ([`NfsClient::export_named`]): each address the mount target reports, its own zone's
//! name, and — for a client standing in that zone — the FILE SYSTEM's name, which is a name
//! resolved per zone and resolves to the mount target of the resolving client's own. So a
//! client in a zone the file system has no mount target in reaches it by the zone-specific
//! name of another zone's mount target, or by that mount target's address, and not by the
//! file system's own name, which names nothing where that client stands. A name of a file
//! system no mount target of this client's VPC serves answers nothing, exactly as an address
//! nothing answers at does.
//!
//! # Who runs these programs, and where
//!
//! Mounting happens INSIDE a machine, and the machine belongs to the service that owns
//! instances: the bounded, in-process shell session a command delivered to that machine is
//! performed in is that service's ([`::service_common::posix_shell_session`]). The component
//! that reaches into the machine SUPPLIES the programs only it can answer for, so the
//! programs below are handed to that session by the caller that delivers the script — the
//! file system, the mount target and the address it serves at are facts of THIS service, and
//! the service that owns the machine holds none of them.
//!
//! Nothing here opens a socket, starts a process or reads a host path: an export is a record
//! this store holds, a mount is an entry in the session's own mount table
//! ([`::service_common::posix_shell_volume::ShellVolume::mount`]), and the files behind it are
//! the ones this process holds for the file system. The programs answer only the invocations
//! they really perform; one that names an option or a filesystem type nothing here implements
//! answers as a command that could not be run, rather than as a mount nothing made.

use std::time::SystemTime;

use ::service_common::posix_shell_mounts::{
    is_mount_program, is_unmount_program, MountInvocation, MOUNT_FAILURE, SUCCESS,
};
use ::service_common::posix_shell_session::{EnvironmentPrograms, ProgramFiles, ProgramOutcome};
use ::service_common::posix_shell_volume::MountFacts;

use super::{service_state, MountedFileSystem, LIFE_CYCLE_AVAILABLE};

/// The port an NFS server answers on, which is the port a mount target's security groups have
/// to admit for a client to reach it: "you need to allow inbound traffic on TCP port 2049"
/// (Amazon EFS User Guide, "Creating security groups").
pub const NFS_PORT: u16 = 2049;

/// The filesystem TYPE an Amazon EFS mount is made as — "NFSv4.1 … `mount -t nfs4`" — which
/// is what a listing of the machine's mounts reports for it.
pub const NFS4_FILE_SYSTEM_TYPE: &str = "nfs4";

/// The other spelling of the type a `-t` option may name for the same filesystem, which the
/// kernel's NFS client also serves.
const NFS_FILE_SYSTEM_TYPE: &str = "nfs";

/// The type a statfs of a path on such a mount reports — the name `stat -f`'s `%T` writes for
/// the NFS magic number (`coreutils`' own table: `NFS_SUPER_MAGIC` is `nfs`), which is not the
/// same string as the mount type above.
pub const NFS_STATFS_TYPE: &str = "nfs";

/// The filesystem types a `-t` may name for THIS data plane's mount, which is also what
/// decides which mount HELPERS (`/sbin/mount.<type>`) are this program's
/// ([`::service_common::posix_shell_mounts::is_mount_program`]).
const SERVED_MOUNT_TYPES: &[&str] = &[NFS4_FILE_SYSTEM_TYPE, NFS_FILE_SYSTEM_TYPE];

/// ONE export this emulator's NFS server offers: the mount target serving it, every name that
/// mount target is reached by, the file system behind it and the files that file system holds.
#[derive(Debug, Clone)]
struct NfsExport {
    /// The mount target serving it, and the names it is reached by.
    served: ServedMountTarget,
    /// The files the file system behind it holds, shared with every other client that mounted
    /// the same file system.
    files: MountedFileSystem,
}

/// ONE `available` mount target of the client's own VPC, as this store reports it: which file
/// system it serves, and every name it is reached by from inside that VPC.
#[derive(Debug, Clone)]
struct ServedMountTarget {
    /// Creation order of the mount target, which is the order the exports of one file system
    /// are offered in.
    ordinal: u64,
    /// The addresses a client mounts it by — `MountTargetDescription$IpAddress` and its
    /// `$Ipv6Address`, which are the addresses the control plane told the client to use.
    addresses: Vec<String>,
    /// The mount target itself, which is the record whose lifecycle state said the address is
    /// serving.
    mount_target_id: String,
    /// The zone that mount target is in — `MountTargetDescription$AvailabilityZoneName`,
    /// which is the zone the file system's own name resolves to THIS export in.
    availability_zone_name: String,
    /// The DNS name Amazon EFS publishes for the FILE SYSTEM, and `None` where this emulator
    /// knows no Region to publish it in — then only the addresses above answer.
    file_system_name: Option<String>,
    /// The zone-specific DNS name it publishes for THIS mount target, `None` for the same
    /// reason.
    zone_name: Option<String>,
    /// The file system reached through it.
    file_system_id: String,
}

/// Where the client that mounts a file system STANDS, which is what decides what it reaches:
/// the VPC its machine is in, and the Availability Zone of that machine.
///
/// Both are the MACHINE's facts, held by the service that owns instances, so the caller that
/// reaches into the machine resolves them and hands them over. A field this caller could not
/// resolve is `None`: a client this emulator can place in no VPC reaches no export at all, and
/// one it can place in no zone stands in none, so the per-zone name of a file system resolves
/// nothing for it — it reaches an export by that export's own zone name or by its address.
#[derive(Debug, Clone, Copy, Default)]
pub struct ClientPlacement<'a> {
    /// `Instance$VpcId` — the VPC the client's machine is in.
    pub vpc_id: Option<&'a str>,
    /// `Placement$AvailabilityZone` — the zone that machine is in.
    pub availability_zone_name: Option<&'a str>,
}

/// The NFS client of ONE machine: the exports reachable from where that machine stands, and
/// the programs it mounts them with.
#[derive(Debug, Clone)]
pub struct NfsClient {
    /// The exports this client can reach — the mount targets of its own VPC.
    exports: Vec<NfsExport>,
    /// The zone this client's machine stands in, which is the zone a file system's own name
    /// resolves in for it ([`NfsClient::export_named`]).
    availability_zone_name: Option<String>,
}

/// The NFS client programs for a machine standing at `client`, as that machine's session
/// performs them — the [`NfsClient`] below as the programs an environment provides, which is
/// how the component that reaches into a machine installs it.
#[must_use]
pub fn nfs_client_programs<Eng: Send + Sync + 'static>(
    engine: &Eng,
    now: SystemTime,
    client: ClientPlacement<'_>,
) -> Option<Box<dyn EnvironmentPrograms>> {
    let client = nfs_client(engine, now, client)?;
    Some(Box::new(client))
}

/// The NFS client of a machine standing at `client`: what it reaches, and what it mounts them
/// with — and `None` when this engine holds no store for this service, which is an emulator
/// with no Amazon EFS beside the machine at all.
///
/// The exports are read at the instant the run starts: the transitions the clock has already
/// made due are materialised first, because a mount target whose `creating` span has elapsed
/// is `available` whether or not anybody called, and only the `available` ones answer. A
/// client this caller could place in no VPC reaches none of them.
///
/// LOCK ORDER: this takes THIS store's lock, holds no other while it does, and hands back
/// owned handles rather than a guard, so a caller may call it with no guard of its own store
/// held.
#[must_use]
pub fn nfs_client<Eng: Send + Sync + 'static>(
    engine: &Eng,
    now: SystemTime,
    client: ClientPlacement<'_>,
) -> Option<NfsClient> {
    let state = service_state(engine)?;
    let mut store = state.lock();
    // The move to `available` every mount target was already owed: owed at its own instant
    // whether or not anybody called, and it is what decides whether the address serves.
    store.materialize_due_transitions(now);
    let mut serving: Vec<ServedMountTarget> = store
        .mount_targets
        .values()
        .filter(|mount_target| mount_target.life_cycle_state == LIFE_CYCLE_AVAILABLE)
        .filter(|mount_target| client.vpc_id == Some(mount_target.vpc_id.as_str()))
        .map(|mount_target| {
            // The Region the names are published in is the FILE SYSTEM's own, read off the ARN
            // that names it; where this store holds no such record there is no Region to
            // publish a name in, and only the addresses below answer.
            let region = store
                .file_systems
                .get(&mount_target.file_system_id)
                .and_then(|file_system| super::arn_region(&file_system.file_system_arn))
                .map(str::to_string);
            ServedMountTarget {
                ordinal: mount_target.ordinal,
                addresses: mount_target
                    .ip_address
                    .iter()
                    .chain(mount_target.ipv6_address.iter())
                    .cloned()
                    .collect(),
                mount_target_id: mount_target.mount_target_id.clone(),
                availability_zone_name: mount_target.availability_zone_name.clone(),
                file_system_name: region
                    .as_deref()
                    .map(|region| file_system_dns_name(&mount_target.file_system_id, region)),
                zone_name: region.as_deref().map(|region| {
                    zone_dns_name(
                        &mount_target.availability_zone_name,
                        &mount_target.file_system_id,
                        region,
                    )
                }),
                file_system_id: mount_target.file_system_id.clone(),
            }
        })
        .collect();
    // In the order the mount targets were created, so which export answers a name no zone of
    // this client's picks out is this store's own order and not a map's.
    serving.sort_by_key(|served| served.ordinal);
    let mut exports: Vec<NfsExport> = Vec::new();
    for served in serving {
        // The files are the FILE SYSTEM's own, handed out as the shared handle every client
        // of it is given; a file system this store no longer holds offers nothing.
        if let Some(files) = store.mounted_file_system(&served.file_system_id) {
            exports.push(NfsExport { served, files });
        }
    }
    Some(NfsClient {
        exports,
        availability_zone_name: client.availability_zone_name.map(str::to_string),
    })
}

/// The DNS name Amazon EFS publishes for a FILE SYSTEM:
/// `<file-system-id>.efs.<region>.amazonaws.com` ("Mounting file systems using DNS names"),
/// which resolves to the mount target in the client's own Availability Zone.
///
/// The ONE derivation of that name in this workspace, so a client of this data plane and a
/// service that reports what one of its mounts is mounted FROM cannot differ about it.
#[must_use]
pub fn file_system_dns_name(file_system_id: &str, region: &str) -> String {
    format!("{file_system_id}.efs.{region}.amazonaws.com")
}

/// The name it publishes for ONE zone's mount target of that file system:
/// `<availability-zone>.<file-system-id>.efs.<region>.amazonaws.com` (same source), which is
/// how a client names a mount target of a zone that is not its own.
fn zone_dns_name(availability_zone_name: &str, file_system_id: &str, region: &str) -> String {
    format!(
        "{availability_zone_name}.{}",
        file_system_dns_name(file_system_id, region)
    )
}

impl EnvironmentPrograms for NfsClient {
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        // Which program the command names, and whether its helper is one of this data plane's,
        // is the shared reading's
        // ([`::service_common::posix_shell_mounts::is_mount_program`]).
        if is_mount_program(name, SERVED_MOUNT_TYPES) {
            return self.mounted(arguments, files);
        }
        if is_unmount_program(name, SERVED_MOUNT_TYPES) {
            return unmounted(arguments, files);
        }
        None
    }
}

impl NfsClient {
    /// Perform `mount`: attach the file system the source names at the directory the target
    /// names, so every path under it is a path of that file system from then on.
    ///
    /// `None` for an invocation this program performs nothing of ([`mount_invocation`] states
    /// which those are). Otherwise the status `mount` exits with: success for a mount that was
    /// made, and [`MOUNT_FAILURE`] for one that was not — nothing answers NFS at that address
    /// from where this machine stands, the file system exports no such path, or the machine
    /// has no directory to mount it over.
    fn mounted(
        &self,
        arguments: &[String],
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        let invocation = mount_invocation(arguments)?;
        let (named, export_path) = nfs_source(&invocation.source)?;
        let failed = Some(ProgramOutcome {
            status: MOUNT_FAILURE,
            output: Vec::new(),
        });
        // The source has to name a server an export of this client's own VPC answers as: that
        // is what "the NFS server is reachable at the mount target's address from inside the
        // VPC" means, and nothing else answers ([`Self::export_at`] states which names do).
        let Some(export) = self.export_at(&named) else {
            return failed;
        };
        let facts = MountFacts {
            file_system_type: NFS4_FILE_SYSTEM_TYPE.to_string(),
            statfs_type: NFS_STATFS_TYPE.to_string(),
            source: invocation.source.clone(),
            options: invocation.mount_options(),
        };
        let Some(tree) = export.files.mounted_tree(&export_path, facts) else {
            return failed;
        };
        if !files.mount(&invocation.target, tree) {
            return failed;
        }
        Some(ProgramOutcome {
            status: SUCCESS,
            output: Vec::new(),
        })
    }

    /// The export `named` reaches from where this client stands, and `None` for a name nothing
    /// this client can reach answers as.
    ///
    /// Three kinds of name reach one server, every one of which a documented mount is written
    /// with:
    ///
    /// * one of the ADDRESSES the mount target reports, which is how any NFS mount names its
    ///   server;
    /// * the ZONE-SPECIFIC name of a mount target, which names that one zone's mount target
    ///   wherever the client stands;
    /// * the FILE SYSTEM's own name, which "resolves to the IP address of the mount target in
    ///   the same Availability Zone as the client" — so it is answered by the export in THIS
    ///   client's own zone, and by nothing where that zone holds no mount target of the file
    ///   system: such a client reaches the file system by another zone's zone-specific name or
    ///   by that mount target's address, which is how a mount across zones is written.
    ///
    /// A name is compared as a name is resolved, without regard to case; an address is
    /// compared exactly.
    fn export_at(&self, named: &str) -> Option<&NfsExport> {
        if let Some(export) = self.exports.iter().find(|export| {
            export
                .served
                .addresses
                .iter()
                .any(|address| address == named)
        }) {
            return Some(export);
        }
        if let Some(export) = self.exports.iter().find(|export| {
            export
                .served
                .zone_name
                .as_deref()
                .is_some_and(|zone_name| zone_name.eq_ignore_ascii_case(named))
        }) {
            return Some(export);
        }
        let standing_in = self.availability_zone_name.as_deref()?;
        self.exports.iter().find(|export| {
            export.served.availability_zone_name == standing_in
                && export
                    .served
                    .file_system_name
                    .as_deref()
                    .is_some_and(|name| name.eq_ignore_ascii_case(named))
        })
    }

    /// Which file system is reached through the export `named` names, and the mount target
    /// serving it — what a caller that has to report the mount it made reads.
    #[must_use]
    pub fn export_named(&self, named: &str) -> Option<(&str, &str)> {
        self.export_at(named).map(|export| {
            (
                export.served.file_system_id.as_str(),
                export.served.mount_target_id.as_str(),
            )
        })
    }
}

/// Perform `umount`: take the filesystem mounted at the target away again, leaving the
/// directory it was mounted over as it was.
///
/// `None` for an invocation this program performs nothing of; otherwise success for a
/// filesystem that was mounted there and [`MOUNT_FAILURE`] for a target nothing was — which is
/// what `umount` answers for a path that is not a mount point.
fn unmounted(arguments: &[String], files: &mut dyn ProgramFiles) -> Option<ProgramOutcome> {
    let target = unmount_target(arguments)?;
    let status = if files.unmount(&target) {
        SUCCESS
    } else {
        MOUNT_FAILURE
    };
    Some(ProgramOutcome {
        status,
        output: Vec::new(),
    })
}

/// One invocation of `mount` this program performs, as the ONE reading of a `mount(8)`
/// command line this workspace has answers it
/// ([`::service_common::posix_shell_mounts::mount_invocation`], which states which invocations
/// are performed at all), narrowed to the filesystem types this data plane serves
/// ([`SERVED_MOUNT_TYPES`]) — another filesystem's mount is not this program's to make.
fn mount_invocation(arguments: &[String]) -> Option<MountInvocation> {
    ::service_common::posix_shell_mounts::mount_invocation(arguments, SERVED_MOUNT_TYPES)
}

/// The one operand `umount` was given, out of that same reading
/// ([`::service_common::posix_shell_mounts::unmount_invocation`]) — `None` for an invocation
/// this program performs nothing of.
fn unmount_target(arguments: &[String]) -> Option<String> {
    ::service_common::posix_shell_mounts::unmount_invocation(arguments, SERVED_MOUNT_TYPES)
        .map(|invocation| invocation.target)
}

/// The ADDRESS and the exported PATH a mount source names, out of the ONE reading of a mount
/// source this workspace has ([`::service_common::posix_shell_mounts::mount_source`]) — `None`
/// for a source that is not an NFS one at all, which is a local device rather than a server.
fn nfs_source(source: &str) -> Option<(String, String)> {
    ::service_common::posix_shell_mounts::mount_source(source)
}

#[cfg(test)]
mod tests {
    use super::{mount_invocation, nfs_source, unmount_target};

    /// The invocation one argument list describes, for a table written in shell words.
    fn invocation(line: &str) -> Option<(String, String, Option<String>)> {
        let arguments: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        mount_invocation(&arguments)
            .map(|parsed| (parsed.source, parsed.target, parsed.options))
    }

    /// One row of the table below: the arguments written as a shell hands them over, and the
    /// invocation they describe — the source, the target and the options — or `None` for one
    /// this program performs nothing of.
    type InvocationRow = (&'static str, &'static str, Option<(&'static str, &'static str, Option<&'static str>)>);

    /// RULE: the invocations this program performs are the two-operand mounts of its own
    /// filesystem type, in every spelling the options take; every other invocation is one it
    /// performs nothing of.
    #[test]
    fn only_a_two_operand_mount_of_this_filesystem_is_performed() {
        // (case, the arguments, the source, the target, the options)
        let rows: Vec<InvocationRow> = vec![
            (
                "the documented Amazon EFS mount",
                "-t nfs4 -o nfsvers=4.1,rsize=1048576,hard 10.0.1.5:/ /mnt/efs",
                Some((
                    "10.0.1.5:/",
                    "/mnt/efs",
                    Some("nfsvers=4.1,rsize=1048576,hard"),
                )),
            ),
            (
                "the type and the options joined to their letters",
                "-tnfs4 -onfsvers=4.1 10.0.1.5:/ /mnt/efs",
                Some(("10.0.1.5:/", "/mnt/efs", Some("nfsvers=4.1"))),
            ),
            (
                "the long spelling of both options",
                "--types=nfs --options=rw 10.0.1.5:/sub /mnt/efs",
                Some(("10.0.1.5:/sub", "/mnt/efs", Some("rw"))),
            ),
            (
                "no type at all, which the source itself names",
                "10.0.1.5:/ /mnt/efs",
                Some(("10.0.1.5:/", "/mnt/efs", None)),
            ),
            (
                "a flag this program performs in full",
                "-v -t nfs4 10.0.1.5:/ /mnt/efs",
                Some(("10.0.1.5:/", "/mnt/efs", None)),
            ),
            (
                "another filesystem's type",
                "-t ext4 /dev/nvme1n1 /mnt/disk",
                None,
            ),
            ("an option this program does not read", "-r 10.0.1.5:/ /mnt/efs", None),
            ("one operand only", "-t nfs4 10.0.1.5:/", None),
            ("three operands", "-t nfs4 a:/ /mnt/efs /mnt/other", None),
            ("no operand at all", "-t nfs4", None),
            ("a type option with no value", "-t", None),
        ];
        for (case, arguments, expected) in rows {
            let parsed = invocation(arguments);
            let reported = parsed.as_ref().map(|(source, target, options)| {
                (source.as_str(), target.as_str(), options.as_deref())
            });
            assert_eq!(
                reported, expected,
                "case {case:?}: expected {expected:?}, got {reported:?}"
            );
        }
    }

    /// RULE: a mount source is an NFS one when it names an ADDRESS and the path that server
    /// exports, and a source naming no path exports the file system's root.
    #[test]
    fn a_source_names_the_server_and_the_path_it_exports() {
        // (case, the source, the address and the exported path)
        let rows = [
            ("the root of the file system", "10.0.1.5:/", Some(("10.0.1.5", "/"))),
            ("a directory of it", "10.0.1.5:/team/data", Some(("10.0.1.5", "/team/data"))),
            ("no path at all", "10.0.1.5:", Some(("10.0.1.5", "/"))),
            ("an IPv6 address", "[fd12:3456::1]:/", Some(("fd12:3456::1", "/"))),
            ("a host name", "fs-0.efs.us-east-1.amazonaws.com:/", Some(("fs-0.efs.us-east-1.amazonaws.com", "/"))),
            ("a local device", "/dev/nvme1n1", None),
            ("a source with no address", ":/", None),
        ];
        for (case, source, expected) in rows {
            let parsed = nfs_source(source);
            let reported = parsed
                .as_ref()
                .map(|(address, path)| (address.as_str(), path.as_str()));
            assert_eq!(
                reported, expected,
                "case {case:?}: expected {expected:?}, got {reported:?}"
            );
        }
    }

    /// RULE: `umount` takes ONE operand — the mount point — beside the flags whose effect this
    /// program performs, and nothing else is an invocation it performs.
    #[test]
    fn umount_takes_the_one_mount_point() {
        // (case, the arguments, the target)
        let rows = [
            ("the mount point alone", "/mnt/efs", Some("/mnt/efs")),
            ("a flag beside it", "-l /mnt/efs", Some("/mnt/efs")),
            ("the type narrowed to this filesystem", "-t nfs4 /mnt/efs", Some("/mnt/efs")),
            ("the type narrowed to another", "-t ext4 /mnt/disk", None),
            ("an option this program does not read", "-O remount /mnt/efs", None),
            ("every mount point at once", "-a", None),
            ("two mount points", "/mnt/efs /mnt/other", None),
        ];
        for (case, arguments, expected) in rows {
            let words: Vec<String> = arguments.split_whitespace().map(str::to_string).collect();
            let target = unmount_target(&words);
            assert_eq!(
                target.as_deref(),
                expected,
                "case {case:?}: expected {expected:?}, got {target:?}"
            );
        }
    }
}
