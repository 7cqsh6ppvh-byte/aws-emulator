// SPDX-License-Identifier: CC0-1.0

//! The PROCFS a container's program reads its own filesystems out of: the MOUNT TABLE at
//! `/proc/mounts` and the BLOCK DEVICES at `/proc/partitions`.
//!
//! # The rule this module implements
//!
//! A container of a `LINUX` task runs on a kernel that mounts a proc filesystem at `/proc`,
//! and a program inside it reads its own environment out of that filesystem: "/proc/mounts
//! ... is a list of all filesystems currently mounted" — one row per mount, whose fields are
//! what is mounted, where, its filesystem TYPE, the options it was mounted with and the two
//! `fstab` columns a procfs row always writes as zero — and "/proc/partitions contains the
//! major and minor numbers of each partition as well as the number of 1024-byte blocks and
//! the partition name" (`proc(5)`). So the two files EXIST for every running container, and
//! what they hold is this container's own mount table rather than a listing of anything else.
//!
//! The rows are not invented for the report: they are the mounts the container's filesystem
//! really resolves paths through ([`super::container_filesystem`]), so a path a program
//! writes through and the row describing it cannot disagree. Each row's device and type are
//! the MOUNTING side's statement about the storage it attached ([`MountedFilesystem`]):
//!
//! * a volume the launch configured as a managed Amazon EBS volume is a BLOCK DEVICE attached
//!   to the task, so its row names a device, its type is the `filesystemType` the
//!   configuration asked for and the device's capacity is its `sizeInGiB` — which is also the
//!   row `/proc/partitions` carries for it;
//! * a volume whose files another component holds is reached over the NETWORK, so its row
//!   names that component's endpoint and the type the client mounts it as, and it backs no
//!   block device;
//! * every other volume is a BIND of storage the container's own root filesystem is on, so
//!   its row names that filesystem — this emulator attaches no device for it and invents
//!   none.
//!
//! # What is published, and what is not
//!
//! The container's own root filesystem and the proc filesystem itself are mounts too, so both
//! carry a row. The devices listed are the ones attached to the TASK: a container's root is
//! the union mount its storage driver assembles ([`CONTAINER_ROOT_FILESYSTEM`]), which is not
//! a block device and so is named in no partition row.
//!
//! Nothing here opens, reads or lists a path of the host: every row is rendered from records
//! this process already holds, and the files are read-only to the container, as the kernel's
//! own are.

use ::service_com_amazonaws_ec2_amazonec2::state::guest_block_devices::{
    guest_device_node, guest_device_numbers,
};

/// The directory a Linux kernel mounts the proc filesystem at.
pub const PROC_DIRECTORY: &str = "/proc";

/// Where the kernel publishes the MOUNT TABLE: "/proc/mounts ... is a list of all filesystems
/// currently mounted" (`proc(5)`).
pub const PROC_MOUNTS_PATH: &str = "/proc/mounts";

/// Where it publishes the BLOCK DEVICES: "/proc/partitions contains the major and minor
/// numbers of each partition as well as the number of 1024-byte blocks and the partition
/// name" (`proc(5)`).
pub const PROC_PARTITIONS_PATH: &str = "/proc/partitions";

/// The filesystem a container's ROOT is: the union mount the container runtime's storage
/// driver assembles out of the image's layers and the container's own writable one, which is
/// what a mount row names in both its device and its type column for `/`.
const CONTAINER_ROOT_FILESYSTEM: &str = "overlay";

/// Where that root is mounted.
const CONTAINER_ROOT_MOUNT_POINT: &str = "/";

/// The type of the proc filesystem itself, which is mounted at [`PROC_DIRECTORY`] and so
/// carries a row of the table it publishes.
const PROC_FILESYSTEM: &str = "proc";

/// The options a container runtime mounts that filesystem with: writable, and with the three
/// restrictions a sandbox applies to it.
const PROC_MOUNT_OPTIONS: &str = "rw,nosuid,nodev,noexec,relatime";

/// The options a row carries for a filesystem the container may write to.
const READ_WRITE_OPTIONS: &str = "rw,relatime";

