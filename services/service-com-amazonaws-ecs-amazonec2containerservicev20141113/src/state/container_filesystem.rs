// SPDX-License-Identifier: CC0-1.0

//! The FILESYSTEM one container's program runs over: the container's own writable layer, and
//! the task-definition volumes mounted into it.
//!
//! # The rule this module implements
//!
//! A container runs on a filesystem. Its own layer is writable and lives as long as the
//! container does — ONE layer, shared by every session that runs INSIDE that container
//! ([`ContainerLayer`]), so what the container's own program writes there is what a later
//! session of the same container reads back — and on top of it the agent MOUNTS the volumes
//! the task definition declares: `MountPoint$sourceVolume` is "the name of the volume to mount", `containerPath`
//! "the path on the container to mount the host volume at", and `readOnly` — "if this value
//! is `true`, the container has read-only access to the volume". So inside the container that
//! path IS a filesystem: a redirection into it creates a file, a utility reads the bytes back,
//! and a mount declared read-only refuses every write the way the kernel does, with EROFS,
//! while a read through the same mount still succeeds.
//!
//! WHICH files a mount shows is the volume's own, never a copy: two containers that mount the
//! same volume share one namespace, which is what makes a volume the thing data is handed
//! over through. Where those files live is [`super::container_volumes`]' to resolve — an
//! `efsVolumeConfiguration` volume's are the EFS file system's, held by the service that owns
//! it — and this module is what a program REACHES them through.
//!
//! # What a path resolves to
//!
//! A path is resolved the way a process resolves one: a relative path against the container's
//! working directory (`ContainerDefinition$workingDirectory`, "the working directory to run
//! commands inside the container in"), and `.`/`..` segments resolved before anything else is
//! decided — so a path cannot climb out of the mount it names into the volume's own parent.
//! The mount it lands in is the one with the LONGEST `containerPath` the path lies under,
//! which is how a mount inside another mount's directory shadows it; a path under no mount at
//! all is the container's own layer.
//!
//! What the two differ in is what a MISSING directory means, which is stated on
//! [`ContainerFilesystem::write`]: inside a mount the volume's namespace is wholly known, so a
//! write into a directory it does not hold fails as it does on a container, while the
//! container's own layer sits over a filesystem the image provides and this emulator holds
//! none of.
//!
//! # Bounds
//!
//! The container's layer is bounded by [`CONTAINER_LAYER_LIMITS`] and each volume by the
//! service that holds it. A write past a bound does not happen and is reported to the program
//! as the failure it is ([`FileError::NoSpace`]), so a container's program cannot grow this
//! process without a stated ceiling. No host path is opened, created or read: every entry is
//! one this process holds in memory.
//!
//! # What is accounted for
//!
//! Every read and write this filesystem performs for the container is COUNTED into that
//! container's run ([`super::container_consumption`]): the bytes a read answered and the bytes
//! a write stored, as they are performed, so the storage series over a cluster's tasks reports
//! the bytes their programs really moved through a filesystem
//! ([`super::container_usage`]). A filesystem given no accounting — the one a health-check
//! probe runs over, whose work is the agent's rather than the container's — counts into a
//! reading of its own that nothing samples.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ::service_com_amazonaws_efs_magnolioapiservice_v20150201::state::MountedFileSystem;
use ::service_common::posix_shell_files::{FileEntry, FileRefusal, ShellFiles};
use ::service_common::posix_shell_volume::{
    parent_path, resolved_path, EntryKind, ShellVolume, VolumeLimits, ROOT,
};

use super::container_consumption::ContainerConsumption;
use super::container_procfs::{
    device_of_mount, published_proc_files, MountedFilesystem, ProcMount, PROC_DIRECTORY,
};

/// How much ONE container's own writable layer holds. Every field is the EMULATOR'S number,
/// not a modelled quota (a task's `ephemeralStorage` is sized in gibibytes): the layer is this
/// process's memory, so what a container's program may leave in it is bounded here. A volume
/// mounted into the container is bounded by whoever holds the volume instead.
///
/// The BYTE ceiling is stated for what a container's program really allocates: a program
/// routinely writes a BALLAST — one file of a stated size, written so the container occupies the
/// memory or the storage a workload under test occupies ([`super::container_byte_copy`]) — and
/// the size such a file takes is mebibytes, not kibibytes. So it is the same figure the one
/// other in-process guest filesystem of this workspace holds for its caller-written bytes
/// (`::service_com_amazonaws_ec2_amazonec2::state::MAX_VOLUME_GUEST_BYTES`): an allocation a
/// real container's filesystem has room for is performed rather than refused for a ceiling below
/// it, and one past this is the short write a filesystem with no room answers
/// ([`FileError::NoSpace`]).
pub const CONTAINER_LAYER_LIMITS: VolumeLimits = VolumeLimits {
    files: 256,
    bytes: 64 * 1024 * 1024,
    path_bytes: 4096,
    directories: 256,
    device_lines: 0,
    device_line_bytes: 0,
};

