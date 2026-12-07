// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-datasync-fmrsservice service.
//!
//! This module owns the DataSync resources the handlers in `src/ops/` share —
//! activated agents, transfer locations, transfer tasks and task executions — plus the
//! pieces of behaviour that cannot live in any single operation file:
//!
//! * the agents this account has activated and the one resolution every operation that
//!   names one shares ([`agents`]), so a read, a rename and a delete refuse an ARN no
//!   agent answers to in the same words.
//!
//! * [`ComAmazonawsDatasyncFmrsserviceState::advance_clock`], which materialises the
//!   transitions the clock has already made due (an execution walking its phases, and
//!   the task it belongs to leaving `RUNNING` when it ends). Every handler calls it
//!   before reading or writing,
//!   so a reporting operation reports what the clock already owed and nothing more.
//! * the WORK each phase of a task execution does, and what it established
//!   ([`transfer`]): the objects the two locations hold, the bytes moved between them
//!   and the per-phase outcome every observer of an execution reads.
//! * the task report a run writes when it ENDS ([`task_report`]), which is the object every
//!   observer of that run's `ReportResult` is told about.
//! * whether this service can assume a bucket access role a request names
//!   ([`bucket_access_role`]), which every operation that takes one resolves before it
//!   writes anything.
//! * whether the Amazon EFS file system a location names is one that service HOLDS
//!   ([`efs_file_system`]), resolved before an Amazon EFS location is stored, so a
//!   location is never minted on a reference no transfer could reach.
//! * the modelled defaults ([`default_options`]) and the per-execution overlay
//!   ([`overlay_options`]) that `CreateTask`, `StartTaskExecution` and the two
//!   `Describe*` operations must agree on.
//! * the paging and filtering every `List*` operation shares ([`listing`]): the opaque
//!   cursor, the page size and the modelled comparison operators.
//! * the tags every taggable resource carries and how a tagging call reaches them
//!   ([`tagging`]), which `TagResource`, `UntagResource` and `ListTagsForResource` all
//!   go through.
//! * the object storage location members a `CreateLocationObjectStorage` and an
//!   `UpdateLocationObjectStorage` have to resolve the same way
//!   ([`DEFAULT_SERVER_PROTOCOL`], [`default_server_port`] and
//!   [`ComAmazonawsDatasyncFmrsserviceState::object_storage_secret`]).
//!
//! Resource ids are minted from monotonic counters held here, so every ARN this
//! service hands out is also stored here and can be resolved again.

pub mod agents;
pub mod bucket_access_role;
pub mod efs_file_system;
pub mod listing;
pub mod tagging;
pub mod task_report;
pub mod transfer;

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};

use crate::ops::types::{
    AzureFederatedIdentityConfig, CmkSecretConfig, CustomSecretConfig, Ec2Config, FilterRule,
    HdfsNameNode, InvalidRequestException, ManagedSecretConfig, ManifestConfig, NfsMountOptions,
    ObjectStorageFederatedIdentityConfig, Options, QopConfiguration, S3Config, SmbMountOptions,
    TagListEntry, TaskReportConfig, TaskSchedule, TaskScheduleDetails,
};

/// How long each clock-owed transition of a task execution takes.
///
/// One span per phase of a run, counted from the moment the run BEGAN: `LAUNCHING` ->
/// `PREPARING` -> `TRANSFERRING` -> `VERIFYING` -> the terminal status. It is never
/// zero, so a caller acting immediately after a start still observes the transient
/// phase, and nothing sleeps: the instants are stored and every phase is a function of
/// the clock.
///
/// One span is also what a run a caller STOPS spends being stopped ([`Cancellation`]), so a
/// caller that acts straight after the stop still sees the run being stopped.
///
/// A transfer TASK owes no such transition. `CreateTask` does the whole of this
/// service's task validation before it answers — it resolves both locations, assumes
/// every role the configuration names and rejects a contradictory set of options — so a
/// task it accepted is already validated and its first read reports it `AVAILABLE`.
pub const TRANSITION_SPAN: Duration = Duration::from_millis(300);

/// What this service reads the clock as: the instant every transition it owes is compared
/// against.
///
/// The emulator's own clock ([`service_common::clock`]), never the process clock, so one
/// emulator's owed transitions can be held still or crossed deliberately rather than only
/// by waiting. Running by default, so a span passes for a caller of the served emulator
/// exactly as it did before.
pub fn clock_now<Eng: Send + Sync + 'static>(engine: &Eng) -> Instant {
    ::service_common::clock::now(engine)
}

/// One moment on both of the clocks this service keeps time by.
///
/// A due instant has to be compared on a monotonic clock, and a timestamp a response
/// reports has to be a wall-clock time, so a moment a schedule is built from carries both
/// readings of the same moment and the two never drift apart.
#[derive(Debug, Clone, Copy)]
pub struct Moment {
    /// This moment on the emulator's clock ([`clock_now`]), which every due instant is
    /// compared against.
    pub instant: Instant,
    /// The same moment as the wall-clock time a timestamp member reports.
    pub wall: SystemTime,
}

impl Moment {
    /// The moment `instant` on the emulator's clock stands at, which is the wall-clock time
    /// `wall`.
    pub fn new(instant: Instant, wall: SystemTime) -> Self {
        Self { instant, wall }
    }

    /// The moment `span` after this one, on both clocks. A span that would run off the end
    /// of either clock's range — which no span this service records comes near — leaves
    /// that reading where it stands rather than failing.
    pub fn after(self, span: Duration) -> Self {
        Self {
            instant: self.instant.checked_add(span).unwrap_or(self.instant),
            wall: self.wall.checked_add(span).unwrap_or(self.wall),
        }
    }
}

/// The region segment to use when a request carries no SigV4 credential scope to read
/// one from (an unsigned request to the emulator).
pub const DEFAULT_REGION: &str = "us-east-1";

/// The longest credential-scope region segment this service will carry into an ARN. No
/// published region identifier comes close, and the segment ends up in every ARN the
/// service stores, so a longer one is treated like a scope it could not read at all.
pub const MAX_REGION_LENGTH: usize = 64;

/// The `datasync` ARN namespace, as the Smithy model's `awsService` trait declares it.
const ARN_NAMESPACE: &str = "datasync";

/// The ARN namespace of the service that holds a location's access credentials, as the
/// modelled `SecretArn` pattern spells it
/// (`^(arn:…:secretsmanager:<region>:<account>:secret:.*|)$`).
const SECRETS_MANAGER_ARN_NAMESPACE: &str = "secretsmanager";

/// What the name of a secret DataSync manages on a caller's behalf opens with.
///
/// A secret a service manages for a caller is named in a namespace reserved for that
/// service — the service's own prefix, then `!`, then the identifier it tells its secrets
/// apart by — which is what keeps such a secret distinguishable from one the caller
/// created itself and is why the two cannot collide.
const MANAGED_SECRET_NAME_PREFIX: &str = "datasync!";

/// A `List*` operation's page size when the request declares none.
///
/// `MaxResults` is modelled `0..100` on every one of this service's list operations, so
/// 100 is the largest page the service will ever return and is what an unspecified page
/// size resolves to.
pub const LIST_DEFAULT_PAGE_SIZE: usize = 100;

/// A RESOURCE GUARD, not an AWS-published quota: every create call appends one record to
/// one of this service's stores, which live in memory for the lifetime of the process and
/// never expire (only a `Delete*` call removes anything), so each store needs a ceiling of its
/// own. A create that would take a store past its ceiling is refused with the modelled
/// client error — see [`ResourceStore`] and
/// [`ComAmazonawsDatasyncFmrsserviceState::at_capacity`] — rather than growing the map.
pub const MAX_LOCATIONS: usize = 10_000;

/// The ceiling on stored transfer tasks. See [`MAX_LOCATIONS`]. The agent store's own
/// ceiling is [`agents::MAX_AGENTS`].
pub const MAX_TASKS: usize = 10_000;

/// The ceiling on stored task executions. See [`MAX_LOCATIONS`]. It also bounds the
/// `execution_arns` a single task remembers, because every ARN in that list names an
/// execution this store holds.
pub const MAX_TASK_EXECUTIONS: usize = 10_000;

/// One of the per-request stores a create call grows, for asking whether it is full.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceStore {
    Agents,
    Locations,
    Tasks,
    TaskExecutions,
}

impl ResourceStore {
    /// How many records this store holds at most.
    const fn ceiling(self) -> usize {
        match self {
            Self::Agents => agents::MAX_AGENTS,
            Self::Locations => MAX_LOCATIONS,
            Self::Tasks => MAX_TASKS,
            Self::TaskExecutions => MAX_TASK_EXECUTIONS,
        }
    }

    /// How a refusal names what this store holds.
    const fn resources(self) -> &'static str {
        match self {
            Self::Agents => "agents",
            Self::Locations => "transfer locations",
            Self::Tasks => "transfer tasks",
            Self::TaskExecutions => "task executions",
        }
    }
}

/// What kind of storage a transfer location addresses.
///
/// Only the kinds an implemented `CreateLocation*` can mint are listed; the still
/// scaffolded ones will each add their own variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationKind {
    /// An Amazon S3 bucket or access point.
    S3,
    /// A Microsoft Azure Blob Storage container.
    AzureBlob,
    /// A self-managed or third-party object storage system.
    ObjectStorage,
    /// An Amazon EFS file system.
    Efs,
    /// A Network File System file server an agent mounts.
    Nfs,
    /// A Server Message Block file server an agent mounts.
    Smb,
    /// A Hadoop Distributed File System cluster an agent reaches.
    Hdfs,
}

impl LocationKind {
    /// The scheme this kind uses in a `LocationUri`.
    fn uri_scheme(self) -> &'static str {
        match self {
            Self::S3 => "s3",
            Self::AzureBlob => "azure-blob",
            Self::ObjectStorage => "object-storage",
            Self::Efs => "efs",
            Self::Nfs => "nfs",
            Self::Smb => "smb",
            Self::Hdfs => "hdfs",
        }
    }

    /// The `LocationUri` for a location of this kind that addresses `global_id` and is
    /// limited to `subdirectory`.
    ///
    /// `LocationUri` is documented as `TYPE://GLOBAL_ID/SUBDIR`, where TYPE is the kind
    /// of location and GLOBAL_ID identifies the resource backing it (a bucket name for
    /// Amazon S3, a container's host and name for Azure Blob Storage, a server and a
    /// bucket for an object storage system, a Region and file system id for Amazon
    /// EFS) — so every kind of location assembles its
    /// URI the same way and contributes only its own GLOBAL_ID. The subdirectory becomes
    /// one slash-delimited prefix, however many leading or trailing slashes the request
    /// spelled it with.
    pub fn location_uri(self, global_id: &str, subdirectory: Option<&str>) -> String {
        let scheme = self.uri_scheme();
        let global_id = global_id.trim_matches('/');
        let prefix = subdirectory.unwrap_or_default().trim_matches('/');
        if prefix.is_empty() {
            format!("{scheme}://{global_id}/")
        } else {
            format!("{scheme}://{global_id}/{prefix}/")
        }
    }

    /// How the modelled `LocationType` filter names this kind of location.
    ///
    /// The filter compares the kind of storage a location addresses — the shape's own
    /// documentation filters Amazon S3 locations with `"Values": "S3"` — so each kind
    /// contributes the upper-case name of its storage. A comparison normalises the
    /// separators in a multi-word name away, so a request spelling one with a hyphen,
    /// an underscore or nothing at all names the same kind.
    pub fn type_name(self) -> &'static str {
        match self {
            Self::S3 => "S3",
            Self::AzureBlob => "AZURE_BLOB",
            Self::ObjectStorage => "OBJECT_STORAGE",
            Self::Efs => "EFS",
            Self::Nfs => "NFS",
            Self::Smb => "SMB",
            Self::Hdfs => "HDFS",
        }
    }

    /// Whether a location of this kind holds its data as FILES, with the POSIX
    /// ownership and permissions a file system keeps beside each one.
    ///
    /// What a transfer can carry across is bounded by what its two ends hold: an object
    /// store keeps objects under a key with user metadata, and no object of one has a
    /// POSIX user id, group id or mode to read or to write. The distinction is what
    /// [`applied_options`] reads the POSIX metadata options against.
    pub fn is_file_system(self) -> bool {
        match self {
            // A Server Message Block file server keeps a security descriptor per file
            // instead of a POSIX owner, group and mode, so it is the one agent-mounted
            // kind whose files carry no POSIX metadata to read or to write.
            Self::S3 | Self::AzureBlob | Self::ObjectStorage | Self::Smb => false,
            Self::Efs | Self::Nfs | Self::Hdfs => true,
        }
    }

    /// Whether a location of this kind holds an SMB security descriptor per file — the
    /// object owner and the NTFS access control lists `Options$SecurityDescriptorCopyFlags`
    /// selects components of.
    ///
    /// That member is documented for exactly two kinds of location: "This value is only
    /// used for transfers between SMB and Amazon FSx for Windows File Server locations or
    /// between two FSx for Windows File Server locations". The first of them is a kind an
    /// implemented `CreateLocation*` mints; the FSx for Windows File Server kind will
    /// answer `true` here as well once its own create is implemented.
    pub fn carries_smb_security_descriptors(self) -> bool {
        match self {
            Self::S3 | Self::AzureBlob | Self::ObjectStorage | Self::Efs | Self::Nfs
            | Self::Hdfs => false,
            Self::Smb => true,
        }
    }

    /// How a refusal names this kind of location, article included.
    pub fn described(self) -> &'static str {
        match self {
            Self::S3 => "an Amazon S3",
            Self::AzureBlob => "an Azure Blob Storage",
            Self::ObjectStorage => "an object storage",
            Self::Efs => "an Amazon EFS",
            Self::Nfs => "an NFS",
            Self::Smb => "an SMB",
            Self::Hdfs => "an HDFS",
        }
    }
}