/// The options it carries for one mounted read-only — `MountPoint$readOnly`: "if this value is
/// `true`, the container has read-only access to the volume".
const READ_ONLY_OPTIONS: &str = "ro,relatime";

/// The last two columns of a mount row: the dump frequency and the `fsck` pass order of the
/// `fstab` form the table is written in, which the kernel writes as zero for every mount.
const MOUNT_ROW_FSTAB_COLUMNS: &str = "0 0";

/// The directory the devices of a Linux machine are named under, which is how a mount row
/// names a block device.
const DEVICE_DIRECTORY: &str = "/dev";

/// Whether the machine a task's volumes are attached to is built on the Nitro System, which is
/// what decides the name its guest's kernel gives an attached volume
/// ([`guest_device_node`], the one reading of that in this workspace): a task on Fargate runs on
/// infrastructure Amazon Web Services provisions, where "EBS volumes are exposed as NVMe block
/// devices".
const NITRO_MACHINE: bool = true;

/// The device name a request NAMED for such a volume: none at all. Amazon ECS attaches the
/// volume it creates for a task itself — `TaskManagedEBSVolumeConfiguration` has no member for a
/// device name — and on a Nitro machine "the device names that you specify ... are renamed using
/// NVMe device names", so no name a request could carry would reach the guest either way.
const NO_REQUESTED_DEVICE_NAME: &str = "";

/// The ordinal of the FIRST block device attached to a task: the task's own root storage takes
/// the first namespace of the machine, so a volume attached to the task is the next one.
const FIRST_ATTACHED_DEVICE_ORDINAL: usize = 1;

/// How many 1024-byte blocks one gibibyte is, which is the unit a volume's `sizeInGiB` states
/// its capacity in and the unit `/proc/partitions` counts a device's blocks in.
pub const BLOCKS_PER_GIB: u64 = 1024 * 1024;

/// How much of a block device the FILESYSTEM created on it takes for its own structures — the
/// journal, the inode table and the bitmaps `mkfs` lays down — which is why the space a
/// mounted filesystem reports is less than the capacity of the device under it.
///
/// THIS FRACTION IS THE EMULATOR'S: the exact layout is the filesystem implementation's and
/// differs between types and between versions of the tool that created one, so this states the
/// one thing that holds for all of them — a freshly created filesystem of a few gibibytes
/// reports a few per cent less than its device.
const FILESYSTEM_METADATA_PERCENT: u64 = 5;

/// The header `/proc/partitions` is written with, followed by the blank line the kernel writes
/// after it.
const PARTITIONS_HEADER: &str = "major minor  #blocks  name\n\n";

/// What ONE mount of a container SHOWS, as the side that attached the storage states it.
///
/// Carried from where the volume is resolved ([`super::container_volumes`]) to the table that
/// publishes it, so the mount table reports the storage that was really attached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MountedFilesystem {
    /// A BLOCK DEVICE attached to the task, with the filesystem laid down on it — a managed
    /// Amazon EBS volume, whose `filesystemType` is "the Linux filesystem type for the volume"
    /// and whose `sizeInGiB` is "the size of the volume in GiB".
    BlockDevice {
        /// The name that identifies the DEVICE — the volume's own name, so two mount points of
        /// one volume are two mounts of one device rather than of two.
        volume: String,
        /// The filesystem the volume was formatted with.
        file_system_type: String,
        /// The device's capacity in 1024-byte blocks, and `None` for a volume whose size this
        /// emulator does not hold — one sized from a snapshot — which is then named in no
        /// partition row.
        blocks: Option<u64>,
    },
    /// A filesystem ANOTHER component holds, reached over the network: its row names that
    /// component's own endpoint and the type a client mounts it as.
    Network {
        /// What is mounted, as a client of that filesystem names it.
        source: String,
        /// The type it is mounted as.
        file_system_type: String,
    },
    /// A BIND of storage the container's own root filesystem is on: a `host` volume, a Docker
    /// volume, or any other volume this emulator holds the files of itself. No device is
    /// attached for it, so its row names the root filesystem.
    HostPath,
}