/// How much ONE volume this emulator holds itself may hold — the volumes that are not another
/// service's file system ([`super::container_volumes`]). The EMULATOR'S number, under
/// [`CONTAINER_LAYER_LIMITS`]' rule applied to a volume rather than to a layer.
pub const TASK_VOLUME_LIMITS: VolumeLimits = VolumeLimits {
    files: 512,
    bytes: 1024 * 1024,
    path_bytes: 4096,
    directories: 512,
    device_lines: 0,
    device_line_bytes: 0,
};

/// The path the null device is at, which every container has: a write to it is discarded, as
/// the device is specified to.
const NULL_DEVICE: &str = "/dev/null";

/// The directory a container's program is in when its definition names none, which is the
/// root of its own filesystem.
pub const DEFAULT_WORKING_DIRECTORY: &str = ROOT;

/// The user and group a process of a container acts as when nothing narrows it, which is what
/// a listing reports for the files it creates.
const DEFAULT_OWNER: &str = "root";

/// How many bytes the writable layers of EVERY container this store holds may come to AT ONCE.
///
/// THIS NUMBER IS THE EMULATOR'S, and it is the bound on the PRODUCT the per-layer ceiling above
/// leaves open: one layer is held per container run, so without it the bytes a caller's task
/// definitions could make this process hold would be the number of runs times that ceiling. It is
/// the same figure the one other in-process guest filesystem of this workspace keeps for every
/// caller-written byte it holds at once
/// (`::service_com_amazonaws_ec2_amazonec2::state::guest_disk_io::MAX_GUEST_DATA_BYTES`), under
/// the same arrangement: a per-record ceiling for what ONE of them may hold, and this for all of
/// them together. A write that would take the layers past it does not happen and is reported as
/// the [`FileRefusal::NoSpace`] a filesystem with no room answers, and the room a container's
/// layer took comes back when the run holding it is forgotten ([`ContainerLayer::release`]).
pub const MAX_CONTAINER_LAYER_STORE_BYTES: u64 = 256 * 1024 * 1024;

/// The ROOM the writable layers of one store SHARE ([`MAX_CONTAINER_LAYER_STORE_BYTES`]): how
/// many bytes those layers hold between them right now.
///
/// Held by the store and cloned into every layer it mints ([`ContainerLayer::in_room`]), so each
/// layer can ask what the others are already holding before it grows. A layer minted outside a
/// store ([`ContainerLayer::new`]) has a room of its own and is bounded by its own ceiling alone.
#[derive(Debug, Clone, Default)]
pub struct ContainerLayerRoom {
    /// The bytes every layer sharing this room holds, as each of them last accounted for it.
    held: Arc<AtomicU64>,
}

/// A handle onto the writable layer of ONE container, shared by every session that runs
/// inside that container: the container's own program, and the health-check probes the agent
/// runs in it ([`super::container_health`]). A container has one filesystem, so a file the
/// program created is a file a probe of the same container finds — and one the program
/// removed is one it no longer finds.
#[derive(Debug, Clone)]
pub struct ContainerLayer {
    files: Arc<Mutex<ShellVolume>>,
    /// The room this layer shares with the other layers of the same store
    /// ([`ContainerLayerRoom`]).
    room: ContainerLayerRoom,
    /// How many bytes of that room this layer last accounted for, so what the OTHERS hold can be
    /// read off the room without walking them.
    counted: Arc<AtomicU64>,
}

impl Default for ContainerLayer {
    fn default() -> Self {
        Self::new()
    }
}

impl ContainerLayer {
    /// The layer of a container nothing has run in yet: the null device every container has,
    /// and nothing else — sharing its room with nothing, which is what a layer minted outside a
    /// store does ([`Self::in_room`] is what a store's own containers get).
    #[must_use]
    pub fn new() -> Self {
        Self::in_room(&ContainerLayerRoom::default())
    }

    /// The layer of such a container, sharing `room` with every other layer of the same store
    /// ([`MAX_CONTAINER_LAYER_STORE_BYTES`]).
    #[must_use]
    pub fn in_room(room: &ContainerLayerRoom) -> Self {
        Self {
            files: Arc::new(Mutex::new(Self::empty_tree())),
            room: room.clone(),
            counted: Arc::new(AtomicU64::new(0)),
        }
    }

    /// The TREE a container's layer starts as: the null device every container has, and nothing
    /// else, under the bounds one layer is held to ([`CONTAINER_LAYER_LIMITS`]).
    fn empty_tree() -> ShellVolume {
        let mut layer = ShellVolume::new(CONTAINER_LAYER_LIMITS);
        layer.add_discarding_device(NULL_DEVICE);
        layer
    }

    /// Hand this layer's TREE to `run` — a session RUNS IN a volume
    /// ([`::service_common::posix_shell_session::ShellSession::in_volume`]) rather than borrowing
    /// one — and put back the tree it answers with, so every file the session's commands wrote is
    /// the CONTAINER's from then on, exactly as the files its own program writes are.
    ///
    /// The tree is the container's one filesystem, so it is held for the whole run: another
    /// session of the same container waits for this one rather than working in a copy that would
    /// be dropped. A `run` that answers no tree leaves the container the empty one its layer was
    /// swapped for, which is what a session that consumed the tree left behind; what the layer
    /// holds is accounted for either way ([`Self::account`]).
    pub(super) fn in_volume<T>(
        &self,
        run: impl FnOnce(ShellVolume) -> (T, Option<ShellVolume>),
    ) -> T {
        let answered = {
            let mut held = self.files();
            let tree = ::std::mem::replace(&mut *held, Self::empty_tree());
            let (answered, left) = run(tree);
            if let Some(left) = left {
                *held = left;
            }
            answered
        };
        self.account();
        answered
    }