/// Where a location's access credential is kept.
///
/// DataSync never reports the credential itself — only the Secrets Manager secret that
/// holds it — so the token a request carries is not part of a location's stored record.
#[derive(Debug, Clone)]
pub enum LocationSecret {
    /// This location needs no stored credential.
    None,
    /// A DataSync-managed secret, encrypted with the Amazon Web Services managed key.
    Managed { secret_arn: String },
    /// A DataSync-managed secret, encrypted with the customer-managed KMS key the
    /// request named.
    ManagedWithCustomerKey {
        secret_arn: String,
        kms_key_arn: Option<String>,
    },
    /// A secret the customer manages, reached through the IAM role the request named.
    Customer {
        secret_arn: Option<String>,
        secret_access_role_arn: Option<String>,
    },
}

impl LocationSecret {
    /// The ARN of the secret this credential lives in, when there is one.
    ///
    /// An update that names only a customer-managed KMS key re-encrypts the secret the
    /// location ALREADY has, so it needs to ask where that secret is.
    pub fn secret_arn(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Managed { secret_arn } | Self::ManagedWithCustomerKey { secret_arn, .. } => {
                Some(secret_arn)
            }
            Self::Customer { secret_arn, .. } => secret_arn.as_deref(),
        }
    }

    /// The ARN of the secret this credential lives in when DataSync is the service that
    /// MANAGES that secret, and `None` when the location has no credential or keeps it in
    /// a secret the caller manages.
    ///
    /// A DataSync-managed secret belongs to the location it holds the credential for, so a
    /// request that replaces the credential inside it — or that re-encrypts it under a
    /// customer-managed key — has to ask which secret that is rather than taking a new one.
    pub fn managed_secret_arn(&self) -> Option<&str> {
        match self {
            Self::Managed { secret_arn } | Self::ManagedWithCustomerKey { secret_arn, .. } => {
                Some(secret_arn)
            }
            Self::None | Self::Customer { .. } => None,
        }
    }

    /// This credential as the three mutually exclusive secret members a
    /// `DescribeLocation*` reports it through: the DataSync-managed secret, the
    /// DataSync-managed secret encrypted with the caller's KMS key, and the secret the
    /// caller manages.
    ///
    /// One reading for every kind of location that keeps a credential, so each of them
    /// reports where it is the same way; a location with no stored credential reports none
    /// of the three.
    pub fn reported(
        &self,
    ) -> (
        Option<ManagedSecretConfig>,
        Option<CmkSecretConfig>,
        Option<CustomSecretConfig>,
    ) {
        match self {
            Self::None => (None, None, None),
            Self::Managed { secret_arn } => (
                Some(ManagedSecretConfig {
                    secret_arn: Some(secret_arn.clone()),
                }),
                None,
                None,
            ),
            Self::ManagedWithCustomerKey {
                secret_arn,
                kms_key_arn,
            } => (
                None,
                Some(CmkSecretConfig {
                    secret_arn: Some(secret_arn.clone()),
                    kms_key_arn: kms_key_arn.clone(),
                }),
                None,
            ),
            Self::Customer {
                secret_arn,
                secret_access_role_arn,
            } => (
                None,
                None,
                Some(CustomSecretConfig {
                    secret_arn: secret_arn.clone(),
                    secret_access_role_arn: secret_access_role_arn.clone(),
                }),
            ),
        }
    }
}

/// The Amazon S3 configuration of a transfer location.
#[derive(Debug, Clone)]
pub struct S3LocationConfig {
    pub bucket_arn: String,
    pub s3_config: S3Config,
    pub storage_class: String,
}

/// The Microsoft Azure Blob Storage configuration of a transfer location.
#[derive(Debug, Clone)]
pub struct AzureBlobLocationConfig {
    pub container_url: String,
    pub authentication_type: String,
    pub blob_type: String,
    pub access_tier: String,
    pub secret: LocationSecret,
    /// The federated identity this location reaches its container through, when the
    /// request named one. It is an alternative to a shared access signature kept in a
    /// secret, so a location holds at most one of the two; the members it carries are
    /// configuration, not a credential, and are reported back by the describe.
    pub federated_identity: Option<AzureFederatedIdentityConfig>,
}

/// The object storage configuration of a transfer location.
#[derive(Debug, Clone)]
pub struct ObjectStorageLocationConfig {
    pub bucket_name: String,
    pub server_hostname: String,
    pub server_port: i32,
    pub server_protocol: String,
    pub access_key: Option<String>,
    pub server_certificate: Option<Vec<u8>>,
    pub secret: LocationSecret,
    /// The federated identity this location reaches its bucket through, when the request
    /// named one. It is an alternative to a long-term access key and secret key, so a
    /// location holds at most one of the two; the members it carries are configuration,
    /// not a credential, and are reported back by the describe.
    pub federated_identity: Option<ObjectStorageFederatedIdentityConfig>,
}

/// The Amazon EFS configuration of a transfer location.
///
/// `access_point_arn`, `file_system_access_role_arn` and `in_transit_encryption` are
/// each optional in the create request and in the describe response, so a location is
/// stored with exactly what the request named and reports no value the caller never
/// asked for.
#[derive(Debug, Clone)]
pub struct EfsLocationConfig {
    pub filesystem_arn: String,
    pub ec2_config: Ec2Config,
    pub access_point_arn: Option<String>,
    pub file_system_access_role_arn: Option<String>,
    pub in_transit_encryption: Option<String>,
}

/// The Network File System configuration of a transfer location.
///
/// `MountOptions` is optional in the create request and reported by the describe, so what
/// the location holds is the version in force: the one the request asked for, or the
/// default the member documents.
#[derive(Debug, Clone)]
pub struct NfsLocationConfig {
    pub server_hostname: String,
    pub mount_options: NfsMountOptions,
}

/// The Server Message Block configuration of a transfer location.
///
/// `User`, `Domain` and `KerberosPrincipal` are each optional in the create request and in
/// the describe response, so a location holds exactly what its request named; the
/// authentication type and the mount version are always in force, defaulted the way the
/// members document them.
#[derive(Debug, Clone)]
pub struct SmbLocationConfig {
    pub server_hostname: String,
    pub user: Option<String>,
    pub domain: Option<String>,
    /// `NTLM` or `KERBEROS`, as the modelled `SmbAuthenticationType` enum spells them.
    pub authentication_type: String,
    pub mount_options: SmbMountOptions,
    /// The DNS servers the agent resolves the file server's domain through; empty when the
    /// request named none, which the modelled `DnsIpList` admits (`len 0..2`).
    pub dns_ip_addresses: Vec<String>,
    pub kerberos_principal: Option<String>,
    pub secret: LocationSecret,
}

/// The Hadoop Distributed File System configuration of a transfer location.
#[derive(Debug, Clone)]
pub struct HdfsLocationConfig {
    pub name_nodes: Vec<HdfsNameNode>,
    pub block_size: i32,
    pub replication_factor: i32,
    pub kms_key_provider_uri: Option<String>,
    pub qop_configuration: QopConfiguration,
    /// `SIMPLE` or `KERBEROS`, as the modelled `HdfsAuthenticationType` enum spells them.
    pub authentication_type: String,
    pub simple_user: Option<String>,
    pub kerberos_principal: Option<String>,
    pub secret: LocationSecret,
}

/// The per-kind configuration of a transfer location: one variant per
/// [`LocationKind`], so a location holds the members of its own kind and no others.
#[derive(Debug, Clone)]
pub enum LocationConfig {
    S3(S3LocationConfig),
    AzureBlob(AzureBlobLocationConfig),
    ObjectStorage(ObjectStorageLocationConfig),
    Efs(EfsLocationConfig),
    Nfs(NfsLocationConfig),
    Smb(SmbLocationConfig),
    Hdfs(HdfsLocationConfig),
}

impl LocationConfig {
    /// The kind of storage this configuration addresses.
    pub fn kind(&self) -> LocationKind {
        match self {
            Self::S3(_) => LocationKind::S3,
            Self::AzureBlob(_) => LocationKind::AzureBlob,
            Self::ObjectStorage(_) => LocationKind::ObjectStorage,
            Self::Efs(_) => LocationKind::Efs,
            Self::Nfs(_) => LocationKind::Nfs,
            Self::Smb(_) => LocationKind::Smb,
            Self::Hdfs(_) => LocationKind::Hdfs,
        }
    }

    /// The Amazon S3 configuration, when that is this location's kind.
    pub fn as_s3(&self) -> Option<&S3LocationConfig> {
        match self {
            Self::S3(s3) => Some(s3),
            _ => None,
        }
    }

    /// The Azure Blob Storage configuration, when that is this location's kind.
    pub fn as_azure_blob(&self) -> Option<&AzureBlobLocationConfig> {
        match self {
            Self::AzureBlob(azure_blob) => Some(azure_blob),
            _ => None,
        }
    }

    /// The object storage configuration, when that is this location's kind.
    pub fn as_object_storage(&self) -> Option<&ObjectStorageLocationConfig> {
        match self {
            Self::ObjectStorage(object_storage) => Some(object_storage),
            _ => None,
        }
    }

    /// The Amazon EFS configuration, when that is this location's kind.
    pub fn as_efs(&self) -> Option<&EfsLocationConfig> {
        match self {
            Self::Efs(efs) => Some(efs),
            _ => None,
        }
    }

    /// The Network File System configuration, when that is this location's kind.
    pub fn as_nfs(&self) -> Option<&NfsLocationConfig> {
        match self {
            Self::Nfs(nfs) => Some(nfs),
            _ => None,
        }
    }

    /// The Server Message Block configuration, when that is this location's kind.
    pub fn as_smb(&self) -> Option<&SmbLocationConfig> {
        match self {
            Self::Smb(smb) => Some(smb),
            _ => None,
        }
    }

    /// The Hadoop Distributed File System configuration, when that is this location's
    /// kind.
    pub fn as_hdfs(&self) -> Option<&HdfsLocationConfig> {
        match self {
            Self::Hdfs(hdfs) => Some(hdfs),
            _ => None,
        }
    }

    /// The object storage configuration for writing, when that is this location's
    /// kind — what `UpdateLocationObjectStorage` changes.
    pub fn as_object_storage_mut(&mut self) -> Option<&mut ObjectStorageLocationConfig> {
        match self {
            Self::ObjectStorage(object_storage) => Some(object_storage),
            _ => None,
        }
    }

    /// The Azure Blob Storage configuration for writing, when that is this location's
    /// kind — what `UpdateLocationAzureBlob` changes.
    pub fn as_azure_blob_mut(&mut self) -> Option<&mut AzureBlobLocationConfig> {
        match self {
            Self::AzureBlob(azure_blob) => Some(azure_blob),
            _ => None,
        }
    }
}

/// A transfer location: what a `CreateLocation*` stored and the matching
/// `DescribeLocation*` reports.
///
/// The members every kind of location has live here; the rest are in [`LocationConfig`].
#[derive(Debug, Clone)]
pub struct Location {
    pub arn: String,
    /// The creation sequence this location was minted with — the order `ListLocations`
    /// pages over, and what its opaque cursor resumes after.
    pub seq: u64,
    pub location_uri: String,
    pub subdirectory: Option<String>,
    pub agent_arns: Vec<String>,
    pub tags: Vec<TagListEntry>,
    pub creation_time: SystemTime,
    pub config: LocationConfig,
}