/// ONE mount of a container, as the procfs publishes it.
#[derive(Debug, Clone)]
pub struct ProcMount {
    /// `MountPoint$containerPath`: where it is mounted, resolved.
    pub container_path: String,
    /// `MountPoint$readOnly`, which is what the row's options say.
    pub read_only: bool,
    /// The filesystem it shows.
    pub filesystem: MountedFilesystem,
}

/// ONE block device attached to the task, as `/proc/partitions` names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachedDevice {
    /// The volume the device holds, which is what two mount points of one volume share.
    volume: String,
    /// The device's ordinal among the namespaces of the machine.
    ordinal: usize,
    /// Its capacity in 1024-byte blocks, where this emulator holds it.
    blocks: Option<u64>,
}

impl AttachedDevice {
    /// The device's name as the kernel inside the guest gives it — the NVMe namespace an
    /// attached volume is presented as, read through the one derivation of that name this
    /// workspace has ([`guest_device_node`]).
    #[must_use]
    pub fn name(&self) -> String {
        guest_device_node(NO_REQUESTED_DEVICE_NAME, self.ordinal, NITRO_MACHINE)
    }

    /// Its absolute path, which is what a mount row names it by.
    #[must_use]
    pub fn path(&self) -> String {
        format!("{DEVICE_DIRECTORY}/{}", self.name())
    }

    /// Its capacity in 1024-byte blocks, where this emulator holds it.
    #[must_use]
    pub fn blocks(&self) -> Option<u64> {
        self.blocks
    }
}

/// The files the kernel publishes to a container whose mounts are `mounts`: the mount table
/// and the partition list, each as the whole file a program reads.
#[must_use]
pub fn published_proc_files(mounts: &[ProcMount]) -> Vec<(&'static str, String)> {
    let devices = attached_devices(mounts);
    vec![
        (PROC_MOUNTS_PATH, mount_table(mounts, &devices)),
        (PROC_PARTITIONS_PATH, partition_table(&devices)),
    ]
}

/// The block devices `mounts` are backed by, in the order the container declared the mounts
/// that first named each of them — which is the order the task's volumes were attached in, and
/// so the order the machine's namespaces are numbered in.
#[must_use]
pub fn attached_devices(mounts: &[ProcMount]) -> Vec<AttachedDevice> {
    let mut devices: Vec<AttachedDevice> = Vec::new();
    for mount in mounts {
        let MountedFilesystem::BlockDevice { volume, blocks, .. } = &mount.filesystem else {
            continue;
        };
        if devices.iter().any(|device| &device.volume == volume) {
            // Another mount point of the SAME volume: one device, mounted twice.
            continue;
        }
        let ordinal = FIRST_ATTACHED_DEVICE_ORDINAL.saturating_add(devices.len());
        devices.push(AttachedDevice {
            volume: volume.clone(),
            ordinal,
            blocks: *blocks,
        });
    }
    devices
}

/// The device `mounts`' mount at `container_path` is backed by, and `None` for a mount point
/// that is on no block device at all.
#[must_use]
pub fn device_of_mount(mounts: &[ProcMount], container_path: &str) -> Option<AttachedDevice> {
    let mount = mounts
        .iter()
        .find(|mount| mount.container_path == container_path)?;
    let MountedFilesystem::BlockDevice { volume, .. } = &mount.filesystem else {
        return None;
    };
    attached_devices(mounts)
        .into_iter()
        .find(|device| &device.volume == volume)
}

/// The blocks a filesystem created on a device of `device_blocks` 1024-byte blocks reports as
/// its own size — the device less what the filesystem's own structures occupy
/// ([`FILESYSTEM_METADATA_PERCENT`]), which is why `df` on a freshly formatted volume reports
/// a little under the capacity that was asked for.
#[must_use]
pub fn filesystem_blocks(device_blocks: u64) -> u64 {
    device_blocks.saturating_sub(device_blocks.saturating_mul(FILESYSTEM_METADATA_PERCENT) / 100)
}