    /// The tree, with a lock poisoned by an earlier panic taken rather than propagated: the
    /// layer outlives the one session that was writing to it, so one failed write does not
    /// take the container's files with it.
    fn files(&self) -> MutexGuard<'_, ShellVolume> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many bytes this layer holds — the sum of what every file on it holds, which is
    /// memory this process is really holding for the container
    /// ([`super::container_consumption`]). The same sum [`ContainerFilesystem::layer_bytes`]
    /// reports for a session running over it.
    pub fn held_bytes(&self) -> u64 {
        self.files()
            .stored_files()
            .map(|(_, contents)| u64::try_from(contents.len()).unwrap_or(u64::MAX))
            .sum()
    }

    /// Whether this layer coming to hold `would_hold` bytes leaves the layers of the store
    /// inside the room they share ([`MAX_CONTAINER_LAYER_STORE_BYTES`]).
    fn admits(&self, would_hold: u64) -> bool {
        let others = self
            .room
            .held
            .load(Ordering::Acquire)
            .saturating_sub(self.counted.load(Ordering::Acquire));
        others.saturating_add(would_hold) <= MAX_CONTAINER_LAYER_STORE_BYTES
    }

    /// Bring this layer's share of that room up to date with what it holds now, which is what
    /// every write and every removal leaves it at.
    fn account(&self) {
        let now = self.held_bytes();
        let was = self.counted.swap(now, Ordering::AcqRel);
        if now >= was {
            self.room.held.fetch_add(now - was, Ordering::AcqRel);
        } else {
            self.room.held.fetch_sub(was - now, Ordering::AcqRel);
        }
    }

    /// Give this layer's share of the room back: the container it belonged to is gone, so the
    /// bytes it held are not held by anything any more
    /// ([`super::container_runtime`] forgets a run when its task is).
    pub(super) fn release(&self) {
        let was = self.counted.swap(0, Ordering::AcqRel);
        self.room.held.fetch_sub(was, Ordering::AcqRel);
    }
}

/// A handle onto the files ONE volume this emulator holds itself holds, shared by every
/// container that mounts it: what one container writes through its handle, another reads
/// through its own.
#[derive(Debug, Clone)]
pub struct VolumeFiles {
    files: Arc<Mutex<ShellVolume>>,
}

impl VolumeFiles {
    /// An empty volume — one nothing has written to yet.
    pub(super) fn new() -> Self {
        Self {
            files: Arc::new(Mutex::new(ShellVolume::new(TASK_VOLUME_LIMITS))),
        }
    }

    /// The tree, with a lock poisoned by an earlier panic taken rather than propagated: a
    /// volume outlives the container that was writing to it, so one failed write does not take
    /// the volume's data with it.
    fn files(&self) -> MutexGuard<'_, ShellVolume> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Where the files of one mount LIVE: a file system of the service that owns it, or storage
/// this emulator holds itself.
#[derive(Debug, Clone)]
pub enum MountedFiles {
    /// An Amazon EFS file system, whose files are held by that service beside the file system
    /// record they belong to.
    FileSystem(MountedFileSystem),
    /// A volume of this service's own store, held for the task or the container instance the
    /// volume's configuration says its data belongs to.
    Volume(VolumeFiles),
}

impl MountedFiles {
    /// The one tree this mount shows, whoever holds it.
    fn files(&self) -> MutexGuard<'_, ShellVolume> {
        match self {
            Self::FileSystem(file_system) => file_system.files(),
            Self::Volume(volume) => volume.files(),
        }
    }
}

/// ONE volume mounted into a container, as the container's own filesystem holds it.
#[derive(Debug, Clone)]
pub struct ContainerMount {
    /// `MountPoint$containerPath`: the path inside the container the volume is mounted at,
    /// resolved and with no trailing separator.
    container_path: String,
    /// The path INSIDE the volume's own tree that `container_path` shows — an access point's
    /// own root directory, or the `rootDirectory` the volume configuration named.
    source_root: String,
    /// `MountPoint$readOnly`: whether the container has read-only access to the volume.
    read_only: bool,
    /// The user and group a file of this mount belongs to, which an access point's
    /// `PosixUser` is what narrows.
    owner: FileOwner,
    /// Where the files are.
    files: MountedFiles,
    /// What this mount SHOWS the container — the device, the filesystem type and the capacity
    /// its row of the container's own mount table carries ([`super::container_procfs`]).
    filesystem: MountedFilesystem,
}

/// The user and group a filesystem entry belongs to, as a listing of it reports them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileOwner {
    /// The owning user: a name where the container has one, and otherwise the id itself,
    /// which is what a listing reports for an id no name is held for.
    pub user: String,
    /// The owning group, read the same way.
    pub group: String,
}

impl Default for FileOwner {
    fn default() -> Self {
        Self {
            user: DEFAULT_OWNER.to_string(),
            group: DEFAULT_OWNER.to_string(),
        }
    }
}

