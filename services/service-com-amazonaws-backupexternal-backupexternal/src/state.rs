// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-backupexternal-backupexternal service.
//!
//! One resource is persisted here: the APPLIANCE a `CreateAppliance` call mints.
//! `GetAppliance`, `ListAppliances`, `UpdateAppliance` and `DeleteAppliance` all answer out
//! of these records ([`Appliance::get_output`] and [`Appliance::list_member`]), so a create,
//! a read, a listing, an update and a delete cannot disagree about an ARN, a name, a
//! status, a network configuration, a tag or a timestamp.
//!
//! Every instant a transition falls due at is recorded on the record and compared against
//! the emulator's own clock ([`::service_common::clock`]), never the process clock, so an
//! emulator whose clock stands still owes nothing and nothing here ever sleeps.

use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime};

use ::service_common::page_tokens::{scope_digest, PageTokenKey};

use crate::ops::types::{
    ApplianceListMember, ApplianceNetworkConfigurationForCreate,
    ApplianceNetworkConfigurationForGetAppliance, ApplianceNetworkConfigurationForUpdate,
    GetApplianceOutput,
};

/// The ARN namespace (and SigV4 signing name) of this service, as the model's
/// `arnNamespace` / `sigv4Name` gives it.
pub const ARN_NAMESPACE: &str = "backup-external";

/// The resource type an appliance's ARN names:
/// `arn:aws:backup-external:<region>:<account>:appliance:<id>`, per `ApplianceArn`'s
/// modelled pattern `^arn:aws[a-z0-9-]{0,30}:backup-external:[a-z0-9-]{1,30}:[0-9]{12}:appliance:[a-zA-Z0-9-]{36}$`.
pub const APPLIANCE_RESOURCE_TYPE: &str = "appliance";

/// The region a request is served in when it carries no SigV4 credential scope to name one.
pub const DEFAULT_REGION: &str = "us-east-1";

/// The values `ApplianceManagementStatus` carries that this slice reaches
/// (`smithy_query(query="shape",shape="ApplianceManagementStatus")`: `PENDING | AVAILABLE |
/// DELETING | DELETED | UPDATING | DELETE_FAILED | DISCONNECTED | SUSPENDED`).
pub const STATUS_PENDING: &str = "PENDING";
/// See [`STATUS_PENDING`].
pub const STATUS_AVAILABLE: &str = "AVAILABLE";
/// See [`STATUS_PENDING`].
pub const STATUS_DELETING: &str = "DELETING";
/// See [`STATUS_PENDING`].
pub const STATUS_DELETED: &str = "DELETED";
/// See [`STATUS_PENDING`].
pub const STATUS_DISCONNECTED: &str = "DISCONNECTED";
/// See [`STATUS_PENDING`].
pub const STATUS_DELETE_FAILED: &str = "DELETE_FAILED";

/// The management statuses an appliance may be FORCE deleted from, as
/// `DeleteApplianceInput$Force` documents the rule: "You can force deletion only when the
/// appliance management status is `DISCONNECTED` or `DELETE_FAILED`."
pub const FORCE_DELETABLE_STATUSES: &[&str] = &[STATUS_DISCONNECTED, STATUS_DELETE_FAILED];

/// The values `ApplianceOperationMode` carries (`PENDING | RUNNING | PAUSED`).
///
/// `PENDING` is the mode an appliance is brought up in, and the one
/// `ApplianceOperationModeForUpdate` leaves out because, as its own documentation says, it
/// "is reached only while an appliance is being brought up, and cannot be requested".
pub const MODE_PENDING: &str = "PENDING";
/// See [`MODE_PENDING`].
pub const MODE_RUNNING: &str = "RUNNING";

/// The values `ApplianceHealthStatus` carries that this slice reaches
/// (`UNKNOWN | HEALTHY | WARNING | CRITICAL`).
pub const HEALTH_UNKNOWN: &str = "UNKNOWN";
/// See [`HEALTH_UNKNOWN`].
pub const HEALTH_HEALTHY: &str = "HEALTHY";