/// `/proc/mounts` for a container whose mounts are `mounts`, backed by `devices`.
///
/// The container's own root comes first and the proc filesystem after it, because both are
/// mounted before anything of the task definition is; the declared mounts follow in path
/// order, so a mount nested inside another follows the one it is nested in, as the kernel
/// mounted them.
fn mount_table(mounts: &[ProcMount], devices: &[AttachedDevice]) -> String {
    let mut rows = vec![
        mount_row(
            CONTAINER_ROOT_FILESYSTEM,
            CONTAINER_ROOT_MOUNT_POINT,
            CONTAINER_ROOT_FILESYSTEM,
            READ_WRITE_OPTIONS,
        ),
        mount_row(
            PROC_FILESYSTEM,
            PROC_DIRECTORY,
            PROC_FILESYSTEM,
            PROC_MOUNT_OPTIONS,
        ),
    ];
    let mut ordered: Vec<&ProcMount> = mounts.iter().collect();
    ordered.sort_by(|left, right| left.container_path.cmp(&right.container_path));
    for mount in ordered {
        let options = if mount.read_only {
            READ_ONLY_OPTIONS
        } else {
            READ_WRITE_OPTIONS
        };
        let (source, file_system_type) = match &mount.filesystem {
            MountedFilesystem::BlockDevice {
                volume,
                file_system_type,
                ..
            } => {
                let source = devices
                    .iter()
                    .find(|device| &device.volume == volume)
                    .map(AttachedDevice::path)
                    .unwrap_or_else(|| CONTAINER_ROOT_FILESYSTEM.to_string());
                (source, file_system_type.clone())
            }
            MountedFilesystem::Network {
                source,
                file_system_type,
            } => (source.clone(), file_system_type.clone()),
            MountedFilesystem::HostPath => (
                CONTAINER_ROOT_FILESYSTEM.to_string(),
                CONTAINER_ROOT_FILESYSTEM.to_string(),
            ),
        };
        rows.push(mount_row(
            &source,
            &mount.container_path,
            &file_system_type,
            options,
        ));
    }
    rows.concat()
}

/// ONE row of the mount table, in the `fstab` form the kernel writes it in.
fn mount_row(source: &str, mount_point: &str, file_system_type: &str, options: &str) -> String {
    format!("{source} {mount_point} {file_system_type} {options} {MOUNT_ROW_FSTAB_COLUMNS}\n")
}