impl FileOwner {
    /// The owner a POSIX user id and group id name, which is how a listing reports an
    /// identity the container holds no name for.
    pub fn of_ids(uid: i64, gid: i64) -> Self {
        Self {
            user: uid.to_string(),
            group: gid.to_string(),
        }
    }
}

impl ContainerMount {
    /// The mount of `files` at `container_path`, rooted at `source_root` inside that volume,
    /// read-only when `read_only`, whose files belong to `owner`.
    ///
    /// The volume's root directory is MADE as the mount is attached: a file system's own root
    /// exists, and an access point's "root directory ... is created" when the access point is
    /// used, so the directory a mount is rooted at is a directory from the mount on.
    pub fn attach(
        container_path: &str,
        source_root: &str,
        read_only: bool,
        owner: FileOwner,
        files: MountedFiles,
    ) -> Option<Self> {
        let container_path = resolved_path(container_path)?;
        let source_root = resolved_path(source_root)?;
        if !files.files().make_directories(&source_root) {
            // The volume will not hold the directory the mount is rooted at, so there is
            // nothing to mount: reported as no mount at all rather than as an empty one.
            return None;
        }
        Some(Self {
            container_path,
            source_root,
            read_only,
            owner,
            files,
            // A mount of storage this emulator holds itself, until the side that resolved the
            // volume states what it attached ([`Self::showing`]).
            filesystem: MountedFilesystem::HostPath,
        })
    }

    /// This mount SHOWING `filesystem` — the statement of the side that resolved the volume
    /// about the storage it attached, which is what the container's mount table reports
    /// ([`super::container_procfs`]).
    #[must_use]
    pub fn showing(mut self, filesystem: MountedFilesystem) -> Self {
        self.filesystem = filesystem;
        self
    }

    /// How many bytes this mount's own tree holds — the sum of what every file of it holds,
    /// which is the space used on the filesystem it shows.
    fn held_bytes(&self) -> u64 {
        self.files
            .files()
            .stored_files()
            .map(|(_, contents)| u64::try_from(contents.len()).unwrap_or(u64::MAX))
            .sum()
    }

    /// The path inside the volume that `path` — already resolved, inside this mount — names.
    fn source_of(&self, path: &str) -> String {
        let relative = path
            .strip_prefix(&self.container_path)
            .unwrap_or_default()
            .trim_start_matches('/');
        if relative.is_empty() {
            return self.source_root.clone();
        }
        if self.source_root.ends_with('/') {
            return format!("{}{relative}", self.source_root);
        }
        format!("{}/{relative}", self.source_root)
    }

    /// Whether the resolved `path` lies in this mount — the mount point itself, or anything
    /// under it.
    fn holds(&self, path: &str) -> bool {
        if self.container_path == ROOT {
            return true;
        }
        match path.strip_prefix(self.container_path.as_str()) {
            Some("") => true,
            // Only a SEPARATOR after the mount point means the path is under it: `/datax` is
            // not inside the mount at `/data`.
            Some(under) => under.starts_with('/'),
            None => false,
        }
    }
}

/// The filesystem ONE container's program runs over. See the module docs.
///
/// Cloning one is another HANDLE on the same filesystem — the container's own layer and the very
/// volumes mounted into it, each shared through its own handle ([`ContainerLayer`]) — so a server
/// the container's program started reads and writes the files that program wrote, rather than a
/// copy of them ([`super::container_servers`]).
#[derive(Debug, Clone)]
pub struct ContainerFilesystem {
    /// The container's OWN writable layer: what it writes outside every mount, which lives
    /// as long as the container does and is shared by every session that runs in it
    /// ([`ContainerLayer`]).
    layer: ContainerLayer,
    /// The volumes mounted into it, LONGEST `containerPath` first, so the mount a path lands
    /// in is the deepest one holding it.
    mounts: Vec<ContainerMount>,
    /// The same mounts in the order the container DECLARED them, which is the order the task's
    /// volumes were attached in and so the order the mount table publishes them
    /// ([`super::container_procfs`]).
    proc_mounts: Vec<ProcMount>,
    /// What the kernel PUBLISHES to the container about those mounts, each as the whole file a
    /// program reads: read-only to the container, and held beside the trees it may write
    /// ([`super::container_procfs::published_proc_files`]).
    published: BTreeMap<String, String>,
    /// `ContainerDefinition$workingDirectory`, which a relative path is resolved against.
    working_directory: String,
    /// Where the bytes this filesystem reads and writes for the container are accounted for
    /// ([`super::container_consumption`]) — the accounting of the container's RUN, which the
    /// collections that report its storage sample.
    accounting: Arc<ContainerConsumption>,
}

impl Default for ContainerFilesystem {
    fn default() -> Self {
        Self::new(None, Vec::new())
    }
}

impl ContainerFilesystem {
    /// The filesystem of a container whose definition names `working_directory`, with
    /// `mounts` attached.
    ///
    /// The layer starts as a container's does: the null device, and the directory each mount
    /// point is at — a mount point is a directory of the container's own filesystem that the
    /// volume is mounted over, so the path above a mount is one the program can list.
    pub fn new(working_directory: Option<&str>, mounts: Vec<ContainerMount>) -> Self {
        Self::on_layer(ContainerLayer::new(), working_directory, mounts)
    }