/// How long after the call that starts it a management-status transition falls due: the
/// appliance being brought up (`PENDING` -> `AVAILABLE`), an update being applied
/// (`UPDATING` -> `AVAILABLE`) and a deletion being confirmed (`DELETING` -> `DELETED`).
///
/// A span this emulator chooses — nothing AWS publishes says how long any of them takes —
/// and it is never zero, so a caller that reads an appliance straight after the call that
/// started a transition still observes the transient status. The instant the transition
/// falls due is recorded on the record; nothing waits for it.
pub const TRANSITION_SPAN: Duration = Duration::from_secs(3);

/// How long the `ActivationToken` a create mints stays usable
/// (`ActivationTokenExpiresAt`: "The date and time that the activation token expires").
///
/// The model publishes no lifetime for it, so this span is the emulator's own.
pub const ACTIVATION_TOKEN_VALIDITY: Duration = Duration::from_secs(30 * 60);

/// How many appliances this emulator holds at once that are not `DELETED`.
///
/// `CreateAppliance` models `ServiceQuotaExceededException` ("The request would exceed a
/// service quota", HTTP 402) and the model publishes no number for it, so this ceiling is
/// the emulator's own: a create past it is refused with that error and nothing is stored.
/// Only appliances that are not `DELETED` count, because a deleted appliance holds no
/// capacity. It is measured over the WHOLE store rather than over one Region, so the number
/// of Regions a caller signs for cannot multiply what this emulator holds.
pub const MAX_LIVE_APPLIANCES: usize = 10;

/// How many appliance records this store keeps at all.
///
/// A deleted appliance stays readable (`GetApplianceOutput$DeletedAt`,
/// `ApplianceListMember$DeletedAt`), so without a ceiling a long-lived emulator would grow
/// one record per create forever. The OLDEST deleted records are released once the store
/// would otherwise hold more than this ([`ComAmazonawsBackupexternalBackupexternalState::insert`]),
/// which keeps the store — and the walk a listing takes over it — bounded by a constant.
pub const MAX_STORED_APPLIANCES: usize = 100;

/// The widest page `ListAppliances` hands back, as `MaxResults`' modelled range publishes
/// it (`@range(min: 1, max: 100)`), and the page size of a listing that names none.
pub const MAX_LISTED_APPLIANCES_PER_PAGE: usize = 100;

/// How many random bytes an `ActivationToken` carries before it is rendered as text.
const ACTIVATION_TOKEN_BYTES: usize = 32;

/// What separates the two fields a pagination cursor carries — the sequence it names a
/// position in, and the appliance ARN it resumes after. A byte no scope digest and no ARN
/// holds, so the split is unambiguous.
const CURSOR_SEPARATOR: char = '\u{1f}';

/// What a handler answers when the shared store cannot be reached at all: the model's own
/// wording for `InternalServerException`.
pub const STORE_UNAVAILABLE: &str = "The request failed because of an internal server error.";

/// Per-service state for com-amazonaws-backupexternal-backupexternal. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsBackupexternalBackupexternalState {
    /// Every appliance this emulator holds, keyed by its own `ApplianceArn` — the store
    /// `GetAppliance` reads, `ListAppliances` pages over and `UpdateAppliance` /
    /// `DeleteAppliance` mutate.
    pub appliances: BTreeMap<String, Appliance>,
    /// The appliance ARNs in CREATION order, which is the order a listing reports them in
    /// and the order a `NextToken` resumes a page of.
    pub order: Vec<String>,
    /// `ClientToken` -> appliance ARN, so a repeat of an `@idempotent` `CreateAppliance`
    /// under one `@idempotencyToken` answers with the appliance the first call minted
    /// rather than minting a second one. Scoped by region, like the appliance itself.
    pub create_tokens: BTreeMap<String, String>,
    /// The secret THIS store's pagination tokens are authenticated under, so a `NextToken`
    /// this service never issued names no page.
    pub page_token_key: PageTokenKey,
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsBackupexternalBackupexternalState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsBackupexternalBackupexternalState>)
}