/// `/proc/partitions` for a task `devices` are attached to: the header the kernel writes, and
/// one row per device whose capacity this emulator holds, in the kernel's own columns — with the
/// major and minor numbers the driver presenting it allocates ([`guest_device_numbers`]).
fn partition_table(devices: &[AttachedDevice]) -> String {
    let mut written = PARTITIONS_HEADER.to_string();
    for device in devices {
        // A device this emulator holds no capacity for is named in no row: the file's own
        // column is a block count, and nothing here invents one.
        let Some(blocks) = device.blocks else {
            continue;
        };
        let name = device.name();
        let (major, minor) = guest_device_numbers(&name, device.ordinal, NITRO_MACHINE);
        written.push_str(&format!("{major:4}  {minor:7} {blocks:10} {name}\n"));
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One mount of a block device, for the tables below.
    fn block_device(container_path: &str, volume: &str, gib: Option<u64>) -> ProcMount {
        ProcMount {
            container_path: container_path.to_string(),
            read_only: false,
            filesystem: MountedFilesystem::BlockDevice {
                volume: volume.to_string(),
                file_system_type: "ext4".to_string(),
                blocks: gib.map(|gib| gib * BLOCKS_PER_GIB),
            },
        }
    }

    /// RULE: the mount table carries the container's own root, the proc filesystem itself and
    /// one row per declared mount, each with the device and the filesystem type the side that
    /// attached it states — and the options say whether the container may write to it.
    #[test]
    fn the_mount_table_carries_a_row_per_mount_of_the_container() {
        let mounts = vec![
            block_device("/data", "ebs", Some(4)),
            ProcMount {
                container_path: "/shared".to_string(),
                read_only: true,
                filesystem: MountedFilesystem::Network {
                    source: "fs-0.efs.us-east-1.amazonaws.com:/".to_string(),
                    file_system_type: "nfs4".to_string(),
                },
            },
            ProcMount {
                container_path: "/scratch".to_string(),
                read_only: false,
                filesystem: MountedFilesystem::HostPath,
            },
        ];
        let devices = attached_devices(&mounts);
        let table = mount_table(&mounts, &devices);
        // (case, the row the table is expected to carry)
        let rows = [
            ("the container's own root", "overlay / overlay rw,relatime 0 0"),
            (
                "the proc filesystem itself",
                "proc /proc proc rw,nosuid,nodev,noexec,relatime 0 0",
            ),
            (
                "the attached block device",
                "/dev/nvme1n1 /data ext4 rw,relatime 0 0",
            ),
            (
                "the network filesystem, mounted read-only",
                "fs-0.efs.us-east-1.amazonaws.com:/ /shared nfs4 ro,relatime 0 0",
            ),
            ("the bind of the root filesystem", "overlay /scratch overlay rw,relatime 0 0"),
        ];
        for (case, row) in rows {
            assert!(
                table.lines().any(|written| written == row),
                "case {case:?}: expected the row {row:?}, got {table:?}"
            );
        }
        assert_eq!(
            table.lines().count(),
            5,
            "expected one row per mount beside the two the kernel mounts first, got {table:?}"
        );
    }

    /// RULE: a device is named once however many mount points show it, numbered after the
    /// namespace the task's own root storage takes, and `/proc/partitions` carries its capacity
    /// in 1024-byte blocks — with no row at all for a device whose capacity is not held.
    #[test]
    fn the_partition_table_names_each_attached_device_once_at_its_own_size() {
        // (case, the mounts, the rows the partition table is expected to carry)
        let rows: Vec<(&str, Vec<ProcMount>, Vec<&str>)> = vec![
            (
                "one volume mounted once",
                vec![block_device("/data", "ebs", Some(4))],
                vec![" 259        1    4194304 nvme1n1"],
            ),
            (
                "one volume mounted twice, which is one device",
                vec![
                    block_device("/data", "ebs", Some(1)),
                    block_device("/also", "ebs", Some(1)),
                ],
                vec![" 259        1    1048576 nvme1n1"],
            ),
            (
                "two volumes, numbered in the order they were declared",
                vec![
                    block_device("/first", "one", Some(2)),
                    block_device("/second", "two", Some(16384)),
                ],
                vec![
                    " 259        1    2097152 nvme1n1",
                    " 259        2 17179869184 nvme2n1",
                ],
            ),
            (
                "a volume whose size is not held",
                vec![block_device("/data", "ebs", None)],
                Vec::new(),
            ),
            ("no volume at all", Vec::new(), Vec::new()),
        ];
        for (case, mounts, expected) in rows {
            let table = partition_table(&attached_devices(&mounts));
            let written: Vec<&str> = table.lines().skip(2).collect();
            assert_eq!(
                written, expected,
                "case {case:?}: expected {expected:?}, got {written:?} in {table:?}"
            );
            assert!(
                table.starts_with(PARTITIONS_HEADER),
                "case {case:?}: expected the kernel's own header, got {table:?}"
            );
        }
    }

    /// RULE: the space a mounted filesystem reports is less than the capacity of the device
    /// under it, because the filesystem's own structures occupy part of it — and it scales with
    /// the device.
    #[test]
    fn a_filesystem_reports_a_little_under_the_device_it_is_on() {
        // (case, the device's blocks)
        let rows = [
            ("the smallest volume Amazon EBS creates", BLOCKS_PER_GIB),
            ("a four-gibibyte device", 4 * BLOCKS_PER_GIB),
            ("the largest volume Amazon EBS creates", 16_384 * BLOCKS_PER_GIB),
        ];
        for (case, device_blocks) in rows {
            let reported = filesystem_blocks(device_blocks);
            assert!(
                reported < device_blocks && reported > device_blocks / 2,
                "case {case:?}: expected a little under {device_blocks}, got {reported}"
            );
        }
        assert_eq!(
            filesystem_blocks(0),
            0,
            "a device of no blocks holds no filesystem"
        );
    }
}
