// SPDX-License-Identifier: CC0-1.0

//! The stored CONFIGURATION of a function, and what one PUBLISHED VERSION of it is made of.
//!
//! Three records, kept together because they are one chain: the configuration a function holds
//! ([`FunctionConfig`], the members `FunctionConfiguration` reports), the snapshot of it one
//! `PublishVersion` froze ([`FunctionVersionRecord`]), and the lifecycle such a version carries
//! of its OWN where something had to succeed before it could serve — the snapshot a SnapStart
//! version is taken from ([`VersionLifecycle`]).
//!
//! The function record that holds them lives beside this module
//! ([`super::FunctionRecord`]), and every item here is re-exported from [`super`], so a handler
//! names them as `crate::state::…`.

use super::*;

/// The configuration of one function version — the members `FunctionConfiguration`
/// reports that a published version freezes.
///
/// Held apart from [`FunctionRecord`] so publishing a version is a snapshot of exactly
/// these fields and nothing else.
#[derive(Debug, Clone)]
pub struct FunctionConfig {
    /// The function's name (never an ARN or a qualified name).
    pub name: String,
    /// The execution role ARN, as supplied.
    pub role: String,
    /// The runtime identifier, absent for an `Image` package.
    pub runtime: Option<String>,
    /// The handler, absent for an `Image` package.
    pub handler: Option<String>,
    /// The description, when the caller gave one.
    pub description: Option<String>,
    /// The timeout, in seconds.
    pub timeout: i32,
    /// The memory size, in MB.
    pub memory_size: i32,
    /// `Zip` or `Image`.
    pub package_type: String,
    /// Exactly one architecture, per the model's `@length(min: 1, max: 1)`.
    pub architectures: Vec<String>,
    /// The environment the configuration HOLDS, when a call configured one: the variables it
    /// names, ordered so a read reports them deterministically.
    ///
    /// `None` for a function no call ever stated an `Environment` for, and `Some` for one
    /// that did — holding an EMPTY map when the call named no variable. A read reports the
    /// environment a function was CONFIGURED with, so `Some` of an empty map is reported as
    /// an `Environment` member whose `Variables` is empty, and `None` as no member at all.
    pub environment: Option<BTreeMap<String, String>>,
    /// The layer versions this configuration holds, in the order the caller named
    /// them, each resolved against the layer the store holds.
    pub layers: Vec<FunctionLayer>,
    /// The `/tmp` size, in MB.
    pub ephemeral_storage_mb: i32,
    /// The X-Ray tracing mode.
    pub tracing_mode: String,
    /// The KMS key ARN, when the caller named one.
    pub kms_key_arn: Option<String>,
    /// The size of the stored deployment package, in bytes; 0 when this emulator holds
    /// no bytes for it (an S3 object or a container image it does not resolve).
    pub code_size: i64,
    /// The base64 SHA-256 of the stored deployment package bytes; absent when this
    /// emulator holds no bytes to hash.
    pub code_sha256: Option<String>,
    /// ISO-8601 instant of the last change to this configuration.
    pub last_modified: String,
    /// The revision this configuration is at.
    pub revision_id: String,
    /// The VPC the function is attached to, when the caller named one.
    pub vpc_config: Option<VpcConfig>,
    /// `VpcConfigResponse$VpcId`: the VPC the subnets of [`Self::vpc_config`] belong to,
    /// resolved against the account's EC2 inventory by the write that applied the
    /// configuration ([`crate::state::vpc_interfaces`]). `None` for a function attached to no
    /// VPC, and for subnets this emulator's EC2 holds no record of — a reported id is one
    /// that was looked up.
    pub vpc_id: Option<String>,
    /// The dead-letter queue for failed asynchronous invocations, when the caller named
    /// one.
    pub dead_letter_config: Option<DeadLetterConfig>,
    /// The file systems the function mounts, in the order the caller named them (the
    /// model's `FileSystemConfigList` holds at most one).
    pub file_system_configs: Vec<FileSystemConfig>,
    /// The container image overrides, when the caller named any.
    pub image_config: Option<ImageConfig>,
    /// `SnapStart$ApplyOn`, when the caller set it.
    pub snap_start_apply_on: Option<String>,
    /// The CloudWatch Logs configuration, when the caller named one.
    pub logging_config: Option<LoggingConfig>,
    /// The capacity provider that manages this function's compute, when the caller
    /// named one.
    pub capacity_provider_config: Option<CapacityProviderConfig>,
    /// The durable-execution settings, when the caller named them.
    pub durable_config: Option<DurableConfig>,
    /// The customer-managed runtime the function runs on, when the caller named one:
    /// `FunctionRuntimeConfig` is "the customer-managed runtime configuration for your
    /// function. Specifies the customer-managed runtime and the runtime alias that your
    /// function uses." A function on a managed runtime holds none.
    pub runtime_config: Option<FunctionRuntimeConfig>,
    /// The accelerator settings of the function's execution environment, when the caller
    /// named them: `AcceleratorConfig` is "the accelerator resource settings for a Lambda
    /// execution environment, including the amount of accelerator memory to allocate." A
    /// function that asked for no accelerator holds none.
    pub accelerator_config: Option<AcceleratorConfig>,
    /// The tenant isolation settings, when the caller named them. `CreateFunction` is
    /// the only operation that sets this one: "Tenant isolation configuration cannot be
    /// modified after function creation", and `UpdateFunctionConfiguration` models no
    /// member for it.
    pub tenancy_config: Option<TenancyConfig>,
    /// `SigningProfileVersionArn`, "The ARN of the signing profile version": the publisher
    /// of the deployment package this configuration holds, read out of the signature that
    /// package itself carries by the deployment that stored it
    /// ([`crate::state::verified_package_signature`]). `None` for a package bearing no
    /// signature this emulator could verify, which is what an unsigned deployment is.
    pub signing_profile_version_arn: Option<String>,
    /// `SigningJobArn`, "The ARN of the signing job": the job that made that signature, as
    /// the signing service's own record of it names one. `None` for the same reason the
    /// member above is, and for a job that service no longer holds.
    pub signing_job_arn: Option<String>,
}