/// A stored instant as the wire timestamp a `Timestamp` member of this model carries.
///
/// Seconds and sub-second nanos separately, so the instant the store holds survives the
/// conversion exactly rather than through a float.
#[must_use]
pub fn timestamp(at: SystemTime) -> ::aws_smithy_types::DateTime {
    let since_epoch = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    ::aws_smithy_types::DateTime::from_secs_and_nanos(
        i64::try_from(since_epoch.as_secs()).unwrap_or(i64::MAX),
        since_epoch.subsec_nanos(),
    )
}

/// The region of the request being served: the third field of its SigV4 credential scope,
/// falling back to [`DEFAULT_REGION`] for a request that carries none.
#[must_use]
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .map(|scope| scope.region)
        .unwrap_or_else(|| DEFAULT_REGION.to_string())
}

/// The ARN of the appliance `id` in `region`:
/// `arn:aws:backup-external:<region>:<account>:appliance:<id>`.
#[must_use]
pub fn appliance_arn(region: &str, id: &str) -> String {
    ::engine::emulator_arn(
        ARN_NAMESPACE,
        region,
        &format!("{APPLIANCE_RESOURCE_TYPE}:{id}"),
    )
}

/// Whether `arn` names an appliance of THIS region.
///
/// An appliance belongs to the Region its create was signed for — the Region its own ARN
/// names — so a request signed for another Region resolves it no more than a request naming
/// an ARN that was never minted: this service is regional, and the account's appliances in
/// one Region are not its appliances in another.
#[must_use]
pub fn arn_is_in_region(arn: &str, region: &str) -> bool {
    ::service_common::arn::parse(arn).is_some_and(|parsed| parsed.region == region)
}

/// Mint `width` bytes of unpredictable material from the system's random generator, or
/// `None` when it cannot be read.
///
/// The generator is the maintained cryptography library's (`ring::rand::SystemRandom`), the
/// same one this workspace draws a page-token secret from; nothing about randomness is
/// written here.
#[must_use]
fn random_bytes(width: usize) -> Option<Vec<u8>> {
    let mut bytes = vec![0_u8; width];
    ::ring::rand::SecureRandom::fill(&::ring::rand::SystemRandom::new(), &mut bytes).ok()?;
    Some(bytes)
}

/// Mint the 36-character identifier an appliance's ARN carries: a version-4 UUID over 16
/// bytes from the system's random generator, which is inside the `[a-zA-Z0-9-]{36}` the
/// modelled `ApplianceArn` pattern admits.
///
/// The UUID text comes from the workspace's one renderer of that layout
/// ([`::service_common::uuid_from_random_bytes`]), which writes the version and variant
/// bits, so neither the bit masks nor the group boundaries are spelled out here. `None`
/// when the system's generator cannot be read — a handler answers that with a modelled
/// server error rather than with a predictable identifier.
#[must_use]
pub fn mint_appliance_id() -> Option<String> {
    let bytes = <[u8; 16]>::try_from(random_bytes(16)?.as_slice()).ok()?;
    Some(::service_common::uuid_from_random_bytes(bytes))
}

/// Mint an `ActivationToken`: [`ACTIVATION_TOKEN_BYTES`] bytes from the system's random
/// generator, rendered as lowercase hexadecimal by the maintained `hex` crate.
///
/// The token is what activates an appliance, so it is drawn from the system's randomness
/// rather than derived from the request: nothing about it may be guessable from the
/// appliance's name, ARN or creation time. `None` when the generator cannot be read.
#[must_use]
pub fn mint_activation_token() -> Option<String> {
    Some(::hex::encode(random_bytes(ACTIVATION_TOKEN_BYTES)?))
}