    /// The filesystem of the container whose own writable layer is `layer`, with `mounts`
    /// attached and `working_directory` as the directory a relative path is resolved against.
    ///
    /// Every session that runs INSIDE one container is given that container's layer, so the
    /// files one of them leaves there are the files the next one sees: the container's own
    /// program writes its page and its marker files, and the agent's health-check probe reads
    /// exactly those ([`super::container_health`]).
    pub fn on_layer(
        layer: ContainerLayer,
        working_directory: Option<&str>,
        mut mounts: Vec<ContainerMount>,
    ) -> Self {
        {
            let mut files = layer.files();
            for mount in &mounts {
                let _ = files.make_directories(&mount.container_path);
            }
        }
        // What the kernel publishes about the container's own mounts, taken in the order the
        // container DECLARED them — the order the volumes were attached in — before the list is
        // reordered for path resolution below ([`super::container_procfs`]).
        let proc_mounts: Vec<ProcMount> = mounts
            .iter()
            .map(|mount| ProcMount {
                container_path: mount.container_path.clone(),
                read_only: mount.read_only,
                filesystem: mount.filesystem.clone(),
            })
            .collect();
        let published = published_proc_files(&proc_mounts)
            .into_iter()
            .map(|(path, contents)| (path.to_string(), contents))
            .collect();
        // Longest first: a path is matched against the deepest mount that holds it.
        mounts.sort_by(|left, right| {
            right
                .container_path
                .len()
                .cmp(&left.container_path.len())
                .then_with(|| left.container_path.cmp(&right.container_path))
        });
        let working_directory = working_directory
            .map(str::trim)
            .filter(|directory| directory.starts_with('/'))
            .unwrap_or(DEFAULT_WORKING_DIRECTORY)
            .to_string();
        Self {
            layer,
            mounts,
            proc_mounts,
            published,
            working_directory,
            accounting: Arc::new(ContainerConsumption::new()),
        }
    }

    /// This filesystem accounting the bytes it reads and writes into `accounting` — the
    /// accounting of the container's run ([`super::container_consumption`]).
    #[must_use]
    pub fn accounting_into(mut self, accounting: Arc<ContainerConsumption>) -> Self {
        self.accounting = accounting;
        self
    }

    /// `ContainerDefinition$workingDirectory`, "the working directory to run commands inside
    /// the container in", which is also the directory a server the program starts serves when
    /// the invocation names none ([`super::container_servers`]).
    #[must_use]
    pub fn working_in(&self) -> &str {
        &self.working_directory
    }

    /// Whether this container has any volume mounted into it at all.
    pub fn has_mounts(&self) -> bool {
        !self.mounts.is_empty()
    }

    /// Whether `path` lands inside a volume MOUNTED into this container, as against on the
    /// container's own writable layer: the two are different filesystems, and what is known
    /// about each of them is different ([`super::container_process`]).
    pub fn is_in_a_mount(&self, path: &str) -> bool {
        self.locate(path)
            .is_some_and(|located| located.mount.is_some())
    }

    /// The FILESYSTEM `path` lies on, for a path inside a mount whose own block device this
    /// emulator holds the capacity of — a managed Amazon EBS volume — and `None` for every
    /// other path: the container's own layer, whose size is the task's ephemeral storage
    /// ([`super::container_process`]), and a mount this emulator holds no capacity for.
    ///
    /// What `df` reports for such a path ([`super::container_process::mounted_storage_report`]):
    /// the device the filesystem is on, the space it has and what it holds now.
    pub fn mounted_storage_at(&self, path: &str) -> Option<MountedStorage> {
        let located = self.locate(path)?;
        let mount = self.mounts.get(located.mount?)?;
        let device = device_of_mount(&self.proc_mounts, &mount.container_path)?;
        Some(MountedStorage {
            device: device.path(),
            mount_point: mount.container_path.clone(),
            device_blocks: device.blocks()?,
            used_bytes: mount.held_bytes(),
        })
    }

    /// What the kernel PUBLISHES at `path`, and `None` for a path it publishes nothing at.
    ///
    /// A volume mounted over the directory the kernel publishes under shadows what is published
    /// there, exactly as mounting over a directory shadows what it held: the mount is then what
    /// a path under it reads.
    fn published(&self, path: &str) -> Option<&String> {
        let resolved = self.resolve(path)?;
        if self.mounts.iter().any(|mount| mount.holds(&resolved)) {
            return None;
        }
        self.published.get(&resolved)
    }

    /// Whether `path` is the directory the kernel publishes those files under, which a program
    /// can list and nothing can write in.
    fn is_published_directory(&self, path: &str) -> bool {
        self.resolve(path).as_deref() == Some(PROC_DIRECTORY)
            && !self.mounts.iter().any(|mount| mount.holds(PROC_DIRECTORY))
    }