/// One published version of a function: its frozen configuration plus when it was
/// published.
#[derive(Debug, Clone)]
pub struct FunctionVersionRecord {
    /// The numeric version label ("1", "2", ...).
    pub version: u64,
    /// The configuration this version froze, carrying the version's OWN
    /// [`FunctionConfig::revision_id`] (see [`FunctionRecord::publish_next_version`]).
    pub config: FunctionConfig,
    /// The revision this publish LEFT the unpublished configuration at.
    ///
    /// Publishing is itself a change to the function, so it leaves the unpublished
    /// configuration at a fresh revision ([`FunctionRecord::publish_next_version`]), and
    /// every later change mints another one. So the unpublished configuration still
    /// standing at this revision is exactly the statement that nothing has changed since
    /// this version was published — which is the question "Lambda doesn't publish a version
    /// if the function's configuration and code haven't changed since the last version"
    /// asks.
    pub unpublished_revision_id: String,
    /// The deployment package this version froze.
    ///
    /// A version keeps its own copy of the package: `PublishVersion` "Creates a version
    /// from the current code and configuration of a function", and a later
    /// `UpdateFunctionCode` changes the unpublished version only — so the bytes a
    /// published version's `Code$Location` serves stay the ones it was published from.
    pub code: CodeRecord,
    /// ISO-8601 instant the version was published.
    pub created: String,
    /// The lifecycle this version carries of its OWN, for a version whose state is not simply
    /// the function's: a SnapStart version, which is usable only once the snapshot of an
    /// initialized execution environment has been taken for it ([`VersionLifecycle`]).
    ///
    /// `None` for every other version. "Creates a version from the current code and
    /// configuration of a function" is all it takes to publish one, so such a version is as
    /// ready as the function it froze and reports the function's own state.
    pub lifecycle: Option<VersionLifecycle>,
}