/// How many appliances one `ListAppliances` page holds: the `MaxResults` the request named,
/// or [`MAX_LISTED_APPLIANCES_PER_PAGE`] when it named none.
///
/// `MaxResults`' modelled `@range(1..100)` already refuses a value outside the range before
/// any handler runs, so the clamp is what keeps the page size a bound on the work one
/// request can ask for whatever reaches here.
#[must_use]
pub fn page_size(max_results: Option<i32>) -> usize {
    let ceiling = i32::try_from(MAX_LISTED_APPLIANCES_PER_PAGE).unwrap_or(i32::MAX);
    usize::try_from(max_results.unwrap_or(ceiling).clamp(1, ceiling))
        .unwrap_or(MAX_LISTED_APPLIANCES_PER_PAGE)
}

/// The network configuration of an appliance, as stored.
///
/// One record holds what every form of the modelled shape carries: the two members
/// `ApplianceNetworkConfigurationForCreate` makes `@required` plus the four an update may
/// change, so a create, a read and an update all speak about one stored configuration.
#[derive(Debug, Clone, Default)]
pub struct ApplianceNetworkConfig {
    /// `SubnetGateway`, `@required` on create and on the read.
    pub subnet_gateway: String,
    /// `SubnetMask`, `@required` on create and on the read.
    pub subnet_mask: String,
    /// `DnsServers`, `@required` on create and optional on the read.
    pub dns_servers: Vec<String>,
    /// `NtpServers`, `@required` on create and optional on the read.
    pub ntp_servers: Vec<String>,
    /// `DomainName`, optional everywhere.
    pub domain_name: Option<String>,
    /// `SearchDomains`, optional everywhere.
    pub search_domains: Option<Vec<String>>,
}

impl ApplianceNetworkConfig {
    /// The configuration a `CreateAppliance` request asked for.
    #[must_use]
    pub fn from_create(requested: ApplianceNetworkConfigurationForCreate) -> Self {
        Self {
            subnet_gateway: requested.subnet_gateway,
            subnet_mask: requested.subnet_mask,
            dns_servers: requested.dns_servers,
            ntp_servers: requested.ntp_servers,
            domain_name: requested.domain_name,
            search_domains: requested.search_domains,
        }
    }

    /// Apply an `UpdateAppliance` request's network configuration: ONLY the members it
    /// carries change, because an absent member asks for no change
    /// (`ApplianceNetworkConfigurationForUpdate` makes all four optional).
    pub fn apply_update(&mut self, requested: ApplianceNetworkConfigurationForUpdate) {
        if let Some(domain_name) = requested.domain_name {
            self.domain_name = Some(domain_name);
        }
        if let Some(search_domains) = requested.search_domains {
            self.search_domains = Some(search_domains);
        }
        if let Some(dns_servers) = requested.dns_servers {
            self.dns_servers = dns_servers;
        }
        if let Some(ntp_servers) = requested.ntp_servers {
            self.ntp_servers = ntp_servers;
        }
    }

    /// This configuration as `GetAppliance` reports it.
    #[must_use]
    pub fn get_output(&self) -> ApplianceNetworkConfigurationForGetAppliance {
        ApplianceNetworkConfigurationForGetAppliance {
            domain_name: self.domain_name.clone(),
            search_domains: self.search_domains.clone(),
            dns_servers: Some(self.dns_servers.clone()),
            ntp_servers: Some(self.ntp_servers.clone()),
            subnet_gateway: self.subnet_gateway.clone(),
            subnet_mask: self.subnet_mask.clone(),
        }
    }
}

/// A management-status transition the clock owes an appliance.
#[derive(Debug, Clone)]
pub struct PendingTransition {
    /// The management status the appliance reaches when this falls due.
    pub status: String,
    /// When it falls due, on the emulator's own clock.
    pub due: Instant,
    /// The same instant as a wall-clock time, so a timestamp the transition SETS
    /// (`DeletedAt`) is the instant it fell due rather than the instant some later call
    /// happened to materialise it.
    pub due_at: SystemTime,
}