/// A transfer task's lifecycle status, as the modelled `TaskStatus` enum spells it.
///
/// Only the three states this slice can reach are modelled here. `CREATING` is the
/// status of a task whose validation has not finished, and `CreateTask` finishes it
/// before it answers, so no stored task is ever in it; `UNAVAILABLE` belongs to agent
/// health, which no implemented operation drives yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Available,
    /// This task's most recent execution is waiting for an earlier one to finish.
    Queued,
    Running,
}

impl TaskStatus {
    /// The wire value, one of `shared_types::TASK_STATUS_VALUES`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Available => "AVAILABLE",
            Self::Queued => "QUEUED",
            Self::Running => "RUNNING",
        }
    }
}

/// A transfer task: what `CreateTask` stored and `DescribeTask`/`ListTasks` report.
#[derive(Debug, Clone)]
pub struct Task {
    pub arn: String,
    /// Creation order. `ListTasks` pages over tasks sorted by this, and its opaque
    /// `NextToken` carries the sequence number the next page resumes after, so a page
    /// boundary survives a task being deleted between pages.
    pub seq: u64,
    pub name: Option<String>,
    pub status: TaskStatus,
    pub source_location_arn: String,
    pub destination_location_arn: String,
    pub cloud_watch_log_group_arn: Option<String>,
    pub options: Options,
    pub includes: Vec<FilterRule>,
    pub excludes: Vec<FilterRule>,
    pub schedule: Option<TaskSchedule>,
    /// When the status of this task's schedule was last set, which is what the schedule's
    /// own details report. `None` for a task that holds no schedule.
    pub schedule_status_updated_at: Option<SystemTime>,
    pub manifest_config: Option<ManifestConfig>,
    pub task_report_config: Option<TaskReportConfig>,
    pub task_mode: String,
    pub tags: Vec<TagListEntry>,
    pub creation_time: SystemTime,
    pub current_task_execution_arn: Option<String>,
    /// Execution ARNs in creation order, for `ListTaskExecutions` later.
    pub execution_arns: Vec<String>,
}

/// The `ScheduleStatus` value that turns a task's schedule off.
const SCHEDULE_STATUS_DISABLED: &str = "DISABLED";

/// How a schedule turned off through the task surface was disabled, as the modelled
/// `ScheduleDisabledBy` spells it: "`USER` - Your schedule was manually disabled by using
/// the UpdateTask operation or DataSync console".
const SCHEDULE_DISABLED_BY_USER: &str = "USER";

/// The reason reported for a schedule its owner turned off: "If your schedule is disabled
/// by `USER`, you see a `Manually disabled by user.` message"
/// (`TaskScheduleDetails$DisabledReason`).
const SCHEDULE_DISABLED_BY_USER_REASON: &str = "Manually disabled by user.";

/// The `ScheduleDetails` a task reports for the schedule it holds.
///
/// The details describe a schedule that is NOT running: they say when its status last
/// changed, how it was disabled and why. A task holding no schedule, or holding one that
/// is enabled, has no disabled schedule to describe — and a schedule this service's own
/// task surface turned off was turned off by the caller that asked for it.
pub fn schedule_details(task: &Task) -> Option<TaskScheduleDetails> {
    let schedule = task.schedule.as_ref()?;
    (schedule.status.as_deref() == Some(SCHEDULE_STATUS_DISABLED)).then(|| TaskScheduleDetails {
        status_update_time: task.schedule_status_updated_at.map(as_timestamp),
        disabled_reason: Some(SCHEDULE_DISABLED_BY_USER_REASON.to_string()),
        disabled_by: Some(SCHEDULE_DISABLED_BY_USER.to_string()),
    })
}

/// A task execution's status, as the modelled `TaskExecutionStatus` enum spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskExecutionStatus {
    /// This execution is waiting for an earlier execution of the same task to finish
    /// before it starts; none of its phases has begun. See [`TaskExecution::schedule`].
    Queued,
    /// A caller asked for this execution to be stopped while a transfer of its own was
    /// under way, and the transfer is being stopped. See [`Cancellation`].
    Cancelling,
    Launching,
    Preparing,
    Transferring,
    Verifying,
    Success,
    /// A phase of this execution failed, so the execution ended without finishing the
    /// work: the phase that failed reports its own `ERROR` in the result detail.
    Error,
}

impl TaskExecutionStatus {
    /// The wire value, one of `shared_types::TASK_EXECUTION_STATUS_VALUES`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "QUEUED",
            Self::Cancelling => "CANCELLING",
            Self::Launching => "LAUNCHING",
            Self::Preparing => "PREPARING",
            Self::Transferring => "TRANSFERRING",
            Self::Verifying => "VERIFYING",
            Self::Success => "SUCCESS",
            Self::Error => "ERROR",
        }
    }

    /// Whether no further transition is owed from this status.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Success | Self::Error)
    }

    /// This status's position in the phase sequence an execution walks, so a reader
    /// can ask whether a given phase is already behind the execution. Both terminal
    /// statuses sit past every phase, and a queued execution sits where a launching one
    /// does: no phase is behind either.
    pub fn phase_index(self) -> u8 {
        match self {
            Self::Queued | Self::Launching => 0,
            Self::Preparing => 1,
            Self::Transferring => 2,
            Self::Verifying => 3,
            // A run that is being stopped runs no further phase, so nothing is still
            // ahead of it either: what the phases behind it established is all there is
            // to report, the same as for a run that has ended.
            Self::Cancelling | Self::Success | Self::Error => 4,
        }
    }

    /// The status an execution whose clock sits at `index` phases is in.
    fn at_index(index: u8) -> Self {
        match index {
            0 => Self::Launching,
            1 => Self::Preparing,
            2 => Self::Transferring,
            3 => Self::Verifying,
            _ => Self::Success,
        }
    }
}

/// One phase of a task execution's status, as the modelled `PhaseStatus` enum spells
/// it.
///
/// A phase is `PENDING` until it has RUN — the clock has not reached the end of its
/// span yet, or an earlier phase failed and this one never starts — and then reports
/// what its work established.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PhaseStatus {
    #[default]
    Pending,
    Success,
    Error,
}

impl PhaseStatus {
    /// The wire value, one of the modelled `PhaseStatus` values.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Success => "SUCCESS",
            Self::Error => "ERROR",
        }
    }
}

/// What the phases of a task execution that have already RUN established.
///
/// The phases are ordered — `PREPARING`, then `TRANSFERRING`, then `VERIFYING` — and
/// each one's work happens when the clock has made its span due
/// ([`transfer::advance_transfers`]). Keeping the outcome here is what lets every
/// observer of an execution read ONE record of what happened rather than deriving an
/// outcome of its own: the per-phase `PhaseStatus` the result detail reports, and the
/// `ErrorCode`/`ErrorDetail` of the phase that failed.
///
/// A phase runs only once every phase BEFORE it is recorded here, so no observer can see
/// a later phase's outcome before an earlier phase has done its work, however many of
/// them are advancing the same execution at the same time.
#[derive(Debug, Clone, Default)]
pub struct ExecutionProgress {
    /// The three phases' statuses, in the order they run.
    pub phases: [PhaseStatus; 3],
    /// `Result.ErrorCode`: the error the failed phase reports.
    pub error_code: Option<String>,
    /// `Result.ErrorDetail`: that error's description.
    pub error_detail: Option<String>,
}

impl ExecutionProgress {
    /// Record `status` as the outcome of the phase at `index`.
    pub fn record(&mut self, index: u8, status: PhaseStatus) {
        if let Some(phase) = self.phases.get_mut(index as usize) {
            *phase = status;
        }
    }

    /// The index of the phase that failed, if one has.
    pub fn failed_phase(&self) -> Option<u8> {
        self.phases
            .iter()
            .position(|phase| *phase == PhaseStatus::Error)
            .map(|index| index as u8)
    }

    /// How many phases, counting from the first, have already run — which is also the
    /// index of the phase that runs next.
    pub fn settled(&self) -> u8 {
        self.phases
            .iter()
            .take_while(|phase| **phase != PhaseStatus::Pending)
            .count() as u8
    }
}

/// The instants at which an execution's phase transitions fall due.
///
/// Stored when the execution starts, so the phase an observer sees is a pure function
/// of the clock and nothing has to sleep or run in the background.
#[derive(Debug, Clone, Copy)]
pub struct ExecutionSchedule {
    /// The moment the execution actually BEGINS, which is where its first phase
    /// (`LAUNCHING`) starts and what it reports as its `LaunchTime`.
    pub launched_at: Moment,
    /// `LAUNCHING` -> `PREPARING`.
    pub prepare_at: Moment,
    /// `PREPARING` -> `TRANSFERRING`.
    pub transfer_at: Moment,
    /// `TRANSFERRING` -> `VERIFYING`.
    pub verify_at: Moment,
    /// `VERIFYING` -> `SUCCESS`; also the execution's `EndTime`.
    pub finished_at: Moment,
}

impl ExecutionSchedule {
    /// The schedule for an execution that BEGINS at `begins`, one [`TRANSITION_SPAN`] per
    /// phase from there.
    ///
    /// `begins` is the moment the execution left whatever held it back: the moment it was
    /// asked for when nothing did, and the moment the run ahead of it in its task's queue
    /// ended when one did. So the execution's `LaunchTime` is that moment, and its first
    /// phase runs for a span from it — a caller that reads the run straight after starting
    /// it still sees it `LAUNCHING`.
    pub fn starting_at(begins: Moment) -> Self {
        Self {
            launched_at: begins,
            prepare_at: begins.after(TRANSITION_SPAN),
            transfer_at: begins.after(2 * TRANSITION_SPAN),
            verify_at: begins.after(3 * TRANSITION_SPAN),
            finished_at: begins.after(4 * TRANSITION_SPAN),
        }
    }
}

/// The stop a caller asked for on one task execution, and when that stop takes effect.
///
/// A stop is recorded once and never re-recorded: asking again for a run that is already
/// being stopped does not move the instant it stops at, so the run ends where the first
/// request put it.
#[derive(Debug, Clone, Copy)]
pub struct Cancellation {
    /// The moment the stop was asked for.
    pub requested_at: Moment,
    /// The moment this run is STOPPED, which is where it ends.
    ///
    /// A run with a transfer of its own under way takes one [`TRANSITION_SPAN`] to stop —
    /// it reports `CANCELLING` until then, because DataSync is interrupting work that is
    /// actually happening. A run still waiting in its task's queue has no transfer to
    /// interrupt, so it stops the moment it is asked for and never runs at all.
    pub stopped_at: Moment,
}

impl Cancellation {
    /// The stop asked for at `at` of a run that `had_launched`.
    pub fn requested_at(at: Moment, had_launched: bool) -> Self {
        Self {
            requested_at: at,
            stopped_at: if had_launched {
                at.after(TRANSITION_SPAN)
            } else {
                at
            },
        }
    }
}

/// The file and byte counters `DescribeTaskExecution` reports.
///
/// Every one of them is what the phases of this execution actually DID — the objects
/// the `PREPARING` step found on each side, the bytes the `TRANSFERRING` step moved,
/// the objects the `VERIFYING` step compared ([`transfer`]) — so a counter is zero only
/// where no work of that kind happened.
#[derive(Debug, Clone, Copy, Default)]
pub struct ExecutionCounters {
    pub estimated_files_to_transfer: i64,
    pub estimated_bytes_to_transfer: i64,
    pub files_transferred: i64,
    pub bytes_written: i64,
    pub bytes_transferred: i64,
    pub bytes_compressed: i64,
    pub files_deleted: i64,
    pub files_skipped: i64,
    pub files_verified: i64,
    pub estimated_files_to_delete: i64,
    pub files_prepared: i64,
}