    /// Hand the TREE of the container's own writable layer to `run` and put back what it answers
    /// with ([`ContainerLayer::in_volume`]): the seam a session that is not this one runs a
    /// program of the container in — the script a request to its server names
    /// ([`super::container_cgi`]) — so what that program writes is the container's filesystem
    /// from then on.
    ///
    /// The tree is the LAYER's: a path inside a volume mounted into the container lives in that
    /// volume's own tree and is not part of it (see this module's docs).
    pub(super) fn in_layer_volume<T>(
        &self,
        run: impl FnOnce(ShellVolume) -> (T, Option<ShellVolume>),
    ) -> T {
        self.layer.in_volume(run)
    }

    /// How many bytes the container's own writable LAYER holds — the sum of what every file
    /// on it holds, which is what the space on that filesystem is reported as used
    /// ([`super::container_process`]).
    pub fn layer_bytes(&self) -> u64 {
        self.layer.held_bytes()
    }

    /// `path` as a process of this container resolves it: a relative path against the
    /// container's working directory, with `.` and `..` segments resolved — and `None` for a
    /// path no filesystem here accepts.
    fn resolve(&self, path: &str) -> Option<String> {
        if path.starts_with('/') {
            return resolved_path(path);
        }
        if self.working_directory.ends_with('/') {
            return resolved_path(&format!("{}{path}", self.working_directory));
        }
        resolved_path(&format!("{}/{path}", self.working_directory))
    }

    /// Which store holds `path`, and the path inside that store — the mount it lands in, or
    /// the container's own layer.
    fn locate(&self, path: &str) -> Option<Located> {
        let resolved = self.resolve(path)?;
        for (index, mount) in self.mounts.iter().enumerate() {
            if mount.holds(&resolved) {
                return Some(Located {
                    mount: Some(index),
                    path: mount.source_of(&resolved),
                });
            }
        }
        Some(Located {
            mount: None,
            path: resolved,
        })
    }

    /// Run `read` over the tree `path` lives in, with the path inside that tree.
    fn in_tree<T>(&self, path: &str, read: impl FnOnce(&ShellVolume, &str) -> T) -> Option<T> {
        let located = self.locate(path)?;
        match located.mount {
            Some(index) => {
                let mount = self.mounts.get(index)?;
                let files = mount.files.files();
                Some(read(&files, &located.path))
            }
            None => {
                let files = self.layer.files();
                Some(read(&files, &located.path))
            }
        }
    }

    /// Run `write` over the tree `path` lives in, unless that tree is mounted read-only.
    fn in_writable_tree<T>(
        &mut self,
        path: &str,
        write: impl FnOnce(&mut ShellVolume, &str) -> T,
    ) -> Result<T, FileRefusal> {
        let located = self.locate(path).ok_or(FileRefusal::NotFound)?;
        match located.mount {
            Some(index) => {
                let mount = self.mounts.get(index).ok_or(FileRefusal::NotFound)?;
                if mount.read_only {
                    // "If this value is `true`, the container has read-only access to the
                    // volume": the kernel refuses every write to it.
                    return Err(FileRefusal::ReadOnly);
                }
                let mut files = mount.files.files();
                Ok(write(&mut files, &located.path))
            }
            None => {
                let mut files = self.layer.files();
                Ok(write(&mut files, &located.path))
            }
        }
    }

    /// Whether writing `text` at `path` on the container's own LAYER leaves the layers of this
    /// store inside the room they share ([`MAX_CONTAINER_LAYER_STORE_BYTES`]): what the layer
    /// holds now, less what the file being replaced holds (a write that APPENDS replaces
    /// nothing), plus the bytes being written.
    fn layer_admits(&self, path: &str, text: &str, append: bool) -> bool {
        let replaced = if append {
            0
        } else {
            self.in_tree(path, |files, path| files.read(path))
                .flatten()
                .map_or(0, |held| u64::try_from(held.len()).unwrap_or(u64::MAX))
        };
        let would_hold = self
            .layer
            .held_bytes()
            .saturating_sub(replaced)
            .saturating_add(u64::try_from(text.len()).unwrap_or(u64::MAX));
        self.layer.admits(would_hold)
    }
}

/// The container's filesystem AS A SESSION REACHES IT
/// ([`::service_common::posix_shell_files`]): what the utilities a program names work over, so
/// `cat`, `ls`, `mkdir`, `touch` and `rm` are the one reading of those utilities this workspace
/// has, performed over a container's own layer and its mounts.
impl ShellFiles for ContainerFilesystem {
    /// What reading `path` answers, or the error a read of it fails with: nothing at that
    /// path, or a directory, which is not something to read bytes out of.
    fn read(&self, path: &str) -> Result<String, FileRefusal> {
        // What the KERNEL publishes to the container is read first: those paths are the
        // kernel's own and no tree of the container holds them ([`super::container_procfs`]).
        if let Some(published) = self.published(path) {
            let published = published.clone();
            self.accounting.record_storage_read(published.len());
            return Ok(published);
        }
        if self.is_directory(path) {
            return Err(FileRefusal::IsADirectory);
        }
        let read = self
            .in_tree(path, |files, path| files.read(path))
            .flatten()
            .ok_or(FileRefusal::NotFound)?;
        // The bytes a read really answered, counted into the container's run.
        self.accounting.record_storage_read(read.len());
        Ok(read)
    }