impl PendingTransition {
    /// `status`, due [`TRANSITION_SPAN`] after a call made at `now` / `now_at`.
    ///
    /// The one place the span is applied, so every transition this service starts is owed
    /// after the same span.
    #[must_use]
    pub fn due_after_span(status: &str, now: Instant, now_at: SystemTime) -> Self {
        Self {
            status: status.to_string(),
            due: now.checked_add(TRANSITION_SPAN).unwrap_or(now),
            due_at: now_at.checked_add(TRANSITION_SPAN).unwrap_or(now_at),
        }
    }
}

/// The token an appliance is activated with, and when it stops being usable.
///
/// Held as its own record so the secret has one home and one rendering: `ActivationToken`
/// is a `SensitiveString` in the model, and `GetActivationCredentials` is the operation
/// that reports it.
#[derive(Clone)]
pub struct ActivationCredentials {
    /// `ActivationToken`, as the create minted it ([`mint_activation_token`]).
    pub token: String,
    /// `ActivationTokenExpiresAt`: [`ACTIVATION_TOKEN_VALIDITY`] after it was minted.
    pub expires_at: SystemTime,
}

/// Prints when the token expires but NOT the token, so a formatted or logged value — of
/// this record, of the appliance holding it, or of the whole store — carries no secret
/// material.
impl ::std::fmt::Debug for ActivationCredentials {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("ActivationCredentials")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// One appliance, as stored.
#[derive(Debug, Clone)]
pub struct Appliance {
    /// The ARN this service minted for the appliance; every answer about it carries this.
    pub arn: String,
    /// `ApplianceName`, as the create set it and an update may change it.
    pub name: String,
    /// `EnvironmentType` (`EC2 | VMWARE`), set at create and never changed: no operation
    /// of this model takes one.
    pub environment_type: String,
    /// `ApplianceIamRoleArn`.
    pub iam_role_arn: String,
    /// `NodeFaultTolerance`.
    pub node_fault_tolerance: i32,
    /// `NetworkConfiguration`, in the one stored form every operation speaks about.
    pub network_configuration: ApplianceNetworkConfig,
    /// `ApplianceManagementStatus`.
    pub management_status: String,
    /// `ApplianceOperationMode`.
    pub operation_mode: String,
    /// The management-status transition the clock owes, if any.
    pub pending: Option<PendingTransition>,
    /// `CreatedAt`.
    pub created_at: SystemTime,
    /// `DeletedAt`: set when the deletion of the appliance completes, and absent before.
    pub deleted_at: Option<SystemTime>,
    /// The activation credentials the create minted, held because `GetActivationCredentials`
    /// reports THIS token (it is `@readonly`, so it reads rather than mints).
    pub activation: ActivationCredentials,
    /// `Tags`, keyed by tag key — a key identifies at most one tag, so the map is the
    /// store rather than a list.
    pub tags: BTreeMap<String, String>,
}

impl Appliance {
    /// An appliance created now, from what a `CreateAppliance` request asked for.
    ///
    /// Stored `PENDING` in both management status and operation mode, with the clock owing
    /// it `AVAILABLE` a span later: creating an appliance is asynchronous, and `PENDING` is
    /// the operation mode an appliance "is being brought up" in
    /// (`ApplianceOperationModeForUpdate`'s own documentation).
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        arn: String,
        name: String,
        environment_type: String,
        iam_role_arn: String,
        node_fault_tolerance: i32,
        network_configuration: ApplianceNetworkConfig,
        activation_token: String,
        tags: BTreeMap<String, String>,
        now: Instant,
        now_at: SystemTime,
    ) -> Self {
        Self {
            arn,
            name,
            environment_type,
            iam_role_arn,
            node_fault_tolerance,
            network_configuration,
            management_status: STATUS_PENDING.to_string(),
            operation_mode: MODE_PENDING.to_string(),
            pending: Some(PendingTransition::due_after_span(
                STATUS_AVAILABLE,
                now,
                now_at,
            )),
            created_at: now_at,
            deleted_at: None,
            activation: ActivationCredentials {
                token: activation_token,
                expires_at: now_at
                    .checked_add(ACTIVATION_TOKEN_VALIDITY)
                    .unwrap_or(now_at),
            },
            tags,
        }
    }