/// A task execution: what `StartTaskExecution` stored and `DescribeTaskExecution` reports.
#[derive(Debug, Clone)]
pub struct TaskExecution {
    pub arn: String,
    /// The creation sequence this execution was minted with — the order
    /// `ListTaskExecutions` pages over, and what its opaque cursor resumes after.
    pub seq: u64,
    pub task_arn: String,
    pub status: TaskExecutionStatus,
    /// The options actually in effect: the task's options overlaid with this
    /// execution's `OverrideOptions`.
    pub options: Options,
    pub includes: Vec<FilterRule>,
    pub excludes: Vec<FilterRule>,
    pub manifest_config: Option<ManifestConfig>,
    pub task_report_config: Option<TaskReportConfig>,
    pub tags: Vec<TagListEntry>,
    pub task_mode: String,
    pub start_time: SystemTime,
    /// The same instant on the emulator's clock, which this execution's phases are
    /// measured from. Kept beside `start_time` because a due instant has to be compared on
    /// a monotonic clock while a reported timestamp has to be a wall-clock time.
    pub start_instant: Instant,
    pub launch_time: Option<SystemTime>,
    pub end_time: Option<SystemTime>,
    /// When this execution's phases fall due, once it has LAUNCHED.
    ///
    /// `None` while the execution is `QUEUED` behind an earlier execution of the same
    /// task: a task runs one execution at a time, so this one's instants are stored when
    /// the execution ahead of it ends, because that is when this one starts.
    pub schedule: Option<ExecutionSchedule>,
    /// The stop a caller asked for on this run, once one has ([`Cancellation`]).
    ///
    /// `None` for a run nobody asked to stop. A recorded stop is what ends the run:
    /// no further phase of it ever runs, whatever its schedule says.
    pub cancellation: Option<Cancellation>,
    /// What this run's task report established, once the run has ended and the report has
    /// been settled ([`task_report`]).
    ///
    /// `None` while there is nothing settled to report: a run that has not ended, and one
    /// whose report the clock has made due but no pass has written yet. A written outcome
    /// is a report this emulator's object store holds; the other outcome is a run no
    /// complete report could be made for, with the error every observer of it reads.
    pub report_outcome: Option<task_report::ReportOutcome>,
    pub counters: ExecutionCounters,
    /// What the phases that have already run established. See [`ExecutionProgress`].
    pub progress: ExecutionProgress,
}

impl TaskExecution {
    /// The status this execution is in at `now`.
    ///
    /// Three things decide it, and all are already recorded: an execution with no
    /// schedule has not left its task's queue, the schedule stored when it launched says
    /// how far the CLOCK has carried it, and [`ExecutionProgress`] says what the phases
    /// whose work has run established. The execution never reports a phase as behind it
    /// until that phase's work is recorded, and it ends in `ERROR` once the clock passes
    /// the end of a phase that failed.
    pub fn status_at(&self, now: Instant) -> TaskExecutionStatus {
        // A run a caller asked to stop ends at the instant that stop takes effect, and
        // reports the stop under way until then. Nothing it owed before is owed any
        // more: the phases it had not reached never run.
        if let Some(cancellation) = self.cancellation {
            return if now >= cancellation.stopped_at.instant {
                TaskExecutionStatus::Error
            } else {
                TaskExecutionStatus::Cancelling
            };
        }
        if self.schedule.is_none() {
            return TaskExecutionStatus::Queued;
        }
        let clock = self.clock_index(now);
        if let Some(failed) = self.progress.failed_phase() {
            // A failed phase ends the execution at the end of its own span; before that
            // instant the execution is still in it.
            if clock > failed + 1 {
                return TaskExecutionStatus::Error;
            }
            return TaskExecutionStatus::at_index(clock.min(failed + 1));
        }
        // A phase whose work has not been materialised yet holds the execution at that
        // phase: nothing reports a step as finished before it ran.
        TaskExecutionStatus::at_index(clock.min(self.progress.settled() + 1))
    }

    /// How many phase boundaries the clock has carried this execution past at `now`: 0
    /// while it is still queued or launching, 4 once its last phase's span has elapsed.
    pub fn clock_index(&self, now: Instant) -> u8 {
        let Some(schedule) = self.schedule else {
            return 0;
        };
        if now >= schedule.finished_at.instant {
            4
        } else if now >= schedule.verify_at.instant {
            3
        } else if now >= schedule.transfer_at.instant {
            2
        } else if now >= schedule.prepare_at.instant {
            1
        } else {
            0
        }
    }

    /// How many of this execution's phases the clock has made DUE at `now` — a phase
    /// falls due at the END of its own span, which is where its work becomes observable.
    pub fn phases_due(&self, now: Instant) -> u8 {
        self.clock_index(now).saturating_sub(1).min(3)
    }

    /// When this execution ended, if it has: the end of its last phase, or the end of
    /// the phase that failed. An execution still waiting in its task's queue has no
    /// phase instants at all, so it has not ended — unless a caller asked for it to be
    /// stopped, which ends it where that stop takes effect whether it had launched or not.
    pub fn ended_at(&self) -> Option<Moment> {
        if let Some(cancellation) = self.cancellation {
            return Some(cancellation.stopped_at);
        }
        let schedule = self.schedule?;
        match self.progress.failed_phase() {
            Some(0) => Some(schedule.transfer_at),
            Some(1) => Some(schedule.verify_at),
            Some(_) => Some(schedule.finished_at),
            None => (self.progress.settled() == 3).then_some(schedule.finished_at),
        }
    }
}

/// Per-service state for com-amazonaws-datasync-fmrsservice. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsDatasyncFmrsserviceState {
    /// Activated agents by `AgentArn`.
    pub agents: HashMap<String, agents::Agent>,
    /// Transfer locations by `LocationArn`.
    pub locations: HashMap<String, Location>,
    /// Transfer tasks by `TaskArn`.
    pub tasks: HashMap<String, Task>,
    /// Task executions by `TaskExecutionArn`.
    pub task_executions: HashMap<String, TaskExecution>,
    next_agent_seq: u64,
    next_location_seq: u64,
    next_task_seq: u64,
    next_execution_seq: u64,
}

impl ComAmazonawsDatasyncFmrsserviceState {
    /// Mint the next `LocationArn` and its creation sequence:
    /// `location/loc-<17 lowercase alphanumerics>`.
    pub fn mint_location_arn(&mut self, region: &str) -> (String, u64) {
        self.next_location_seq += 1;
        let seq = self.next_location_seq;
        (
            emulator_arn(region, &format!("location/loc-{seq:017x}")),
            seq,
        )
    }

    /// Mint the next `TaskArn` and its creation sequence: `task/task-<17 hex digits>`.
    pub fn mint_task_arn(&mut self, region: &str) -> (String, u64) {
        self.next_task_seq += 1;
        let seq = self.next_task_seq;
        (emulator_arn(region, &format!("task/task-{seq:017x}")), seq)
    }

    /// Mint the next `TaskExecutionArn`, which the model nests under its task's ARN, and
    /// its creation sequence — the order `ListTaskExecutions` pages over.
    pub fn mint_execution_arn(&mut self, task_arn: &str) -> (String, u64) {
        self.next_execution_seq += 1;
        let seq = self.next_execution_seq;
        (
            format!("{task_arn}/execution/exec-{seq:017x}"),
            seq,
        )
    }

    /// Stop the run `arn` names, as `CancelTaskExecution` does, at the moment `at`.
    ///
    /// A run can be stopped for as long as it has not ENDED: one with a transfer under way
    /// is interrupted where it stands, and one still waiting in its task's queue never
    /// runs at all. Either way the run ends — in the terminal failure status a run that
    /// did not finish its work reports — which frees its task for the run queued behind
    /// it. Nothing else about the run changes: what its phases had already established is
    /// what it keeps reporting, and the phases it had not reached never run.
    ///
    /// TWO refusals, each of them changing nothing:
    ///
    /// * an ARN naming no run this account holds ([`execution_not_found`]);
    /// * a run that has already ended ([`execution_not_cancellable`]) — there is no
    ///   transfer left to interrupt and the outcome it reported stands.
    ///
    /// Asking again for a run that is already being stopped is not a refusal and moves
    /// nothing: the stop the first request recorded is the one that ends it.
    ///
    /// The caller materialises the transitions the clock owes at `at`
    /// ([`Self::advance_clock`]) first, so the status this decides against is the one the
    /// run is really in.
    pub fn cancel_execution(
        &mut self,
        arn: &str,
        at: Moment,
    ) -> Result<(), InvalidRequestException> {
        let Some(execution) = self.task_executions.get_mut(arn) else {
            return Err(execution_not_found(arn));
        };
        if execution.status.is_terminal() {
            return Err(execution_not_cancellable(execution.status));
        }
        if execution.cancellation.is_none() {
            let had_launched = execution.schedule.is_some();
            execution.cancellation = Some(Cancellation::requested_at(at, had_launched));
            // What the run reports having gone wrong. A run that had launched was part way
            // through an operation of its own when it was stopped, and that is what its
            // error describes; a run still waiting its turn was doing nothing, so its error
            // is the cancellation itself.
            let (code, detail) = if had_launched {
                (INTERRUPTED_ERROR_CODE, INTERRUPTED_ERROR_DETAIL)
            } else {
                (CANCELLED_ERROR_CODE, CANCELLED_ERROR_DETAIL)
            };
            execution.progress.error_code = Some(code.to_string());
            execution.progress.error_detail = Some(detail.to_string());
        }
        Ok(())
    }

    /// Materialise every transition the clock has already made due at `now`.
    ///
    /// This is the ONLY write a reporting operation performs: each change here was
    /// owed at `now` whether or not anybody called, because its due instant was stored
    /// when the execution was started or when the execution ahead of it ended.
    ///
    /// An execution finishing is what releases its task, so the two steps repeat until
    /// nothing moves: a queue of executions whose spans are all behind `now` settles in
    /// one call, in the order it was queued.
    pub fn advance_clock(&mut self, now: Instant) {
        loop {
            self.settle_executions(now);
            if !self.launch_head_of_each_queue() {
                return;
            }
        }
    }

    /// Carry every LAUNCHED execution to the status, launch time and end time the clock
    /// has made due at `now`, and report each task in the status its own most recent
    /// execution puts it in.
    fn settle_executions(&mut self, now: Instant) {
        for execution in self.task_executions.values_mut() {
            execution.status = execution.status_at(now);
            let launched_at = execution.schedule.map(|schedule| schedule.launched_at);
            if execution.launch_time.is_none()
                && launched_at.is_some_and(|due| now >= due.instant)
            {
                execution.launch_time = launched_at.map(|moment| moment.wall);
            }
            if execution.status.is_terminal() && execution.end_time.is_none() {
                execution.end_time = execution.ended_at().map(|moment| moment.wall);
            }
        }

        // A task is busy for as long as a run of it has not ended: the run that decides
        // its status is the most recent one still open — `QUEUED` while that run is
        // waiting for an earlier one, `RUNNING` while it is under way or being stopped —
        // and the task is free again once every run of it has ended. A run that ended
        // early (one a caller stopped) therefore releases the task only if no run of it
        // is still open, however recently that run was started.
        for task in self.tasks.values_mut() {
            let open = task
                .execution_arns
                .iter()
                .rev()
                .filter_map(|arn| self.task_executions.get(arn))
                .find(|execution| !execution.status.is_terminal());
            task.status = match open.map(|execution| execution.status) {
                Some(TaskExecutionStatus::Queued) => TaskStatus::Queued,
                Some(_) => TaskStatus::Running,
                None => TaskStatus::Available,
            };
        }
    }

    /// Start the execution at the head of every task's queue whose task is free, and
    /// report whether any did.
    ///
    /// A queued execution starts the instant the execution ahead of it ENDED, not the
    /// instant somebody looked, so its phases fall due from that instant: the queue
    /// moves on the clock alone.
    fn launch_head_of_each_queue(&mut self) -> bool {
        let mut launched = false;
        for task in self.tasks.values() {
            let executions: Vec<&TaskExecution> = task
                .execution_arns
                .iter()
                .filter_map(|arn| self.task_executions.get(arn))
                .collect();
            if executions
                .iter()
                .any(|execution| execution.schedule.is_some() && !execution.status.is_terminal())
            {
                continue;
            }
            let Some(head) = executions
                .iter()
                .filter(|execution| {
                    // A run a caller asked to stop never launches: the stop ended it where
                    // it stood, so it is not waiting for its turn any more.
                    execution.schedule.is_none() && execution.cancellation.is_none()
                })
                .min_by_key(|execution| execution.seq)
            else {
                continue;
            };
            // The run this one was queued behind: the latest-ending execution of the same
            // task, whose end is when this one starts.
            let starts_at = executions
                .iter()
                .filter_map(|execution| execution.ended_at())
                .max_by_key(|moment| moment.instant)
                .unwrap_or_else(|| Moment::new(head.start_instant, head.start_time));
            let head_arn = head.arn.clone();
            if let Some(head) = self.task_executions.get_mut(&head_arn) {
                head.schedule = Some(ExecutionSchedule::starting_at(starts_at));
                launched = true;
            }
        }
        launched
    }