/// The lifecycle of ONE published version, apart from the function's.
///
/// SnapStart "create[s] a snapshot of the initialized execution environment when you publish a
/// function version" (`SnapStart$ApplyOn`), so such a version is not usable the instant it is
/// published: it is `Pending` while that snapshot is taken, and then settles into what the
/// snapshot came to — [`STATE_ACTIVE`] for a snapshot that was taken, and [`STATE_FAILED`]
/// with [`STATE_REASON_CODE_FUNCTION_ERROR`] for an initialization that failed, which is what
/// a before-snapshot runtime hook that raised fails
/// ([`crate::state::execution::snap_start_snapshot`]).
///
/// The version stays `Pending` for as long as the snapshot is still being taken, whatever the
/// clock has done, because nothing is settled while it is: a reader never sees such a version
/// `Active` and then `Failed`. Once the snapshot has come to something, the move out of
/// `Pending` is owed by the CLOCK like every other lifecycle move of this slice — the instant
/// it becomes due is stored once and [`Self::materialize`] applies it on a read
/// ([`FunctionRecord::materialize`]).
#[derive(Debug, Clone)]
pub struct VersionLifecycle {
    /// Whether the snapshot FAILED, once it has come to something — `None` while it is still
    /// being taken.
    pub snapshot_failed: Option<bool>,
    /// When the move out of [`STATE_PENDING`] becomes due, once the snapshot has come to
    /// something.
    pub active_due: Option<SystemTime>,
    /// Whether that move has been applied, which [`Self::materialize`] decides.
    pub settled: bool,
}

impl VersionLifecycle {
    /// The lifecycle of a version whose snapshot is BEING TAKEN: `Pending`, with nothing owed
    /// yet.
    #[must_use]
    pub fn snapshotting() -> Self {
        Self {
            snapshot_failed: None,
            active_due: None,
            settled: false,
        }
    }

    /// Record what the snapshot came to at `now`, which is what this version settles into
    /// [`ACTIVATION_DELAY`] later.
    ///
    /// The span is the one every other provisioning of this slice is owed at, and it is
    /// deliberately non-zero for the same reason: a caller that reads the version straight
    /// after publishing it still observes the `Pending` state the model documents and the
    /// state errors that go with it.
    pub fn snapshot_taken(&mut self, failed: bool, now: SystemTime) {
        self.snapshot_failed = Some(failed);
        self.active_due = Some(now + ACTIVATION_DELAY);
    }

    /// Bring this lifecycle up to whatever the clock has already made due: the move out of
    /// `Pending`, which was owed at `active_due` whether or not anybody called.
    pub fn materialize(&mut self, now: SystemTime) {
        if self.active_due.is_some_and(|due| now >= due) {
            self.settled = true;
        }
    }

    /// Whether the snapshot of this version FAILED, as the state below reports it.
    #[must_use]
    pub fn failed(&self) -> bool {
        self.settled && self.snapshot_failed == Some(true)
    }

    /// The `State` this version reports.
    ///
    /// Read it only after [`Self::materialize`], so the state reported is the one the clock has
    /// already made due.
    #[must_use]
    pub fn state(&self) -> &'static str {
        if !self.settled {
            return STATE_PENDING;
        }
        if self.snapshot_failed == Some(true) {
            return STATE_FAILED;
        }
        STATE_ACTIVE
    }

    /// The `StateReason` and `StateReasonCode` it reports beside that state: the failure of the
    /// function's own initialization for a version whose snapshot failed, and nothing at all
    /// for one that is `Pending` or settled and usable.
    #[must_use]
    pub fn state_reason(&self) -> Option<(&'static str, &'static str)> {
        self.failed().then_some((
            STATE_REASON_FUNCTION_INITIALIZATION,
            STATE_REASON_CODE_FUNCTION_ERROR,
        ))
    }
}