    /// Materialise the management-status transition the clock already owes this appliance
    /// by `now`, if any.
    ///
    /// A write every reader makes before it reports: the transition was owed at its due
    /// instant whether or not anybody called, so what a read reports does not depend on
    /// when it was read.
    pub fn settle(&mut self, now: Instant) {
        let Some(pending) = self.pending.as_ref().filter(|owed| now >= owed.due) else {
            return;
        };
        let reached = pending.status.clone();
        let reached_at = pending.due_at;
        self.pending = None;
        self.management_status = reached;
        match self.management_status.as_str() {
            // The appliance has been brought up: it leaves the operation mode it was
            // brought up in, and its health is reported from now on.
            STATUS_AVAILABLE => {
                if self.operation_mode == MODE_PENDING {
                    self.operation_mode = MODE_RUNNING.to_string();
                }
            }
            // The deletion completed at the instant it fell due.
            STATUS_DELETED => self.deleted_at = Some(reached_at),
            _ => {}
        }
    }

    /// Whether this appliance has been deleted, which is the one terminal status of its
    /// lifecycle.
    #[must_use]
    pub fn is_deleted(&self) -> bool {
        self.management_status == STATUS_DELETED
    }

    /// Whether a deletion of this appliance has been asked for — it is on its way out or
    /// already gone — so a mutation of it conflicts with the state it stands in.
    #[must_use]
    pub fn is_leaving(&self) -> bool {
        self.management_status == STATUS_DELETING || self.is_deleted()
    }

    /// Whether this appliance may be deleted with `Force`, as
    /// [`FORCE_DELETABLE_STATUSES`] states the rule the model publishes.
    #[must_use]
    pub fn may_be_force_deleted(&self) -> bool {
        FORCE_DELETABLE_STATUSES.contains(&self.management_status.as_str())
    }

    /// Start the deletion of this appliance: it enters `DELETING`, and the clock owes it
    /// `DELETED` a span later — which is the wait for the appliance to confirm the
    /// deletion that `DeleteApplianceInput$Force` is the way around.
    pub fn begin_deletion(&mut self, now: Instant, now_at: SystemTime) {
        self.management_status = STATUS_DELETING.to_string();
        self.pending = Some(PendingTransition::due_after_span(
            STATUS_DELETED,
            now,
            now_at,
        ));
    }

    /// Delete this appliance "without waiting for the appliance to confirm the deletion",
    /// which is what `Force` asks for: it is `DELETED` as of this call, with nothing owed.
    pub fn delete_without_waiting(&mut self, now_at: SystemTime) {
        self.management_status = STATUS_DELETED.to_string();
        self.pending = None;
        self.deleted_at = Some(now_at);
    }