    /// The refusal a create earns because `store` is full, if it is.
    ///
    /// `Some` is the message the calling operation reports through its own modelled
    /// client error, so every store's ceiling is worded the same way.
    pub fn at_capacity(&self, store: ResourceStore) -> Option<String> {
        let held = match store {
            ResourceStore::Agents => self.agents.len(),
            ResourceStore::Locations => self.locations.len(),
            ResourceStore::Tasks => self.tasks.len(),
            ResourceStore::TaskExecutions => self.task_executions.len(),
        };
        (held >= store.ceiling()).then(|| {
            format!(
                "This account already holds the maximum of {ceiling} {resources}.",
                ceiling = store.ceiling(),
                resources = store.resources()
            )
        })
    }

    /// The Amazon S3 location stored under `arn`, with its S3 configuration.
    pub fn s3_location(
        &self,
        arn: &str,
    ) -> Result<(&Location, &S3LocationConfig), LocationRefusal> {
        self.located(arn, LocationKind::S3, LocationConfig::as_s3)
    }

    /// The Azure Blob Storage location stored under `arn`, with its Azure configuration.
    pub fn azure_blob_location(
        &self,
        arn: &str,
    ) -> Result<(&Location, &AzureBlobLocationConfig), LocationRefusal> {
        self.located(arn, LocationKind::AzureBlob, LocationConfig::as_azure_blob)
    }

    /// The Amazon EFS location stored under `arn`, with its EFS configuration.
    pub fn efs_location(
        &self,
        arn: &str,
    ) -> Result<(&Location, &EfsLocationConfig), LocationRefusal> {
        self.located(arn, LocationKind::Efs, LocationConfig::as_efs)
    }

    /// The Network File System location stored under `arn`, with its NFS configuration.
    pub fn nfs_location(
        &self,
        arn: &str,
    ) -> Result<(&Location, &NfsLocationConfig), LocationRefusal> {
        self.located(arn, LocationKind::Nfs, LocationConfig::as_nfs)
    }

    /// The Server Message Block location stored under `arn`, with its SMB configuration.
    pub fn smb_location(
        &self,
        arn: &str,
    ) -> Result<(&Location, &SmbLocationConfig), LocationRefusal> {
        self.located(arn, LocationKind::Smb, LocationConfig::as_smb)
    }

    /// The Hadoop Distributed File System location stored under `arn`, with its HDFS
    /// configuration.
    pub fn hdfs_location(
        &self,
        arn: &str,
    ) -> Result<(&Location, &HdfsLocationConfig), LocationRefusal> {
        self.located(arn, LocationKind::Hdfs, LocationConfig::as_hdfs)
    }

    /// The object storage location stored under `arn`, with its object storage
    /// configuration.
    pub fn object_storage_location(
        &self,
        arn: &str,
    ) -> Result<(&Location, &ObjectStorageLocationConfig), LocationRefusal> {
        self.located(
            arn,
            LocationKind::ObjectStorage,
            LocationConfig::as_object_storage,
        )
    }

    /// The object storage location stored under `arn`, borrowed for an update to write
    /// to: the members every location has that an update can change, and the object
    /// storage configuration. Refused in the same words as the reading lookup.
    pub fn object_storage_location_mut(
        &mut self,
        arn: &str,
    ) -> Result<ObjectStorageLocationMut<'_>, LocationRefusal> {
        self.located_mut(
            arn,
            LocationKind::ObjectStorage,
            LocationConfig::as_object_storage_mut,
        )
    }

    /// The Azure Blob Storage location stored under `arn`, borrowed for an update to
    /// write to. Refused in the same words as the reading lookup.
    pub fn azure_blob_location_mut(
        &mut self,
        arn: &str,
    ) -> Result<AzureBlobLocationMut<'_>, LocationRefusal> {
        self.located_mut(
            arn,
            LocationKind::AzureBlob,
            LocationConfig::as_azure_blob_mut,
        )
    }

    /// The location stored under `arn` borrowed for WRITING, projected through `pick` —
    /// the accessor for the kind of location the asking update changes.
    ///
    /// The writing half of [`Self::located`], refused on the same two readings and in the
    /// same words: an ARN this service never minted and an ARN naming another kind of
    /// location are client errors rather than silent no-ops, so every
    /// `UpdateLocation*` words those refusals identically.
    fn located_mut<'a, C>(
        &'a mut self,
        arn: &str,
        kind: LocationKind,
        pick: fn(&'a mut LocationConfig) -> Option<&'a mut C>,
    ) -> Result<LocationMut<'a, C>, LocationRefusal> {
        let Location {
            location_uri,
            subdirectory,
            agent_arns,
            config,
            ..
        } = self
            .locations
            .get_mut(arn)
            .ok_or_else(|| LocationRefusal::not_found(arn))?;
        let config = pick(config).ok_or_else(|| LocationRefusal::kind_mismatch(arn, kind))?;
        Ok(LocationMut {
            location_uri,
            subdirectory,
            agent_arns,
            config,
        })
    }

    /// Where a location's credential ends up, from the credential members of a create or
    /// an update request and the secret it already has.
    ///
    /// `CustomSecretConfig` points at a secret the caller manages. `CmkSecretConfig`
    /// asks for a DataSync-managed secret encrypted with the caller's KMS key: with the
    /// credential itself in the request DataSync creates that secret, and on its own it
    /// re-encrypts the secret the location ALREADY has, which therefore stays where it
    /// is. A credential alone goes into a secret DataSync manages with the Amazon Web
    /// Services managed key. A request naming none of the three leaves a created
    /// location without a credential and an updated one with the credential it had.
    ///
    /// `credential` is whether the request carried the token DataSync stores for this kind
    /// of location — an object storage system's secret key, an SMB file server's password,
    /// an HDFS cluster's Kerberos key table — since the rule is the same whichever member
    /// of the request carries it.
    ///
    /// A secret DataSync manages is the LOCATION's own secret, named for the location
    /// `location_arn` addresses ([`managed_secret_arn`]): a request that puts a fresh
    /// credential in it replaces what is INSIDE that secret, so the location keeps the one
    /// handle it has always reported.
    pub fn location_secret(
        &self,
        region: &str,
        location_arn: &str,
        current: &LocationSecret,
        credential: bool,
        cmk_secret_config: Option<&CmkSecretConfig>,
        custom_secret_config: Option<&CustomSecretConfig>,
    ) -> LocationSecret {
        if let Some(custom) = custom_secret_config {
            return LocationSecret::Customer {
                secret_arn: custom.secret_arn.clone(),
                secret_access_role_arn: custom.secret_access_role_arn.clone(),
            };
        }
        if let Some(cmk) = cmk_secret_config {
            return LocationSecret::ManagedWithCustomerKey {
                secret_arn: managed_secret_of(region, location_arn, current),
                kms_key_arn: cmk.kms_key_arn.clone(),
            };
        }
        if credential {
            return LocationSecret::Managed {
                secret_arn: managed_secret_of(region, location_arn, current),
            };
        }
        current.clone()
    }


    /// The location stored under `arn`, projected through `pick` — the accessor for the
    /// kind of location the asking operation reports.
    ///
    /// A location ARN addresses exactly one location, of exactly one kind, so an ARN
    /// this service never minted and an ARN naming another kind of location are both
    /// client errors rather than empty answers. `Err` carries the message the refusal
    /// reports, so every `DescribeLocation*` words these two refusals the same way.
    fn located<'a, C>(
        &'a self,
        arn: &str,
        kind: LocationKind,
        pick: fn(&'a LocationConfig) -> Option<&'a C>,
    ) -> Result<(&'a Location, &'a C), LocationRefusal> {
        let location = self
            .locations
            .get(arn)
            .ok_or_else(|| LocationRefusal::not_found(arn))?;
        let config =
            pick(&location.config).ok_or_else(|| LocationRefusal::kind_mismatch(arn, kind))?;
        Ok((location, config))
    }

    /// Remove the location stored under `arn`, as `DeleteLocation` does.
    ///
    /// TWO refusals, each of them a property of the account's state rather than of the
    /// request:
    ///
    /// * an ARN naming no location this account holds — the service holds a location only
    ///   because a create stored it, so a delete of an ARN that resolves to nothing is a
    ///   client error and removes nothing;
    /// * an ARN naming a location a transfer task still references as its source or its
    ///   destination ([`LocationRefusal::in_use`]) — a task keeps both of its endpoints
    ///   for as long as it exists, so the location it names cannot be taken out from
    ///   under it, and the caller deletes the task first.
    ///
    /// A delete that is refused removes nothing: the location is still there for the next
    /// read of its ARN.
    pub fn remove_location(&mut self, arn: &str) -> Result<Location, LocationRefusal> {
        if !self.locations.contains_key(arn) {
            return Err(LocationRefusal::not_found(arn));
        }
        if self.location_is_referenced(arn) {
            return Err(LocationRefusal::in_use(arn));
        }
        self.locations
            .remove(arn)
            .ok_or_else(|| LocationRefusal::not_found(arn))
    }

    /// Whether any transfer task this account holds names `arn` as one of its endpoints.
    ///
    /// A task names its source and its destination by ARN alone, so this is the whole of
    /// what makes a location one another resource DEPENDS on.
    pub fn location_is_referenced(&self, arn: &str) -> bool {
        self.tasks.values().any(|task| {
            task.source_location_arn == arn || task.destination_location_arn == arn
        })
    }

    /// Tasks in creation order — the order `ListTasks` pages over.
    pub fn tasks_in_creation_order(&self) -> Vec<&Task> {
        let mut tasks: Vec<&Task> = self.tasks.values().collect();
        tasks.sort_by_key(|task| task.seq);
        tasks
    }

    /// Locations in creation order — the order `ListLocations` pages over.
    pub fn locations_in_creation_order(&self) -> Vec<&Location> {
        let mut locations: Vec<&Location> = self.locations.values().collect();
        locations.sort_by_key(|location| location.seq);
        locations
    }

    /// Task executions in creation order — the order `ListTaskExecutions` pages over.
    pub fn executions_in_creation_order(&self) -> Vec<&TaskExecution> {
        let mut executions: Vec<&TaskExecution> = self.task_executions.values().collect();
        executions.sort_by_key(|execution| execution.seq);
        executions
    }
}

/// An ARN in this service's `datasync` namespace, with the emulator's account id.
fn emulator_arn(region: &str, resource: &str) -> String {
    ::engine::emulator_arn(ARN_NAMESPACE, region, resource)
}

/// The bare resource id of a DataSync ARN — `loc-…`, `task-…`, `agent-…`.
///
/// This is how DataSync identifies a resource in a refusal message: the id alone,
/// never the ARN the request carried and never the member that carried it.
pub fn resource_id(arn: &str) -> &str {
    arn.split('/').next_back().unwrap_or(arn)
}