    /// Write `text` at `path`, replacing what is there or APPENDING to it — the two forms an
    /// output redirection opens a file in.
    ///
    /// The path is resolved before anything else is decided, which is the order the kernel
    /// decides them in: a directory is [`FileRefusal::IsADirectory`] and a path whose directory
    /// is a FILE is [`FileRefusal::NotADirectory`] whether or not the mount is read-only, a
    /// mount that is read-only then refuses the write with [`FileRefusal::ReadOnly`], and a
    /// tree that will hold no more answers [`FileRefusal::NoSpace`].
    ///
    /// WHERE the write lands decides what a MISSING directory above it means. Inside a mount
    /// the namespace is the volume's own and wholly known, so a write whose directory the
    /// volume does not hold fails with [`FileRefusal::NotFound`], exactly as it does on a
    /// container. In the container's own layer it does not: that layer sits over the
    /// filesystem the container's IMAGE provides, which this emulator holds none of, so it
    /// cannot say that a directory the image provides is missing — the directories above such
    /// a write are made with it. Nothing is invented for a READ: a path nothing wrote is still
    /// a path this filesystem holds nothing at.
    fn write(&mut self, path: &str, text: &str, append: bool) -> Result<(), FileRefusal> {
        // A file the kernel publishes is not the container's to write: the procfs it is on is
        // not a filesystem a program stores bytes in ([`super::container_procfs`]).
        if self.published(path).is_some() || self.is_published_directory(path) {
            return Err(FileRefusal::ReadOnly);
        }
        if self.is_directory(path) {
            return Err(FileRefusal::IsADirectory);
        }
        let located = self.locate(path).ok_or(FileRefusal::NotFound)?;
        let resolved = self.resolve(path).ok_or(FileRefusal::NotFound)?;
        if let Some(parent) = parent_path(&resolved) {
            if self.is_file(&parent) {
                return Err(FileRefusal::NotADirectory);
            }
            if !self.is_directory(&parent) {
                if located.mount.is_some() {
                    return Err(FileRefusal::NotFound);
                }
                self.make_directories(&parent)?;
            }
        }
        if located.mount.is_none() && !self.layer_admits(path, text, append) {
            // The layers of this store hold as much as they may between them
            // ([`MAX_CONTAINER_LAYER_STORE_BYTES`]), which is a filesystem with no room left.
            return Err(FileRefusal::NoSpace);
        }
        let wrote = self.in_writable_tree(path, |files, path| files.write(path, text, append))?;
        if located.mount.is_none() {
            self.layer.account();
        }
        if wrote {
            // The bytes a write really stored, counted into the container's run; a write that
            // did not happen moved none.
            self.accounting.record_storage_write(text.len());
            Ok(())
        } else {
            Err(FileRefusal::NoSpace)
        }
    }

    /// Make `path` a directory, with every directory above it — what `mkdir -p` does.
    fn make_directories(&mut self, path: &str) -> Result<(), FileRefusal> {
        if self.is_file(path) {
            return Err(FileRefusal::NotADirectory);
        }
        if self.is_directory(path) {
            return Ok(());
        }
        let made = self.in_writable_tree(path, |files, path| files.make_directories(path))?;
        if made {
            Ok(())
        } else {
            Err(FileRefusal::NoSpace)
        }
    }

    /// Remove the file at `path`.
    fn remove_file(&mut self, path: &str) -> Result<(), FileRefusal> {
        // Neither is it the container's to remove, for the same reason.
        if self.published(path).is_some() {
            return Err(FileRefusal::ReadOnly);
        }
        if self.is_directory(path) {
            return Err(FileRefusal::IsADirectory);
        }
        if !self.is_file(path) {
            return Err(FileRefusal::NotFound);
        }
        let removed = self.in_writable_tree(path, |files, path| files.remove_file(path))?;
        if removed {
            // What the layer no longer holds is room its store's other layers may use
            // ([`MAX_CONTAINER_LAYER_STORE_BYTES`]).
            self.layer.account();
            Ok(())
        } else {
            Err(FileRefusal::NotFound)
        }
    }

    /// Whether this filesystem holds anything at `path`.
    fn exists(&self, path: &str) -> bool {
        if self.published(path).is_some() || self.is_published_directory(path) {
            return true;
        }
        self.in_tree(path, |files, path| files.exists(path))
            .unwrap_or(false)
    }

    /// Whether `path` is a regular file of this filesystem.
    fn is_file(&self, path: &str) -> bool {
        if self.published(path).is_some() {
            return true;
        }
        self.in_tree(path, |files, path| files.is_file(path))
            .unwrap_or(false)
    }

    /// Whether `path` is a directory of this filesystem.
    fn is_directory(&self, path: &str) -> bool {
        if self.is_published_directory(path) {
            return true;
        }
        if self.published(path).is_some() {
            return false;
        }
        self.in_tree(path, |files, path| files.is_directory(path))
            .unwrap_or(false)
    }