    /// `HealthStatus`: the health an appliance reports.
    ///
    /// An appliance that has not been brought up yet, or that is on its way out, has
    /// reported nothing, which is what `UNKNOWN` says; one that is up reports `HEALTHY`.
    /// Derived from the appliance's own lifecycle rather than stored, so every read of one
    /// appliance agrees about it.
    #[must_use]
    pub fn health_status(&self) -> &'static str {
        if self.management_status == STATUS_AVAILABLE {
            HEALTH_HEALTHY
        } else {
            HEALTH_UNKNOWN
        }
    }

    /// The stored tags as the modelled `AwsTagMap` travels on the wire.
    #[must_use]
    pub fn tag_map(&self) -> Option<std::collections::HashMap<String, String>> {
        Some(
            self.tags
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        )
    }

    /// This record as `GetAppliance`'s answer.
    #[must_use]
    pub fn get_output(&self) -> GetApplianceOutput {
        GetApplianceOutput {
            appliance_arn: self.arn.clone(),
            appliance_name: self.name.clone(),
            environment_type: self.environment_type.clone(),
            appliance_iam_role_arn: self.iam_role_arn.clone(),
            node_fault_tolerance: self.node_fault_tolerance,
            network_configuration: self.network_configuration.get_output(),
            appliance_management_status: self.management_status.clone(),
            appliance_operation_mode: self.operation_mode.clone(),
            health_status: Some(self.health_status().to_string()),
            // Nothing notifies about an appliance in this slice: notifications are raised
            // by the nodes and resource providers an appliance holds, whose operations are
            // not implemented yet, so there are none to report rather than an empty list.
            notifications: None,
            created_at: timestamp(self.created_at),
            deleted_at: self.deleted_at.map(timestamp),
            // Patching is the agent's business (`GetAgentUpgradeSettings`,
            // `PutAgentUpgradeSettings`), which this slice does not serve, so no appliance
            // has been patched.
            patched_at: None,
            // The software version is what a running appliance's agent reports, and no
            // agent has reported one.
            software_version: None,
            tags: self.tag_map(),
        }
    }

    /// This record as one entry of a `ListAppliances` page.
    #[must_use]
    pub fn list_member(&self) -> ApplianceListMember {
        ApplianceListMember {
            appliance_arn: self.arn.clone(),
            appliance_name: self.name.clone(),
            environment_type: self.environment_type.clone(),
            appliance_management_status: self.management_status.clone(),
            appliance_operation_mode: self.operation_mode.clone(),
            health_status: Some(self.health_status().to_string()),
            notifications: None,
            created_at: timestamp(self.created_at),
            deleted_at: self.deleted_at.map(timestamp),
            patched_at: None,
        }
    }
}

/// The store key a `ClientToken` is held under: the token and the Region it was presented
/// in, because an appliance belongs to one Region and so does the token that minted it.
#[must_use]
fn client_token_key(region: &str, client_token: &str) -> String {
    format!("{region}{CURSOR_SEPARATOR}{client_token}")
}

/// The sequence a pagination cursor names a position in: this account's appliances in one
/// Region, as the one digest a cursor carries it by
/// ([`::service_common::page_tokens::scope_digest`]).
#[must_use]
fn list_scope(region: &str) -> String {
    scope_digest(&format!("appliances?region={region}"))
}

impl ComAmazonawsBackupexternalBackupexternalState {
    /// Materialise every management-status transition the clock owes any stored appliance
    /// by `now`.
    ///
    /// Bounded by [`MAX_STORED_APPLIANCES`], so the walk one request takes over the store
    /// is bounded by a constant.
    pub fn settle_all(&mut self, now: Instant) {
        for appliance in self.appliances.values_mut() {
            appliance.settle(now);
        }
    }

    /// The appliance `arn` names in `region`, with every transition the clock owes it
    /// already materialised, or `None` when this emulator holds no such appliance there.
    pub fn appliance_mut(&mut self, region: &str, arn: &str) -> Option<&mut Appliance> {
        if !arn_is_in_region(arn, region) {
            return None;
        }
        self.appliances.get_mut(arn)
    }

    /// The appliance a `ClientToken` presented in `region` has already minted, if any.
    #[must_use]
    pub fn appliance_for_client_token(&self, region: &str, client_token: &str) -> Option<&Appliance> {
        let arn = self.create_tokens.get(&client_token_key(region, client_token))?;
        self.appliances.get(arn)
    }

    /// How many stored appliances hold capacity: every one that is not `DELETED`.
    ///
    /// Counted over the WHOLE store rather than over one Region, for the reason
    /// [`MAX_LIVE_APPLIANCES`] gives: a caller that signs for many Regions must not be able
    /// to multiply what this emulator holds.
    #[must_use]
    pub fn live_appliance_count(&self) -> usize {
        self.appliances
            .values()
            .filter(|appliance| !appliance.is_deleted())
            .count()
    }