/// The region a request was signed for, from its SigV4 credential scope.
///
/// Falls back to [`DEFAULT_REGION`] for an unsigned request, and for a scope whose
/// region segment could not appear in an ARN this service mints (the modelled ARN
/// patterns allow `[a-z\-0-9]+` there) or is longer than any region identifier
/// ([`MAX_REGION_LENGTH`]) — the segment is carried by every ARN this service stores,
/// so an unbounded one would inflate every stored record.
pub fn request_region(ctx: &smithy_server_runtime::OperationContext<'_>) -> String {
    ::emulator_server::sigv4_credential_scope(&ctx.parts().headers)
        .map(|scope| scope.region)
        .filter(|region| {
            !region.is_empty()
                && region.len() <= MAX_REGION_LENGTH
                && region
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        .unwrap_or_else(|| DEFAULT_REGION.to_string())
}

/// Whether a create or an update request carried the credential token DataSync stores for
/// a location: a token that is present and not empty.
///
/// One reading for every kind of location that keeps one, so each of them resolves
/// [`ComAmazonawsDatasyncFmrsserviceState::location_secret`] from the same question.
pub fn carries_credential(token: Option<&str>) -> bool {
    token.is_some_and(|token| !token.is_empty())
}

/// The authentication method that makes an Azure Blob Storage location's access depend on
/// a credential DataSync holds, as the modelled `AzureBlobAuthenticationType` enum spells
/// it (`SAS | NONE | OIDC`).
pub const AZURE_BLOB_SAS_AUTHENTICATION_TYPE: &str = "SAS";

/// Whether an Azure Blob Storage location authenticating this way holds a credential of
/// its own at all.
///
/// The credential such a location keeps is a shared access signature, which DataSync
/// presents only under the authentication method named for it: the other modelled values
/// reach the container without one — `NONE` anonymously, `OIDC` with a token DataSync
/// exchanges the federated identity for — so a location authenticating any other way
/// holds no secret, and a read of it reports none.
pub fn azure_blob_authentication_carries_credential(authentication_type: &str) -> bool {
    authentication_type == AZURE_BLOB_SAS_AUTHENTICATION_TYPE
}

/// The rule both secret-configuration members document, as they word it, for the
/// `operation` whose request names them.
///
/// It opens every refusal a combination of those members earns, so the create and the
/// update of one kind of location word that refusal identically apart from the operation
/// each names.
pub fn credential_parameter_rule(operation: &str) -> String {
    let article = if operation.starts_with(['A', 'E', 'I', 'O', 'U']) {
        "an"
    } else {
        "a"
    };
    format!(
        "You can use either CmkSecretConfig (with SasConfiguration) or CustomSecretConfig \
         (without SasConfiguration) to provide credentials for {article} {operation} request."
    )
}

/// The ARN of the DataSync-managed Secrets Manager secret that holds the access
/// credential of the location `location_arn` addresses, in `region`.
///
/// One location has one DataSync-managed secret, so this handle is a function of the
/// LOCATION and not of the moment it was asked for: every read of the location reports the
/// same ARN, and a request that puts a fresh credential in that secret, or re-encrypts it
/// under a customer-managed key, leaves the handle where it is. That is what makes the
/// reported ARN usable — a client grants access to it in a policy, audits it, or passes it
/// back in a secret-configuration member — because a secret named afresh per call would
/// name a secret the location no longer admits to holding.
///
/// The ARN carries both halves of the form such a secret's ARN has: a name in the
/// namespace the managing service reserves for its own secrets
/// ([`MANAGED_SECRET_NAME_PREFIX`]) followed by the identifier that tells one location's
/// secret from another's, and the hyphen and six characters Secrets Manager "automatically
/// adds … after the secret name" in every ARN it hands out — so a client that strips those
/// six characters recovers the secret's name, and the only hyphen in the resource is the
/// one that precedes them. The identifier is minted name-based over the location's own ARN,
/// so it is opaque, one per location, and the same on every boot.
pub fn managed_secret_arn(region: &str, location_arn: &str) -> String {
    let name = ::uuid::Uuid::new_v5(&MANAGED_SECRET_NAMESPACE, location_arn.as_bytes()).simple();
    ::engine::emulator_arn(
        SECRETS_MANAGER_ARN_NAMESPACE,
        region,
        &format!(
            "secret:{MANAGED_SECRET_NAME_PREFIX}{name}-{suffix}",
            suffix = secrets_manager_arn_suffix(location_arn),
        ),
    )
}

/// The DataSync-managed secret of the location `location_arn` addresses: the one it is
/// already recorded as holding, or — for a location that holds none yet, or holds its
/// credential in a secret the CALLER manages — the secret of its own
/// ([`managed_secret_arn`]).
///
/// Preferring the recorded handle is what keeps a location's reported secret identical
/// across requests however they are signed: the ARN was stored with the credential scope
/// of the request that first put a credential in it.
fn managed_secret_of(region: &str, location_arn: &str, current: &LocationSecret) -> String {
    current
        .managed_secret_arn()
        .map(str::to_string)
        .unwrap_or_else(|| managed_secret_arn(region, location_arn))
}

/// The namespace this service mints the names of its managed secrets in: one fixed
/// identifier of its own, so a location's secret is named the same on every boot.
const MANAGED_SECRET_NAMESPACE: ::uuid::Uuid =
    ::uuid::Uuid::from_u128(0x7f31_6c0a_52d4_4b8e_9a67_0c15_3ed8_b472);

/// The namespace the six characters at the end of a managed secret's ARN are minted in: a
/// second fixed identifier, because that suffix is Secrets Manager's to choose rather than
/// a re-spelling of the name it follows.
const MANAGED_SECRET_SUFFIX_NAMESPACE: ::uuid::Uuid =
    ::uuid::Uuid::from_u128(0x2c84_f1b6_7e05_4a39_8d12_46ab_90c7_e5f3);

/// The six characters Secrets Manager ends the ARN of the secret of the location
/// `location_arn` addresses with.
///
/// Drawn from the ASCII letters and digits that service's own suffixes carry, over an
/// identifier minted name-based from the location's ARN, so the suffix belongs to the
/// secret for as long as that secret exists and is the same on every read.
fn secrets_manager_arn_suffix(location_arn: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    const SUFFIX_LEN: usize = 6;
    ::uuid::Uuid::new_v5(&MANAGED_SECRET_SUFFIX_NAMESPACE, location_arn.as_bytes()).as_bytes()
        [..SUFFIX_LEN]
        .iter()
        .map(|byte| char::from(ALPHABET[usize::from(*byte) % ALPHABET.len()]))
        .collect()
}

/// A `SystemTime` as the modelled `Time` timestamp.
///
/// Truncated to whole milliseconds, which is the finest granularity DataSync reports a
/// timestamp at: a reported instant carries no digit the service would not have reported,
/// so a client that formats an epoch-seconds timestamp reads the same value back whatever
/// resolution the host clock happens to have.
pub fn as_timestamp(at: SystemTime) -> ::aws_smithy_types::DateTime {
    let since_epoch = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    ::aws_smithy_types::DateTime::from_millis(
        i64::try_from(since_epoch.as_millis()).unwrap_or(i64::MAX),
    )
}

/// Whole milliseconds from `from` to `to`, or 0 when `to` precedes `from`.
pub fn millis_between(from: SystemTime, to: SystemTime) -> i64 {
    to.duration_since(from)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// The protocol an object storage location whose request named none ends up with:
/// "If not specified, the default value is HTTPS" (`ServerProtocol`'s own
/// documentation).
pub const DEFAULT_SERVER_PROTOCOL: &str = "HTTPS";

/// The port an object storage request that named none ends up with: the one its
/// protocol speaks.
///
/// The modelled `ObjectStorageServerProtocol` has exactly two values, and each has a
/// well-known port — 443 for HTTPS, 80 for HTTP — so an unspecified `ServerPort`
/// resolves to the default port of the protocol the location uses.
pub fn default_server_port(server_protocol: &str) -> i32 {
    if server_protocol == "HTTP" {
        80
    } else {
        443
    }
}

/// The mount version a request that named none ends up with, for both protocols a
/// DataSync agent mounts a file server over.
///
/// `AUTOMATIC` is the value both mount-option members document as their default
/// ("`AUTOMATIC` (default)" in `NfsMountOptions$Version` and
/// `SmbMountOptions$Version`), and it is what it says: the agent and the file server
/// negotiate the version between them.
pub const DEFAULT_MOUNT_VERSION: &str = "AUTOMATIC";

/// The authentication protocol an SMB location whose request named none ends up with:
/// "DataSync supports `NTLM` (default) and `KERBEROS` authentication"
/// (`CreateLocationSmb$AuthenticationType`).
pub const DEFAULT_SMB_AUTHENTICATION_TYPE: &str = "NTLM";

/// The subdirectory an HDFS location whose request named none ends up with: "If the
/// subdirectory isn't specified, it will default to `/`"
/// (`CreateLocationHdfs$Subdirectory`).
pub const DEFAULT_HDFS_SUBDIRECTORY: &str = "/";

/// The block size an HDFS location whose request named none writes with: "The default
/// block size is 128 mebibytes (MiB)" (`CreateLocationHdfs$BlockSize`).
pub const DEFAULT_HDFS_BLOCK_SIZE: i32 = 128 * 1024 * 1024;

/// How many DataNodes an HDFS location whose request named none replicates to: "By
/// default, data is replicated to three DataNodes"
/// (`CreateLocationHdfs$ReplicationFactor`).
pub const DEFAULT_HDFS_REPLICATION_FACTOR: i32 = 3;

/// The Quality of Protection setting an HDFS request that named none ends up with:
/// "If `QopConfiguration` isn't specified, `RpcProtection` and `DataTransferProtection`
/// default to `PRIVACY`" (`CreateLocationHdfs$QopConfiguration`).
pub const DEFAULT_QOP_PROTECTION: &str = "PRIVACY";

/// The Quality of Protection settings in force for an HDFS location, from what its
/// request named.
///
/// The member documents both halves of the rule: an unspecified configuration leaves both
/// settings at [`DEFAULT_QOP_PROTECTION`], and "If you set `RpcProtection` or
/// `DataTransferProtection`, the other parameter assumes the same value" — so a request
/// naming one of the two settles both.
pub fn resolved_qop_configuration(requested: Option<&QopConfiguration>) -> QopConfiguration {
    let rpc = requested.and_then(|qop| qop.rpc_protection.clone());
    let data = requested.and_then(|qop| qop.data_transfer_protection.clone());
    let fallback = rpc
        .clone()
        .or_else(|| data.clone())
        .unwrap_or_else(|| DEFAULT_QOP_PROTECTION.to_string());
    QopConfiguration {
        rpc_protection: Some(rpc.unwrap_or_else(|| fallback.clone())),
        data_transfer_protection: Some(data.unwrap_or(fallback)),
    }
}

/// The class discriminator DataSync reports for a request that names a location the
/// account does not hold.
///
/// Every client failure of every DataSync operation is the one modelled client error,
/// so the refusal CLASS is carried by the two code members of that error rather than by
/// a distinct exception shape — and a caller branching on "the location is gone" reads
/// it there.
pub const LOCATION_NOT_FOUND_CODE: &str = "LocationNotFound";

/// The class discriminator DataSync reports for a delete of a location a transfer task
/// still names as one of its endpoints.
///
/// A task copies one location onto another and keeps both endpoints for as long as it
/// exists, so the location is a resource another resource DEPENDS on rather than a bad
/// parameter value: the refusal names that dependency, and a caller branching on "something
/// still uses this location" reads the discriminator in both code members like every other
/// refusal class of this service.
pub const LOCATION_IN_USE_CODE: &str = "LocationInUse";

/// The class discriminator DataSync reports for a request whose parameters it will not
/// accept — a member outside the values the operation takes, or a dependency between
/// members that the shapes alone cannot state.
///
/// Carried by both code members of the modelled client error, like every other refusal
/// class of this service.
pub const INVALID_PARAMETER_CODE: &str = "InvalidParameter";

/// The class discriminator DataSync reports for a set of task options whose members
/// contradict each other \u2014 each value legal on its own, the COMBINATION not.
///
/// A combination is a rule about the sync options as a whole rather than about one bad
/// value, so it has a class of its own: a caller that can fix a bad pair by changing the
/// options it sends branches on this, where [`INVALID_PARAMETER_CODE`] tells it only that
/// some parameter was not accepted. Carried by both code members of the modelled client
/// error, like every other refusal class of this service.
pub const INVALID_SYNC_OPTION_CODE: &str = "InvalidSyncOption";

/// The class discriminator DataSync reports for a task whose two `LocationArn` members
/// name the SAME location.
///
/// A task copies one location onto another, so the degenerate pair breaks a rule of its
/// own rather than being a bad parameter value: the refusal names that rule, and a caller
/// branching on it reads the discriminator in both code members like every other refusal
/// class of this service.
pub const DEST_LOC_SAME_AS_SRC_LOC_CODE: &str = "DestLocSameAsSrcLoc";

/// The class discriminator DataSync reports for a task the account does not hold.
///
/// It is not the resource name the caller used: the surface that holds transfer tasks calls
/// one a sync set, and the discriminator is that surface's own name for the thing it could
/// not resolve. A caller branching on "the task is gone" reads this value, so it cannot be
/// derived from anything else in the response.
pub const SYNC_SET_NOT_FOUND_CODE: &str = "SyncSetNotFound";

/// The refusal a `TaskArn` that names no task this account holds earns, wherever an
/// operation of the task surface resolves one.
///
/// The message identifies the task by its bare resource id, and both code members carry the
/// one class discriminator, like every other refusal class of this service.
pub fn task_not_found(task_arn: &str) -> InvalidRequestException {
    let code = Some(SYNC_SET_NOT_FOUND_CODE.to_string());
    InvalidRequestException {
        message: Some(format!("Task {} is not found.", resource_id(task_arn))),
        error_code: code.clone(),
        datasync_error_code: code,
    }
}

/// The class discriminator DataSync reports for a request naming a task EXECUTION the
/// account does not hold.
///
/// Like the task's own not-found discriminator ([`SYNC_SET_NOT_FOUND_CODE`]) it is the
/// name the surface holding transfer runs uses for the thing it could not resolve — a sync
/// task — rather than the resource name the caller used, and it is carried by both code
/// members of the modelled client error like every other refusal class of this service.
pub const SYNC_TASK_NOT_FOUND_CODE: &str = "SyncTaskNotFound";

/// The refusal a `TaskExecutionArn` that names no execution this account holds earns,
/// wherever an operation resolves one.
///
/// Worded like the task refusal beside it ([`task_not_found`]): the execution is identified
/// by its bare resource id ([`resource_id`] — the `exec-…` segment), never by the ARN that
/// addressed it, and both code members carry the one class discriminator.
pub fn execution_not_found(task_execution_arn: &str) -> InvalidRequestException {
    let code = Some(SYNC_TASK_NOT_FOUND_CODE.to_string());
    InvalidRequestException {
        message: Some(format!(
            "Task execution {} is not found.",
            resource_id(task_execution_arn)
        )),
        error_code: code.clone(),
        datasync_error_code: code,
    }
}

/// The `ErrorCode` a run that was STOPPED while it was under way reports.
///
/// A run that had launched was part way through an operation of its own when it was
/// stopped, so what it reports is that operation being made invalid by the cancellation.
/// Reported through `Result.ErrorCode` with [`INTERRUPTED_ERROR_DETAIL`] beside it, like
/// the code any other run that did not finish its work reports.
pub const INTERRUPTED_ERROR_CODE: &str = "InvalidOpOnCancelledTask";

/// The `ErrorDetail` reported beside [`INTERRUPTED_ERROR_CODE`].
pub const INTERRUPTED_ERROR_DETAIL: &str = "Invalid operation on a cancelled task";

/// The `ErrorCode` a run that was stopped before it ever launched reports.
///
/// Nothing of this run had begun, so there was no operation of its own to interrupt: the
/// cancellation itself is the whole of what it reports.
pub const CANCELLED_ERROR_CODE: &str = "SyncCancelled";

/// The `ErrorDetail` reported beside [`CANCELLED_ERROR_CODE`].
pub const CANCELLED_ERROR_DETAIL: &str = "This task execution was cancelled";

/// The status word the run bookkeeping BEHIND the API records for a run that has ENDED.
///
/// The API-level [`TaskExecutionStatus`] of an ended run says HOW it ended — it finished
/// its work, or it did not — while the bookkeeping the service refuses requests against
/// records only that the run is over, so every ended run sits in this one status whichever
/// of the two API statuses it reports.
pub const ENDED_INTERNAL_STATUS: &str = "COMPLETED";

/// The status word a refusal that states the status a run is in uses for a run in API
/// status `status`.
///
/// The refusals of the run surface are worded against the internal bookkeeping, which
/// collapses both ways a run can end into [`ENDED_INTERNAL_STATUS`]; a run that has not
/// ended is in the status every observer of it reads.
fn internal_status(status: TaskExecutionStatus) -> &'static str {
    if status.is_terminal() {
        ENDED_INTERNAL_STATUS
    } else {
        status.as_str()
    }
}

/// The refusal a request to stop a run that has already ENDED earns.
///
/// A run that has ended has no transfer left to interrupt, so what the refusal states is
/// the status the run is in — the INTERNAL status of the run ([`internal_status`]), which is
/// the one every ended run sits in — and nothing else: the sentence names neither the run
/// nor the API-level status `DescribeTaskExecution` reports for it, so one error class
/// reports one string however the run ended.
pub fn execution_not_cancellable(status: TaskExecutionStatus) -> InvalidRequestException {
    let message = format!(
        "Sync task cannot be cancelled in its current status: {status}.",
        status = internal_status(status)
    );
    InvalidRequestException {
        message: Some(message),
        error_code: None,
        datasync_error_code: None,
    }
}

/// The refusal a `LocationArn` a TASK references that names no location this account holds
/// earns.
///
/// The same class as a location operation's own not-found refusal
/// ([`LocationRefusal::not_found`]), stated by the task surface: that surface identifies the
/// location it could not resolve by its bare resource id, and names no request member — the
/// rule the pair of `LocationArn` members a task carries breaks is the same one whichever of
/// them held the unresolvable value.
pub fn referenced_location_not_found(location_arn: &str) -> InvalidRequestException {
    let code = Some(LOCATION_NOT_FOUND_CODE.to_string());
    InvalidRequestException {
        message: Some(format!(
            "Location {} is not found.",
            resource_id(location_arn)
        )),
        error_code: code.clone(),
        datasync_error_code: code,
    }
}

/// Why resolving a `LocationArn` against this service's state refused the request.
///
/// Carries what the modelled client error reports: the message, and the class
/// discriminator when the refusal class has one. One refusal type for every operation
/// that resolves a location, so a read, an update and a delete word and classify a
/// missing location the same way.
#[derive(Debug, Clone)]
pub struct LocationRefusal {
    pub message: String,
    /// The value BOTH `errorCode` and `datasyncErrorCode` carry, when this refusal
    /// class has a published discriminator.
    pub error_code: Option<String>,
}

impl LocationRefusal {
    /// The refusal an ARN that names no location this account holds earns, reported by an
    /// operation of the LOCATION surface — one whose own addressed resource is that
    /// location.
    ///
    /// That surface identifies the location by the ARN the request carried, where the task
    /// surface identifies a location it references by its bare resource id
    /// ([`referenced_location_not_found`]): each names the resource the way the surface that
    /// raised the refusal addresses one.
    pub fn not_found(location_arn: &str) -> Self {
        Self {
            message: format!("Location {location_arn} is not found."),
            error_code: Some(LOCATION_NOT_FOUND_CODE.to_string()),
        }
    }

    /// The refusal a delete of a location a transfer task still names as an endpoint
    /// earns.
    ///
    /// The location is identified by its bare resource id ([`resource_id`]), as the task
    /// surface identifies a location it references ([`referenced_location_not_found`]):
    /// what the sentence states is the DEPENDENCY another resource has on this location,
    /// which is a fact of the location rather than of the ARN the request happened to
    /// address it by.
    pub fn in_use(location_arn: &str) -> Self {
        Self {
            message: format!("Location {} is in use.", resource_id(location_arn)),
            error_code: Some(LOCATION_IN_USE_CODE.to_string()),
        }
    }

    /// The refusal an ARN that names a location of another kind than the one the asking
    /// operation reports on earns.
    pub fn kind_mismatch(location_arn: &str, expected: LocationKind) -> Self {
        Self {
            message: format!(
                "Location {location_arn} is not {described} location.",
                described = expected.described()
            ),
            error_code: None,
        }
    }

    /// This refusal as the modelled client error every location operation reports it
    /// through: one discriminator fills both code members.
    pub fn into_invalid_request(self) -> InvalidRequestException {
        InvalidRequestException {
            message: Some(self.message),
            error_code: self.error_code.clone(),
            datasync_error_code: self.error_code,
        }
    }
}

/// A location borrowed for an update: the members EVERY location has that an
/// `UpdateLocation*` can change, beside the per-kind configuration `C` it changes the
/// rest of.
///
/// One reading for every kind of location whose update is implemented, so each of them
/// writes the shared members the same way.
#[derive(Debug)]
pub struct LocationMut<'a, C> {
    pub location_uri: &'a mut String,
    pub subdirectory: &'a mut Option<String>,
    pub agent_arns: &'a mut Vec<String>,
    pub config: &'a mut C,
}

/// An object storage location borrowed for an update — what
/// `UpdateLocationObjectStorage` writes.
pub type ObjectStorageLocationMut<'a> = LocationMut<'a, ObjectStorageLocationConfig>;

/// An Azure Blob Storage location borrowed for an update — what
/// `UpdateLocationAzureBlob` writes.
pub type AzureBlobLocationMut<'a> = LocationMut<'a, AzureBlobLocationConfig>;

/// The task options a `CreateTask` that declared none ends up with.
///
/// Every value is the default the Smithy model's own member documentation names:
/// `OverwriteMode ALWAYS`, `Atime BEST_EFFORT`, `Mtime PRESERVE`, `Uid INT_VALUE`,
/// `Gid INT_VALUE`, `PreserveDeletedFiles PRESERVE`, `PreserveDevices NONE`,
/// `PosixPermissions PRESERVE`, `TaskQueueing ENABLED`, `TransferMode CHANGED`,
/// `SecurityDescriptorCopyFlags OWNER_DACL`, `ObjectTags PRESERVE`,
/// `ObjectMetadata PRESERVE`. `VerifyMode` is mode-dependent: the model documents
/// `ONLY_FILES_TRANSFERRED` as "the default option for Enhanced mode tasks" and
/// `POINT_IN_TIME_CONSISTENT` as "the default option for Basic mode tasks".
/// `BytesPerSecond` is the no-limit sentinel the member's `range` admits (`min: -1`),
/// and `LogLevel` is `OFF`, the value the model describes as publishing no logs —
/// which is what a task with no `CloudWatchLogGroupArn` does. `PreserveNfsAcls` is
/// `NONE`: copying the NFS access control lists of a transfer's files is something a
/// caller asks for, so a task that asked for nothing ignores them.
pub fn default_options(task_mode: &str) -> Options {
    Options {
        preserve_nfs_acls: Some(PRESERVE_METADATA_NONE.to_string()),
        verify_mode: Some(
            if task_mode == ENHANCED_TASK_MODE {
                "ONLY_FILES_TRANSFERRED"
            } else {
                VERIFY_MODE_WITHOUT_ENHANCED_SUPPORT
            }
            .to_string(),
        ),
        overwrite_mode: Some("ALWAYS".to_string()),
        atime: Some("BEST_EFFORT".to_string()),
        mtime: Some("PRESERVE".to_string()),
        uid: Some("INT_VALUE".to_string()),
        gid: Some("INT_VALUE".to_string()),
        preserve_deleted_files: Some("PRESERVE".to_string()),
        preserve_devices: Some("NONE".to_string()),
        posix_permissions: Some("PRESERVE".to_string()),
        bytes_per_second: Some(-1),
        task_queueing: Some("ENABLED".to_string()),
        log_level: Some("OFF".to_string()),
        transfer_mode: Some("CHANGED".to_string()),
        security_descriptor_copy_flags: Some("OWNER_DACL".to_string()),
        object_tags: Some("PRESERVE".to_string()),
        object_metadata: Some("PRESERVE".to_string()),
    }
}

/// Whether `options` leave this service free to put a run into its task's queue.
///
/// `TaskQueueing` is documented "`ENABLED` by default", so a set of options that names
/// nothing queues: only the value that turns queueing off takes the queue away.
pub fn queueing_enabled(options: &Options) -> bool {
    options.task_queueing.as_deref() != Some(TASK_QUEUEING_DISABLED)
}

/// The `TaskQueueing` value that keeps a run out of its task's queue.
const TASK_QUEUEING_DISABLED: &str = "DISABLED";

/// `base` with every member the caller declared in `requested` replacing it.
///
/// Used twice, for the same reason the model documents once ("Each option has a
/// default value… You also can override your task options for each task execution"):
/// `CreateTask` overlays the request's `Options` on [`default_options`], and
/// `StartTaskExecution` overlays `OverrideOptions` on the task's stored options.
pub fn overlay_options(base: &Options, requested: Option<&Options>) -> Options {
    let Some(requested) = requested else {
        return base.clone();
    };
    Options {
        preserve_nfs_acls: requested
            .preserve_nfs_acls
            .clone()
            .or_else(|| base.preserve_nfs_acls.clone()),
        verify_mode: requested
            .verify_mode
            .clone()
            .or_else(|| base.verify_mode.clone()),
        overwrite_mode: requested
            .overwrite_mode
            .clone()
            .or_else(|| base.overwrite_mode.clone()),
        atime: requested.atime.clone().or_else(|| base.atime.clone()),
        mtime: requested.mtime.clone().or_else(|| base.mtime.clone()),
        uid: requested.uid.clone().or_else(|| base.uid.clone()),
        gid: requested.gid.clone().or_else(|| base.gid.clone()),
        preserve_deleted_files: requested
            .preserve_deleted_files
            .clone()
            .or_else(|| base.preserve_deleted_files.clone()),
        preserve_devices: requested
            .preserve_devices
            .clone()
            .or_else(|| base.preserve_devices.clone()),
        posix_permissions: requested
            .posix_permissions
            .clone()
            .or_else(|| base.posix_permissions.clone()),
        bytes_per_second: requested.bytes_per_second.or(base.bytes_per_second),
        task_queueing: requested
            .task_queueing
            .clone()
            .or_else(|| base.task_queueing.clone()),
        log_level: requested.log_level.clone().or_else(|| base.log_level.clone()),
        transfer_mode: requested
            .transfer_mode
            .clone()
            .or_else(|| base.transfer_mode.clone()),
        security_descriptor_copy_flags: requested
            .security_descriptor_copy_flags
            .clone()
            .or_else(|| base.security_descriptor_copy_flags.clone()),
        object_tags: requested
            .object_tags
            .clone()
            .or_else(|| base.object_tags.clone()),
        object_metadata: requested
            .object_metadata
            .clone()
            .or_else(|| base.object_metadata.clone()),
    }
}

/// The `Options` value of every metadata member that means the metadata it names is not
/// carried across: "NONE - Ignores UID and GID", "NONE - Ignores POSIX-style
/// permissions" (`Options$Uid`, `Options$Gid`, `Options$PosixPermissions`).
pub const PRESERVE_METADATA_NONE: &str = "NONE";

/// `options` as they were actually IN FORCE for a transfer between a `source` and a
/// `destination` of these kinds.
///
/// A task's `Options` are its configuration; what one execution reports are the options
/// that run applied, and a run applies a metadata option only where the two ends of the
/// transfer carry that kind of metadata at all. The metadata each member names says
/// which:
///
/// * `Uid`, `Gid` and `PosixPermissions` are the POSIX owner, group and mode of a FILE
///   ([`LocationKind::is_file_system`]), so a run between two object stores has none to
///   read or to write and reports them as [`PRESERVE_METADATA_NONE`].
/// * `SecurityDescriptorCopyFlags` selects components of an SMB security descriptor,
///   which the member documents as used only between the two kinds of location that keep
///   one ([`LocationKind::carries_smb_security_descriptors`]).
///
/// Every other member describes something both kinds of location keep — a timestamp, a
/// tag set, user metadata, how much bandwidth to use, what to verify — so it is in force
/// however the two ends store their data and is reported as configured.
pub fn applied_options(
    options: &Options,
    source: LocationKind,
    destination: LocationKind,
) -> Options {
    let ignored = || Some(PRESERVE_METADATA_NONE.to_string());
    let posix = source.is_file_system() || destination.is_file_system();
    let smb = source.carries_smb_security_descriptors()
        && destination.carries_smb_security_descriptors();
    Options {
        uid: if posix { options.uid.clone() } else { ignored() },
        gid: if posix { options.gid.clone() } else { ignored() },
        posix_permissions: if posix {
            options.posix_permissions.clone()
        } else {
            ignored()
        },
        security_descriptor_copy_flags: if smb {
            options.security_descriptor_copy_flags.clone()
        } else {
            ignored()
        },
        ..options.clone()
    }
}

/// The bucket or access-point name an `S3BucketArn` addresses.
///
/// The member's three modelled ARN forms all put the name last in the resource
/// segment: `arn:<p>:s3:::<bucket>`, `arn:<p>:s3:<region>:<account>:accesspoint/<name>`
/// and `arn:<p>:s3-outposts:<region>:<account>:outpost/<outpost>/accesspoint/<name>`.
pub fn s3_bucket_name(bucket_arn: &str) -> String {
    let resource = bucket_arn.splitn(6, ':').nth(5).unwrap_or(bucket_arn);
    resource
        .split(['/', ':'])
        .next_back()
        .unwrap_or(resource)
        .to_string()
}

/// The same member narrowed to the form that names a BUCKET: the bucket name of an
/// `arn:<partition>:s3:::<bucket>`, and `None` for either access-point form, which names a
/// resource of its own rather than a bucket.
///
/// The one reading of that distinction, for a caller that has to ask the object store about
/// the bucket itself ([`transfer::bucket_is_absent`]): a bucket ARN is the form carrying
/// neither a Region nor an account, whose whole resource is the name
/// [`s3_bucket_name`] reports.
pub fn s3_plain_bucket_name(bucket_arn: &str) -> Option<&str> {
    let arn = ::service_common::arn::parse_of(bucket_arn, "s3")?;
    if !arn.region.is_empty() || !arn.account.is_empty() {
        return None;
    }
    (!arn.resource.is_empty() && !arn.resource.contains(['/', ':'])).then_some(arn.resource)
}

/// A pair of `Options` members whose values are each legal on its own and which
/// contradict each other, so a request carrying both is refused.
///
/// The modelled enums admit each value independently; what the pairs here state is the
/// dependency BETWEEN two members that no shape can state, which is why every one of
/// them is grounded in what the service documents or does rather than in the model's
/// enum domains.
struct OptionConflict {
    /// The first member and the value of it that takes part in the conflict.
    first: (&'static str, &'static str),
    /// The second member and its conflicting value.
    second: (&'static str, &'static str),
    /// Whether the dependency applies only to a `BASIC` mode task, as the members whose
    /// documentation scopes it that way ("The following applies only to Basic mode
    /// tasks") require.
    basic_mode_only: bool,
}

/// Every `Options` combination this service refuses, in the order it reports them.
///
/// A set of options can name more than one refused pair at once, and DataSync names ONE
/// of them: the pair whose dependency it documents between the two members, which is why
/// the entries grounded in a member's own documentation come before the ones only the
/// service's behaviour shows. [`conflicting_options`] reports the first entry here that
/// the options match.
///
/// * `TransferMode ALL` with `PreserveDeletedFiles REMOVE`: "If you set this parameter
///   to REMOVE, you can't set TransferMode to ALL. When you transfer all data, DataSync
///   doesn't scan your destination location and doesn't know what to delete"
///   (`PreserveDeletedFiles`' own documentation).
/// * `Atime BEST_EFFORT` with `Mtime NONE`, and `Atime NONE` with `Mtime PRESERVE`:
///   "If Atime is set to BEST_EFFORT, Mtime must be set to PRESERVE… If Atime is set to
///   NONE, Mtime must also be NONE" (`Atime`'s own documentation), which applies to
///   Basic mode tasks.
/// * `TransferMode ALL` with `OverwriteMode NEVER`: a transfer that "copies everything
///   in the source to the destination without comparing differences between the
///   locations" cannot at the same time "not overwrite data in the destination", so the
///   two options cancel each other out and DataSync refuses the pair. No member documents
///   the dependency, so it is ranked last: a set of options naming this pair AND a
///   documented one earns the documented pair's refusal.
const OPTION_CONFLICTS: &[OptionConflict] = &[
    OptionConflict {
        first: ("TransferMode", "ALL"),
        second: ("PreserveDeletedFiles", "REMOVE"),
        basic_mode_only: false,
    },
    OptionConflict {
        first: ("Atime", "BEST_EFFORT"),
        second: ("Mtime", "NONE"),
        basic_mode_only: true,
    },
    OptionConflict {
        first: ("Atime", "NONE"),
        second: ("Mtime", "PRESERVE"),
        basic_mode_only: true,
    },
    OptionConflict {
        first: ("TransferMode", "ALL"),
        second: ("OverwriteMode", "NEVER"),
        basic_mode_only: false,
    },
];

/// The refusal the EFFECTIVE options of a task or of a task execution earn for naming a
/// contradictory combination, if they do.
///
/// `Some` is the whole modelled client error the calling operation reports, with the
/// members and their values named the way DataSync names them and the sync-option class
/// ([`INVALID_SYNC_OPTION_CODE`]) in both code members — a contradictory PAIR is a rule
/// about the options as a whole, not one bad value — so every operation that resolves a
/// set of options refuses one identically. The options passed in are the resolved ones —
/// the request's values over the defaults — because a combination is contradictory whether
/// the caller spelled both halves of it or took one from a default.
pub fn conflicting_options(options: &Options, task_mode: &str) -> Option<InvalidRequestException> {
    let value = |member: &str| -> &str {
        match member {
            "TransferMode" => options.transfer_mode.as_deref(),
            "OverwriteMode" => options.overwrite_mode.as_deref(),
            "PreserveDeletedFiles" => options.preserve_deleted_files.as_deref(),
            "Atime" => options.atime.as_deref(),
            "Mtime" => options.mtime.as_deref(),
            _ => None,
        }
        .unwrap_or_default()
    };
    OPTION_CONFLICTS
        .iter()
        .find(|conflict| {
            (!conflict.basic_mode_only || task_mode != ENHANCED_TASK_MODE)
                && value(conflict.first.0) == conflict.first.1
                && value(conflict.second.0) == conflict.second.1
        })
        .map(|conflict| {
            let code = Some(INVALID_SYNC_OPTION_CODE.to_string());
            InvalidRequestException {
                message: Some(format!(
                    "Invalid SyncOption value. Option: {first},{second}, Value: {first_value},{second_value}.",
                    first = conflict.first.0,
                    second = conflict.second.0,
                    first_value = conflict.first.1,
                    second_value = conflict.second.1,
                )),
                error_code: code.clone(),
                datasync_error_code: code,
            }
        })
}

/// The `TaskMode` whose transfer DataSync lists, prepares, transfers and verifies in
/// parallel, and which for that reason both takes a different `VerifyMode` default and
/// lifts the metadata dependencies the other mode has.
pub const ENHANCED_TASK_MODE: &str = "ENHANCED";

/// The `VerifyMode` value the mode above cannot be configured with: `Options$VerifyMode`'s
/// own documentation says of `POINT_IN_TIME_CONSISTENT` that it "is the default option for
/// Basic mode tasks and isn't currently supported with Enhanced mode tasks".
const VERIFY_MODE_WITHOUT_ENHANCED_SUPPORT: &str = "POINT_IN_TIME_CONSISTENT";

/// The whole message a set of options asking an Enhanced mode task to verify that both
/// locations are fully synchronized is refused with.
///
/// FIXED text for this refusal class: the rule holds for one task mode and one verification
/// option, so the sentence names no value the request carried and has no slot to fill.
const VERIFY_MODE_WITHOUT_ENHANCED_SUPPORT_MESSAGE: &str =
    "Invalid parameter: With TaskMode ENHANCED, DataSync can't verify that both locations \
     are fully synchronized. Specify a different task verification option. We recommend \
     verifying only what DataSync transfers..";

/// The refusal the EFFECTIVE options of a task or of a task execution earn for asking for a
/// verification the task's MODE does not support, if they do.
///
/// A dependency BETWEEN a member of `Options` and the task's mode, which no shape can state:
/// the two modelled values the mode admits differ in what their transfer can verify, and the
/// one above is documented as not supported by the parallel mode. The options passed in are
/// the resolved ones — the request's values over the defaults — because the mode does not
/// support that verification whether the caller spelled it or inherited it, and `Some` is the
/// whole modelled client error the calling operation reports — one member's value the
/// operation will not take, so the bad-parameter class ([`INVALID_PARAMETER_CODE`]) in both
/// code members — so every operation that resolves a set of options against a mode refuses
/// this identically.
pub fn unsupported_verify_mode(
    options: &Options,
    task_mode: &str,
) -> Option<InvalidRequestException> {
    (task_mode == ENHANCED_TASK_MODE
        && options.verify_mode.as_deref() == Some(VERIFY_MODE_WITHOUT_ENHANCED_SUPPORT))
    .then(|| {
        let code = Some(INVALID_PARAMETER_CODE.to_string());
        InvalidRequestException {
            message: Some(VERIFY_MODE_WITHOUT_ENHANCED_SUPPORT_MESSAGE.to_string()),
            error_code: code.clone(),
            datasync_error_code: code,
        }
    })
}

/// The `LogLevel` that publishes nothing: `Options$LogLevel` documents `OFF` as "No logs
/// are published", so it is the one value that asks DataSync for no logging at all.
pub const LOG_LEVEL_OFF: &str = "OFF";

/// The refusal a configuration that asks DataSync to PUBLISH logs with no log group to
/// publish them to earns, if it does.
///
/// `Options$LogLevel` "[s]pecifies the type of logs that DataSync publishes to a Amazon
/// CloudWatch Logs log group. To specify the log group, see CloudWatchLogGroupArn", and the
/// one value that publishes nothing is [`LOG_LEVEL_OFF`] — so every other value depends on a
/// log group being in force, a dependency between a member of `Options` and a member beside
/// it that no shape can state. `log_group_arn` is the group in force where the options are
/// resolved: the one the request declares, else the one the task already holds. The message
/// names the level that was asked for — the caller reads back the value it has to change, or
/// give a group for — and both code members carry the class this service reports for a
/// request whose members it will not accept ([`INVALID_PARAMETER_CODE`]), which is the class
/// for exactly this kind of fault: a dependency between members that the shapes alone cannot
/// state.
pub fn log_level_without_log_group(
    options: &Options,
    log_group_arn: Option<&str>,
) -> Option<InvalidRequestException> {
    let level = options.log_level.as_deref()?;
    if level == LOG_LEVEL_OFF || log_group_arn.is_some_and(|arn| !arn.is_empty()) {
        return None;
    }
    let code = Some(INVALID_PARAMETER_CODE.to_string());
    Some(InvalidRequestException {
        message: Some(format!(
            "No LogLevel may be set without a CloudWatch Log Group ARN. \
             LogLevel was set to {level}."
        )),
        error_code: code.clone(),
        datasync_error_code: code,
    })
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsDatasyncFmrsserviceState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsDatasyncFmrsserviceState>)
}