    /// Whether a write to `path` would be performed at all, which is what `test -w` asks:
    /// false for a path on a read-only mount, one a directory holds, and one inside a mount
    /// whose own directory the volume does not hold.
    fn writable(&self, path: &str) -> bool {
        if self.published(path).is_some() || self.is_published_directory(path) {
            return false;
        }
        let Some(located) = self.locate(path) else {
            return false;
        };
        if self.is_directory(path) {
            return false;
        }
        if let Some(parent) = self.resolve(path).as_deref().and_then(parent_path) {
            if self.is_file(&parent) {
                return false;
            }
            // Inside a mount the volume's namespace is wholly known, so a missing directory
            // is a write that would not happen; in the container's own layer it is made with
            // the write ([`Self::write`]).
            if located.mount.is_some() && !self.is_directory(&parent) {
                return false;
            }
        }
        located
            .mount
            .and_then(|index| self.mounts.get(index))
            .is_none_or(|mount| !mount.read_only)
    }

    /// What this filesystem holds at `path`, as a long listing reports it — and `None` for a
    /// path it holds nothing at.
    ///
    /// The owner is the mount's: a file of a volume mounted through an access point belongs to
    /// the identity that access point applies, and one of the container's own layer to the
    /// process that wrote it.
    fn entry(&self, path: &str) -> Option<FileEntry> {
        // A file the kernel publishes carries no size of its own: its contents are produced
        // when it is read, which is what a listing of one reports.
        if self.published(path).is_some() {
            return Some(FileEntry {
                kind: EntryKind::File,
                size: 0,
                modified: ::std::time::SystemTime::now(),
                user: DEFAULT_OWNER.to_string(),
                group: DEFAULT_OWNER.to_string(),
            });
        }
        let located = self.locate(path)?;
        let (facts, owner) = match located.mount {
            Some(index) => {
                let mount = self.mounts.get(index)?;
                let facts = mount.files.files().facts(&located.path)?;
                (facts, mount.owner.clone())
            }
            None => (self.layer.files().facts(&located.path)?, FileOwner::default()),
        };
        Some(FileEntry {
            kind: facts.kind,
            size: facts.size,
            modified: facts.modified,
            user: owner.user,
            group: owner.group,
        })
    }

    /// The names of the entries directly under the directory `path`, sorted — what a listing
    /// of a directory names. Empty for a path that is not a directory.
    fn entry_names(&self, path: &str) -> Vec<String> {
        if self.is_published_directory(path) {
            // What the kernel publishes under it, as the names a listing of that directory
            // writes.
            return self
                .published
                .keys()
                .filter_map(|published| published.strip_prefix(&format!("{PROC_DIRECTORY}/")))
                .map(str::to_string)
                .collect();
        }
        self.in_tree(path, |files, path| files.entry_names(path))
            .unwrap_or_default()
    }
}

/// The FILESYSTEM a path inside a mount lies on, as the utility that reports the space on one
/// writes it ([`super::container_process::mounted_storage_report`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountedStorage {
    /// The block device the filesystem is on, as the container names it.
    pub device: String,
    /// Where it is mounted.
    pub mount_point: String,
    /// The device's capacity in 1024-byte blocks.
    pub device_blocks: u64,
    /// How many bytes the filesystem holds now.
    pub used_bytes: u64,
}

/// Which store a path lives in, and the path inside that store.
#[derive(Debug)]
struct Located {
    /// The index into [`ContainerFilesystem::mounts`] of the mount holding it, and `None` for
    /// the container's own layer.
    mount: Option<usize>,
    /// The path inside that store.
    path: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    impl ContainerLayerRoom {
        /// How many bytes the layers sharing this room hold between them, for a test that
        /// follows the accounting.
        fn held_bytes(&self) -> u64 {
            self.held.load(Ordering::Acquire)
        }
    }

    /// RULE: what a container's layer holds counts into the ROOM the layers of its store share,
    /// whichever layer wrote it — and a layer that is released gives its share back, so the
    /// bound is on the layers together and not on each of them alone.
    #[test]
    fn a_layer_s_bytes_count_into_the_room_its_store_s_layers_share() {
        let room = ContainerLayerRoom::default();
        let first = ContainerLayer::in_room(&room);
        let second = ContainerLayer::in_room(&room);
        assert_eq!(
            room.held_bytes(),
            0,
            "a store whose containers have written nothing holds nothing"
        );
        // (case, the layer written to, the bytes written there, what the room holds afterwards)
        let mut files = ContainerFilesystem::on_layer(first.clone(), None, Vec::new());
        files
            .write("/held", "0123456789", false)
            .expect("the write was performed");
        assert_eq!(
            room.held_bytes(),
            10,
            "expected the first layer's bytes in the room, got {}",
            room.held_bytes()
        );
        let mut others = ContainerFilesystem::on_layer(second.clone(), None, Vec::new());
        others
            .write("/held", "01234", false)
            .expect("the write was performed");
        assert_eq!(
            room.held_bytes(),
            15,
            "expected both layers' bytes in the room, got {}",
            room.held_bytes()
        );
        // A file the program removes is room the other layers may use again.
        others
            .remove_file("/held")
            .expect("the removal was performed");
        assert_eq!(
            room.held_bytes(),
            10,
            "expected the removed bytes back, got {}",
            room.held_bytes()
        );
        // ... and so is the whole of a layer whose run is forgotten.
        first.release();
        assert_eq!(
            room.held_bytes(),
            0,
            "expected a released layer to give its whole share back, got {}",
            room.held_bytes()
        );
    }
}