    /// Store `appliance` as the newest one, holding `client_token` against it when the
    /// create carried one.
    ///
    /// The OLDEST deleted appliances are released while the store would otherwise hold
    /// more than [`MAX_STORED_APPLIANCES`], and a `ClientToken` naming a released
    /// appliance goes with it: a token that answered with an ARN must never answer with
    /// one no read resolves. An appliance that is still live is never released, so a
    /// caller cannot lose one by creating others.
    pub fn insert(&mut self, appliance: Appliance, region: &str, client_token: Option<String>) {
        let arn = appliance.arn.clone();
        self.order.push(arn.clone());
        self.appliances.insert(arn.clone(), appliance);
        if let Some(token) = client_token {
            self.create_tokens.insert(client_token_key(region, &token), arn);
        }
        while self.order.len() > MAX_STORED_APPLIANCES {
            let Some(releasable) = self
                .order
                .iter()
                .position(|held| self.appliances.get(held).is_some_and(Appliance::is_deleted))
            else {
                break;
            };
            let released = self.order.remove(releasable);
            self.appliances.remove(&released);
            self.create_tokens.retain(|_, held| held != &released);
        }
    }

    /// One page of `region`'s appliances, in creation order, resuming after the appliance a
    /// previous page ended on.
    ///
    /// The second member is the `NextToken` for the page after this one, and is present
    /// only while appliances of the same Region remain — a page that exhausted them ends
    /// the listing.
    #[must_use]
    pub fn page_appliances(
        &self,
        region: &str,
        resume_after: Option<&str>,
        page_size: usize,
    ) -> (Vec<ApplianceListMember>, Option<String>) {
        let mut members = Vec::new();
        let mut next_token = None;
        let mut skipping = resume_after.is_some();
        let mut last_included: Option<&str> = None;
        for arn in &self.order {
            if skipping {
                skipping = Some(arn.as_str()) != resume_after;
                continue;
            }
            let Some(appliance) = self
                .appliances
                .get(arn)
                .filter(|held| arn_is_in_region(&held.arn, region))
            else {
                continue;
            };
            if members.len() >= page_size {
                // At least one more appliance of this Region remains, so hand back a
                // cursor that resumes exactly where this page ended.
                next_token = last_included.map(|cursor| self.page_token_for(region, cursor));
                break;
            }
            members.push(appliance.list_member());
            last_included = Some(arn);
        }
        (members, next_token)
    }

    /// The opaque `NextToken` that resumes a listing of `region` after `cursor`.
    ///
    /// Authenticated under this store's own secret and rendered as lowercase hexadecimal:
    /// the token travels on a query string (`@httpQuery("nextToken")`), where base64's `+`
    /// is another character's encoding, and hexadecimal is inside both `NextToken`'s
    /// modelled `^[!-~]+$` pattern and its 1..5000 length.
    #[must_use]
    fn page_token_for(&self, region: &str, cursor: &str) -> String {
        ::hex::encode(
            self.page_token_key
                .mint(&format!("{}{CURSOR_SEPARATOR}{cursor}", list_scope(region))),
        )
    }

    /// The appliance a `NextToken` resumes after, or `None` for any value THIS listing did
    /// not issue: one that is not hexadecimal, one this store's secret does not
    /// authenticate, one minted for a listing of another Region, and one naming an
    /// appliance the store no longer holds.
    #[must_use]
    pub fn resume_cursor(&self, region: &str, token: &str) -> Option<String> {
        let cursor = self
            .page_token_key
            .cursor_of(&::hex::decode(token).ok()?)?;
        let (scope, arn) = cursor.split_once(CURSOR_SEPARATOR)?;
        (scope == list_scope(region) && self.appliances.contains_key(arn))
            .then(|| arn.to_string())
    }
}
