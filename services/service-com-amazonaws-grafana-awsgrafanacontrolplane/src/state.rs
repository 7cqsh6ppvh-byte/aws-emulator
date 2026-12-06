// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-grafana-awsgrafanacontrolplane service.
//!
//! The workspace is the primary resource of the Amazon Managed Grafana control
//! plane: `CreateWorkspace` mints one, `DescribeWorkspace` / `ListWorkspaces`
//! report it, `UpdateWorkspace` mutates it and `DeleteWorkspace` removes it.
//! The record below is the one copy of a workspace every one of those handlers
//! reads and writes, plus the two projections the model asks for
//! (`WorkspaceDescription` and `WorkspaceSummary`).

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, SystemTime};

use crate::ops::types::{
    AuthenticationDescription, AuthenticationSummary, AwsSsoAuthentication, ConflictException,
    NetworkAccessConfiguration, ResourceNotFoundException, SamlAuthentication, SamlConfiguration,
    ServiceAccountSummary, ServiceAccountTokenSummary, ServiceQuotaExceededException,
    ValidationException, ValidationExceptionField, VpcConfiguration, WorkspaceDescription,
    WorkspaceSummary,
};

/// WHERE a workspace's Grafana console and HTTP API are announced — the address every
/// projection of a workspace reports, and the addressing it is read back by.
pub mod announced_endpoint;
pub use announced_endpoint::{
    announced_authority, workspace_at_announced_path, workspace_endpoint, workspace_endpoint_path,
    ENDPOINT_PLANE_SEGMENT,
};

/// WHO holds a Grafana role in a workspace — the records `UpdatePermissions` writes and
/// `ListPermissions` reports.
pub mod permissions;
pub use permissions::{
    apply_instruction, one_identity_only, page as permission_page, permission_quota_reached,
    PermissionFilter, PermissionHolder, ADD_ACTION, ONE_IDENTITY_MEMBERS, PERMISSION_PAGE_LIMIT,
    PERMISSION_QUOTA, REVOKE_ACTION, SSO_GROUP, SSO_USER,
};

/// The Grafana versions this emulator supports, OLDEST FIRST.
///
/// This is the emulator's single statement of the supported set: the catalogue
/// `ListVersions` publishes ("Lists available versions of Grafana. These are
/// available when calling CreateWorkspace"), the one [`DEFAULT_GRAFANA_VERSION`]
/// reads "latest" off, and the one [`upgrade_targets`] computes an upgrade set
/// from.
///
/// `GrafanaVersionList`'s member is constrained only by its length (1..255) and
/// the model names no value set, so the supported set is the set Amazon Managed
/// Grafana OFFERS: the majors it currently answers `ListVersions` with. A major
/// it has retired (it no longer offers 8.4, which the model's own
/// `UpdateWorkspaceConfigurationRequest$grafanaVersion` doc still uses as its
/// upgrade example) is not in the set, and a workspace may still be pinned to
/// one — `CreateWorkspace` stores the version it is given.
///
/// Oldest first is what makes the slice its own total order, so a `ListVersions`
/// page can be cut at any index and resumed from the version its `nextToken`
/// names.
pub const SUPPORTED_GRAFANA_VERSIONS: &[&str] = &["9.4", "10.4", "12.4", "13.2"];

/// The Grafana version a workspace runs when `CreateWorkspace` names none.
///
/// `CreateWorkspaceRequest$grafanaVersion` documents the default as "the latest
/// version (for example, 10.4)", so it is the newest entry of
/// [`SUPPORTED_GRAFANA_VERSIONS`] rather than a second, independent constant.
pub const DEFAULT_GRAFANA_VERSION: &str =
    SUPPORTED_GRAFANA_VERSIONS[SUPPORTED_GRAFANA_VERSIONS.len() - 1];

/// The workspace configuration stored when `CreateWorkspace` names none.
///
/// `OverridableConfigurationJson` is a JSON document bounded to 2..65536 bytes;
/// an empty object is the document that overrides nothing.
pub const DEFAULT_WORKSPACE_CONFIGURATION: &str = "{}";

/// The labels the host AMAZON MANAGED GRAFANA publishes for a workspace carries after the
/// workspace's own id: `<workspaceId>.grafana-workspace.<region>.amazonaws.com`.
///
/// That host resolves nowhere near this process, so it is NOT what this emulator announces
/// ([`announced_endpoint`] is): it is kept because this emulator also ANSWERS it, for a
/// client whose own resolver points the name here — the second addressing
/// [`crate::service::workspace_api`] serves ([`workspace_id_at_endpoint_host`]).
pub const WORKSPACE_ENDPOINT_LABEL: &str = "grafana-workspace";

/// The DNS suffix an AWS endpoint host ends in, after the region label.
pub const AWS_ENDPOINT_SUFFIX: &str = "amazonaws.com";

/// `IPAddressType$IPv4` ("connections to this workspace can only be made over
/// IPv4"): the type a workspace whose create named none is reported with.
///
/// `CreateWorkspaceRequest$ipAddressType` is optional and a workspace created
/// without it is single-stack, so every read of such a workspace reports this
/// value rather than nothing — the discriminator a client branches on is never
/// absent.
pub const DEFAULT_IP_ADDRESS_TYPE: &str = "IPv4";

/// `LicenseType$ENTERPRISE_FREE_TRIAL` ("Grafana Enterprise Free Trial License"):
/// the one of the two values that enum admits whose licence is a FREE TRIAL, so a
/// workspace holding it is the workspace currently IN the one trial it gets
/// ([`Workspace::holds_free_trial`]).
pub const LICENSE_ENTERPRISE_FREE_TRIAL: &str = "ENTERPRISE_FREE_TRIAL";

/// `LicenseType$ENTERPRISE` ("Grafana Enterprise License"): the FULL Grafana
/// Enterprise licence, the one `AssociateLicense` documents the upgrade with ("To
/// upgrade, you must use ENTERPRISE for the licenseType, and pass in a valid
/// Grafana Labs token for the grafanaToken") — so it is the licence whose
/// association requires a Grafana Labs token.
pub const LICENSE_ENTERPRISE: &str = "ENTERPRISE";

/// How long a workspace that has just been given a free-trial licence stays in
/// that trial.
///
/// Neither the model nor any request member carries a trial length, so the span is
/// this emulator's OWN choice — 30 days — and it is what makes
/// `WorkspaceDescription$freeTrialExpiration` ("when that free trial ends") an
/// instant a caller can read rather than a member nothing ever fills. The instant
/// is stored on the record and materialised by whichever later call reads it
/// ([`Workspace::settle`]) — nothing sleeps — and a trial that has run out stays
/// consumed.
pub const FREE_TRIAL_PERIOD: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// The `AuthenticationProviderTypes` value naming SAML 2.0 authentication, one
/// of the two that enum admits (`AWS_SSO`, `SAML`).
pub const SAML_PROVIDER: &str = "SAML";

/// The `AuthenticationProviderTypes` value naming IAM Identity Center
/// authentication.
pub const AWS_SSO_PROVIDER: &str = "AWS_SSO";

/// `SamlConfigurationStatus$CONFIGURED`: "SAML on an AMG workspace is enabled
/// and has been configured".
pub const SAML_CONFIGURED: &str = "CONFIGURED";

/// `SamlConfigurationStatus$NOT_CONFIGURED`: "SAML on an AMG workspace is
/// enabled but has not been configured".
pub const SAML_NOT_CONFIGURED: &str = "NOT_CONFIGURED";

/// The `resourceType` an error reports for a workspace — the id it pairs with is
/// a `WorkspaceId`.
pub const WORKSPACE_RESOURCE_TYPE: &str = "Workspace";

/// The `resourceType` an error reports for the ACCOUNT this emulator serves — the
/// id it pairs with is an account id, not a resource the account holds.
///
/// It is what a quota measured over the whole account is reported against: the
/// account is the thing that reached such a quota.
pub const ACCOUNT_RESOURCE_TYPE: &str = "Account";

/// `PermissionType$CUSTOMER_MANAGED`: the permission type of a workspace whose IAM
/// roles the caller manages, one of the two values the enum carries
/// (`smithy_query(query="shape",shape="PermissionType")`). It is the only permission
/// type `organizationRoleName` may be used with, whichever call writes the record.
pub const PERMISSION_TYPE_CUSTOMER_MANAGED: &str = "CUSTOMER_MANAGED";

/// `WorkspaceStatus$ACTIVE`: the status a workspace carries once it is up. Its
/// native Grafana HTTP API serves requests only from then on.
pub const WORKSPACE_ACTIVE: &str = "ACTIVE";

/// `WorkspaceStatus$DELETING`: the status a workspace carries from the moment a
/// deletion is accepted until the record is gone.
pub const WORKSPACE_DELETING: &str = "DELETING";

/// `WorkspaceStatus$UPDATING`: the status a workspace carries while an accepted
/// change to it is in flight.
pub const WORKSPACE_UPDATING: &str = "UPDATING";

/// `WorkspaceStatus$CREATING`: the status a workspace carries from the moment its
/// create is accepted until it is up.
pub const WORKSPACE_CREATING: &str = "CREATING";

/// `WorkspaceStatus$UPGRADING` ("Workspace is being upgraded to enterprise"): the
/// status a workspace carries while an accepted Grafana Enterprise licence
/// association is in flight.
pub const WORKSPACE_UPGRADING: &str = "UPGRADING";

/// `WorkspaceStatus$VERSION_UPDATING` ("Workspace version is being updated"):
/// the status a workspace carries while an accepted move to another Grafana
/// version is in flight — the work `UpdateWorkspaceConfiguration`'s
/// `grafanaVersion` member starts.
pub const WORKSPACE_VERSION_UPDATING: &str = "VERSION_UPDATING";

/// The `WorkspaceStatus` values naming work on a workspace that is still IN
/// FLIGHT: the statuses a `202 Accepted` leaves the workspace in, each of which
/// the clock owes a further change out of.
///
/// Source: `WorkspaceStatus`'s own value set
/// (`smithy_query(query="shape",shape="WorkspaceStatus")`, mirrored by
/// [`crate::ops::types::WORKSPACE_STATUS_VALUES`]) — these are its progressive
/// values. Every other value is one the workspace RESTS in: `ACTIVE`, and the
/// `DEGRADED` / `*_FAILED` outcomes a finished attempt leaves behind.
pub const IN_FLIGHT_WORKSPACE_STATUSES: &[&str] = &[
    WORKSPACE_CREATING,
    WORKSPACE_DELETING,
    WORKSPACE_UPDATING,
    WORKSPACE_UPGRADING,
    WORKSPACE_VERSION_UPDATING,
];

/// The `resourceType` a `ResourceNotFoundException` or a `ConflictException`
/// reports for a workspace API key.
pub const API_KEY_RESOURCE_TYPE: &str = "ApiKey";

/// The permission levels a workspace API key can carry.
///
/// `CreateWorkspaceApiKeyRequest$keyRole` is modelled as a plain `String`, but it
/// documents "Valid values: ADMIN|EDITOR|VIEWER" — the same three values this
/// service's own `Role` enum shape declares. A role outside this set is what
/// `CreateWorkspaceApiKey` refuses with the modelled `ValidationException`.
pub const API_KEY_ROLES: [&str; 3] = ["ADMIN", "EDITOR", "VIEWER"];

/// How many API keys one workspace holds before `CreateWorkspaceApiKey` refuses
/// with the modelled `ServiceQuotaExceededException`.
///
/// Like [`WORKSPACE_QUOTA`] this is the emulator's OWN bound on the store rather
/// than a claim about any account's quota: it is what stops the per-workspace key
/// map growing without end. Every record it holds is released by
/// `DeleteWorkspaceApiKey`, by the key's own expiry, or by `DeleteWorkspace`,
/// which drops the workspace record the keys live on.
pub const API_KEY_QUOTA: usize = 100;

/// The `resourceType` an error reports for a service account of a workspace.
pub const SERVICE_ACCOUNT_RESOURCE_TYPE: &str = "ServiceAccount";

/// The `resourceType` an error reports for a token of a service account.
pub const SERVICE_ACCOUNT_TOKEN_RESOURCE_TYPE: &str = "ServiceAccountToken";

/// How many tokens one service account holds before
/// `CreateWorkspaceServiceAccountToken` refuses with the modelled
/// `ServiceQuotaExceededException`.
///
/// Like [`SERVICE_ACCOUNT_QUOTA`], this is the emulator's OWN bound on the store
/// rather than a claim about any account's Service Quotas value: it is what stops
/// the per-account token list growing without end. Every record it bounds is
/// released by `DeleteWorkspaceServiceAccountToken`, or with the service account
/// and the workspace that own it.
pub const SERVICE_ACCOUNT_TOKEN_QUOTA: usize = 100;

/// The largest page `ListWorkspaceServiceAccountTokens` serves, and the page size
/// it uses when the request names no `maxResults`:
/// `ListWorkspaceServiceAccountTokensRequest$maxResults` is modelled
/// `@range(min: 1, max: 100)`.
pub const SERVICE_ACCOUNT_TOKEN_PAGE_LIMIT: i32 = 100;

/// The lowest Grafana major version a workspace must run for it to hold service
/// accounts.
///
/// `CreateWorkspaceServiceAccount` documents the rule: "You can only create
/// service accounts for workspaces that are compatible with Grafana version 9
/// and above."
pub const SERVICE_ACCOUNT_MIN_GRAFANA_MAJOR: u64 = 9;

/// How many service accounts one workspace holds before a create is refused with
/// the modelled `ServiceQuotaExceededException`.
///
/// Like [`WORKSPACE_QUOTA`], this is the emulator's OWN bound on the store rather
/// than a claim about any account's Service Quotas value: it keeps the state from
/// growing without end, and sits far above any workflow an emulator serves. Every
/// record it bounds is released with its workspace, which owns it.
pub const SERVICE_ACCOUNT_QUOTA: usize = 100;

/// The largest page `ListWorkspaces` serves, and the page size it uses when the
/// request names no `maxResults`: `ListWorkspacesRequest$maxResults` is modelled
/// `@range(min: 1, max: 100)`.
pub const WORKSPACE_PAGE_LIMIT: i32 = 100;

/// The largest page `ListVersions` serves, and the page size it uses when the
/// request names no `maxResults`: `ListVersionsRequest$maxResults` is modelled
/// `@range(min: 1, max: 100)`.
pub const VERSION_PAGE_LIMIT: i32 = 100;

/// The largest page `ListWorkspaceServiceAccounts` serves, and the page size it
/// uses when the request names no `maxResults`:
/// `ListWorkspaceServiceAccountsRequest$maxResults` is modelled
/// `@range(min: 1, max: 100)`.
pub const SERVICE_ACCOUNT_PAGE_LIMIT: i32 = 100;

/// How many records ONE page of a listing serves: the request's `maxResults` resolved
/// against the published ceiling of the operation asking.
///
/// Every list operation of this service resolves its page size the same way, so the rule
/// lives here ONCE instead of once per handler:
///
/// * `max_results` absent means the largest page the operation's model allows, so the
///   caller gets `limit` records — each listing passes its own ceiling (for example
///   [`WORKSPACE_PAGE_LIMIT`]), because that bound is a fact about that operation's
///   modelled member;
/// * every one of those members is `@range(min: 1, max: <limit>)`, so the boundary
///   validator refused anything outside `1..=limit` before a handler ran. A value
///   reaching here outside it is a validator bug, which the debug assertion surfaces
///   rather than silently repairing; the clamp states the invariant for a release build,
///   where the page a caller gets is bounded by this service either way.
pub fn page_size(max_results: Option<i32>, limit: i32) -> usize {
    let requested = max_results.unwrap_or(limit);
    debug_assert!(
        (1..=limit).contains(&requested),
        "maxResults {requested} should have been refused at the boundary"
    );
    usize::try_from(requested.clamp(1, limit))
        .expect("a page size clamped into 1..=limit fits in usize")
}

/// The most tags one resource holds.
///
/// `TagMap` is modelled `@length(max: 50)`, so a single request can carry 50 tag
/// pairs; the same bound is what a tagged resource can hold, and `TagResource`
/// refuses a request that would take a workspace past it.
pub const MAX_TAGS_PER_RESOURCE: usize = 50;

/// The shortest `TagKey` the model admits: `@length(min: 1, max: 128)`.
pub const MIN_TAG_KEY_LENGTH: usize = 1;

/// The longest `TagKey` the model admits: `@length(min: 1, max: 128)`.
pub const MAX_TAG_KEY_LENGTH: usize = 128;

/// The largest `TagValue` the model admits: `@length(min: 0, max: 256)`, so an
/// empty value is a value and there is no lower bound to check.
pub const MAX_TAG_VALUE_LENGTH: usize = 256;

/// The resource-type segment of an Amazon Managed Grafana workspace ARN:
/// `arn:aws:grafana:<region>:<account>:/workspaces/<workspace-id>`.
pub const WORKSPACE_ARN_RESOURCE_TYPE: &str = "workspaces";

/// This service's `arnNamespace` (`smithy_query(query="service_info")`): the
/// service segment of every ARN it publishes, and the prefix of every IAM action
/// it is authorized against.
pub const GRAFANA_ARN_NAMESPACE: &str = "grafana";

/// The `serviceCode` a quota refusal of this service reports — its
/// `arnNamespace` / `sigv4Name` (`smithy_query(query="service_info")`), which is
/// the code this service's quotas are published under.
pub const GRAFANA_SERVICE_CODE: &str = GRAFANA_ARN_NAMESPACE;

/// The region a request that names none is served in — the region a generated
/// emulator defaults to. See [`request_region`].
pub const DEFAULT_REGION: &str = "us-east-1";

/// How many workspaces the store holds before `CreateWorkspace` refuses with the
/// modelled `ServiceQuotaExceededException`.
///
/// Amazon Managed Grafana publishes an adjustable quota on workspaces per account
/// per Region, and this emulator models neither Service Quotas nor an account's
/// adjustments — so this is the emulator's OWN bound on the store rather than a
/// claim about any account's limit. It is set far above any workflow an emulator
/// serves, and it is what stops the state growing without end: every record it
/// holds is released by `DeleteWorkspace`, which also forgets that workspace's
/// client tokens, so the token map can never outgrow this bound either.
pub const WORKSPACE_QUOTA: usize = 1_000;

/// How long a workspace stays in the status the call that started the work
/// returned (`CREATING` after a create, `UPDATING` after an update) before the
/// clock owes it `ACTIVE`.
///
/// Amazon Managed Grafana takes minutes; the emulator chooses a span, and it is
/// deliberately NOT zero so a caller acting straight after the call still
/// observes the transient status. The instant is stored on the record and
/// materialised by whichever later call reads it — nothing sleeps.
pub const LIFECYCLE_TRANSITION: Duration = Duration::from_millis(500);

/// One Grafana API key of a workspace, as this emulator persists it.
///
/// The key TOKEN is not here: it is a secret handed to the caller once, by
/// `CreateWorkspaceApiKey`, and no operation reports it again — so nothing in the
/// store holds it. What is held is its [`token_digest`](ApiKey::token_digest),
/// which is what lets the workspace's own Grafana HTTP API recognise the token a
/// client presents without the store ever holding the secret itself.
#[derive(Debug, Clone)]
pub struct ApiKey {
    /// `ApiKeyName`, unique within the workspace ("Keynames must be unique to
    /// the workspace").
    pub name: String,
    /// One of [`API_KEY_ROLES`].
    pub role: String,
    pub created: SystemTime,
    /// `created` plus the request's `secondsToLive` ("the time in seconds until
    /// the key expires"). Past this instant the key is no longer a key of the
    /// workspace.
    pub expires: SystemTime,
    /// [`bearer_token_digest`] of the token `CreateWorkspaceApiKey` handed the
    /// caller: a one-way digest, so the record identifies the key a bearer
    /// presents without being able to reproduce it.
    pub token_digest: String,
}

/// A change the clock owes a workspace: the instant it falls due, and what it
/// does to the workspace from then on.
#[derive(Debug, Clone)]
pub struct PendingTransition {
    pub due: SystemTime,
    pub owed: OwedChange,
}

/// What the clock owes a workspace at [`PendingTransition::due`].
///
/// Both are started by a call the service ACCEPTED (HTTP 202, "accepted, not
/// finished") and materialised by whichever later call reads the record —
/// nothing sleeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwedChange {
    /// The workspace carries this `WorkspaceStatus` from the due instant on: the
    /// `ACTIVE` a create or an update is owed.
    Status(String),
    /// The workspace is gone from the store from the due instant on: the removal
    /// an accepted `DeleteWorkspace` is owed, which is what makes `DELETING` a
    /// state a caller can observe at all.
    Removal,
}

/// One Amazon Managed Grafana workspace, as this emulator persists it.
#[derive(Debug, Clone)]
pub struct Workspace {
    /// `^g-[0-9a-f]{10}$`, minted by [`ComAmazonawsGrafanaAwsgrafanacontrolplaneState::mint_workspace_id`].
    pub id: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub account_access_type: String,
    pub permission_type: String,
    pub authentication_providers: Vec<String>,
    /// One of `WorkspaceStatus`'s values.
    pub status: String,
    /// The status change the clock owes this workspace, if any.
    pub pending: Option<PendingTransition>,
    pub grafana_version: String,
    pub data_sources: Vec<String>,
    pub notification_destinations: Vec<String>,
    pub organizational_units: Vec<String>,
    pub organization_role_name: Option<String>,
    pub stack_set_name: Option<String>,
    pub workspace_role_arn: Option<String>,
    pub vpc_configuration: Option<VpcConfiguration>,
    pub network_access_control: Option<NetworkAccessConfiguration>,
    /// One of `IPAddressType`'s values, always one: a workspace whose create
    /// named none is [`DEFAULT_IP_ADDRESS_TYPE`], so no read reports the
    /// discriminator as absent.
    pub ip_address_type: String,
    pub kms_key_id: Option<String>,
    /// The `OverridableConfigurationJson` document the workspace was created or
    /// updated with.
    pub configuration: String,
    /// The SAML configuration stored for this workspace, if one has been
    /// stored. `UpdateWorkspaceAuthentication` is the only operation that
    /// carries a `samlConfiguration`, so this is unset until it is called —
    /// which is what makes a SAML workspace's `samlConfigurationStatus`
    /// `NOT_CONFIGURED` until then.
    pub saml_configuration: Option<SamlConfiguration>,
    /// The `LicenseType` of the Grafana Enterprise licence this workspace holds, if
    /// it holds one: set by `AssociateLicense` and removed by
    /// `DisassociateLicense` ([`Workspace::remove_license`]).
    pub license_type: Option<String>,
    /// Whether the one Grafana Enterprise free trial this workspace gets has been
    /// used up: it is spent once the trial can no longer run — the clock reached the
    /// instant it ended ([`Workspace::settle`]), or the workspace gave it up by
    /// having it removed or replaced — and it is never handed back after that.
    ///
    /// This is the persisted fact `WorkspaceDescription$freeTrialConsumed` reports
    /// and the one `AssociateLicense` gates a further trial on, so a workspace that
    /// is still IN its trial answers both of them `false`.
    pub free_trial_consumed: bool,
    /// The Grafana Labs token `AssociateLicense` tied this workspace to a Grafana
    /// Labs account with, when the licence it holds carries one: what
    /// `WorkspaceDescription$grafanaToken` and `WorkspaceSummary$grafanaToken`
    /// report ("The token that ties this workspace to a Grafana Labs account"). It
    /// belongs to the licence, so it is written with it
    /// ([`Workspace::associate_license`]) and goes with it
    /// ([`Workspace::remove_license`]).
    pub grafana_token: Option<String>,
    /// When the free trial this workspace is CURRENTLY in ends, if it is in one:
    /// `WorkspaceDescription$freeTrialExpiration`. Past that instant the trial is
    /// over and the workspace holds no licence, which [`Workspace::settle`]
    /// materialises.
    pub free_trial_expiration: Option<SystemTime>,
    /// This workspace's Grafana API keys, keyed by their name: what
    /// `CreateWorkspaceApiKey` mints and `DeleteWorkspaceApiKey` removes. They
    /// live on the workspace record, so deleting the workspace forgets them too.
    pub api_keys: BTreeMap<String, ApiKey>,
    pub tags: BTreeMap<String, String>,
    /// The Grafana role each IAM Identity Center user and group holds in this
    /// workspace: what `UpdatePermissions` writes and `ListPermissions`
    /// reports, keyed by the identity that holds it (see
    /// [`permissions`]). They live on the workspace record because they
    /// belong to it: `DeleteWorkspace` dropping the workspace releases them
    /// with it.
    pub permissions: BTreeMap<PermissionHolder, String>,
    /// Every service account of this workspace, in the order
    /// `CreateWorkspaceServiceAccount` minted them — the stable total order
    /// `ListWorkspaceServiceAccounts` pages through. They live on the workspace
    /// record because they belong to it: `DeleteWorkspace` dropping the
    /// workspace releases them with it.
    pub service_accounts: Vec<ServiceAccount>,
    /// The counter this workspace's service-account ids are minted from.
    pub service_account_id_seq: u64,
    pub created: SystemTime,
    pub modified: SystemTime,
}

impl Workspace {
    /// Materialise everything the clock owes this workspace by `now`: the status
    /// change that has fallen due, and the expiry of any API key whose
    /// `secondsToLive` has run out.
    ///
    /// Only those move: `modified` reports the last call that changed the
    /// workspace, and the asynchronous work this settles was started by a call
    /// that already bumped it.
    pub fn settle(&mut self, now: SystemTime) {
        let due = self
            .pending
            .as_ref()
            .filter(|pending| now >= pending.due)
            .and_then(|pending| match &pending.owed {
                OwedChange::Status(status) => Some(status.clone()),
                // A removal is not this record's to carry out: the workspace is
                // released by the store, which owns the map it lives in (see
                // [`ComAmazonawsGrafanaAwsgrafanacontrolplaneState::release_deleted`]).
                OwedChange::Removal => None,
            });
        if let Some(status) = due {
            self.status = status;
            self.pending = None;
        }
        // An expired key is gone whether or not anybody called: the instant its
        // `secondsToLive` ran out is when it stopped being a key of this
        // workspace.
        self.api_keys.retain(|_, key| now < key.expires);
        // A free trial is over at the instant it ends, whether or not anybody
        // called: from then on the workspace holds no licence, and the trial it
        // has now fully used stays consumed. This is the one way a trial is used
        // up by being USED: the span ran out.
        if self
            .free_trial_expiration
            .is_some_and(|expiration| now >= expiration)
        {
            self.free_trial_consumed = true;
            self.license_type = None;
            self.grafana_token = None;
            self.free_trial_expiration = None;
        }
    }

    /// Whether this workspace is CURRENTLY in its Grafana Enterprise free trial,
    /// which is what holding a free-trial licence is: the state
    /// `WorkspaceDescription$freeTrialExpiration` ("If this workspace is currently
    /// in the free trial period for Grafana Enterprise, this value specifies when
    /// that free trial ends") is reported for.
    ///
    /// A trial being used is not a trial used UP, so this is not what
    /// `WorkspaceDescription$freeTrialConsumed` ("whether this workspace has already
    /// fully used its free trial") reports — that is the persisted
    /// [`Workspace::free_trial_consumed`], which only
    /// [`Workspace::spend_free_trial`] and the clock set.
    pub fn holds_free_trial(&self) -> bool {
        self.license_type.as_deref() == Some(LICENSE_ENTERPRISE_FREE_TRIAL)
    }

    /// Record that the free trial this workspace was in is used up, because it is
    /// giving that trial up here.
    ///
    /// A workspace gets ONE free trial and does not get it back by handing it in:
    /// the trial a removal takes off the workspace, or a further licence writes over,
    /// is spent from that call on, even though its span had not run out. A workspace
    /// that was in no trial has none to spend, so nothing is recorded for it.
    fn spend_free_trial(&mut self) {
        self.free_trial_consumed |= self.holds_free_trial();
    }

    /// Put the Grafana Enterprise licence `license_type` on this workspace, tied to
    /// the Grafana Labs account the token `grafana_token` names, answering whether
    /// the stored record CHANGED.
    ///
    /// A workspace holds at most one licence, so associating one replaces whatever it
    /// held: the licence, the token that ties it to a Grafana Labs account and — for a
    /// free trial — the instant that trial ends ([`FREE_TRIAL_PERIOD`]) are one
    /// record, written whole. Associating exactly what the workspace already holds
    /// changes nothing, so a repeated association neither restarts the upgrade the
    /// first one began nor gives a free trial a second span; and a free trial the
    /// workspace was in stays consumed once something replaces it.
    ///
    /// A workspace gets ONE free trial, so the trial's end instant belongs to the
    /// trial that STARTED, not to each call that names it: naming the free trial a
    /// workspace is already in writes the licence record again but leaves that
    /// instant exactly where the call that began the trial put it, whatever token
    /// the repeat carries, and the trial still running is not yet a trial the
    /// workspace has fully used.
    pub fn associate_license(
        &mut self,
        license_type: &str,
        grafana_token: Option<String>,
        now: SystemTime,
    ) -> bool {
        if self.license_type.as_deref() == Some(license_type)
            && self.grafana_token == grafana_token
        {
            return false;
        }
        // Whether this call names the free trial the workspace is ALREADY in: then the
        // trial the earlier call started simply carries on under the licence record
        // this call writes, rather than a second trial beginning here.
        let continues_free_trial = license_type == LICENSE_ENTERPRISE_FREE_TRIAL
            && self.license_type.as_deref() == Some(LICENSE_ENTERPRISE_FREE_TRIAL);
        // A free trial this workspace was IN is given up by what replaces it, no
        // less than by a removal ([`Workspace::spend_free_trial`]): the consumption
        // is recorded before the new licence is written over it. A trial that carries
        // on is not a trial anything replaced, so it is not recorded as used up while
        // it still has a span left to run.
        if !continues_free_trial {
            self.spend_free_trial();
        }
        self.license_type = Some(license_type.to_string());
        self.grafana_token = grafana_token;
        // Only a free trial ENDS on its own: a licence held through a Grafana Labs
        // account is "valid until the license is removed"
        // (`WorkspaceDescription$licenseExpiration`). A trial that carries on keeps
        // the instant it was already due to end; one that STARTS here ends a trial
        // period from this call.
        self.free_trial_expiration = if license_type != LICENSE_ENTERPRISE_FREE_TRIAL {
            None
        } else if continues_free_trial {
            // The licence and its end instant are written, removed and ended
            // together, so a workspace holding a free trial always carries the
            // instant that trial ends: the fallback is what a record without one
            // would get, never a span this call takes off a trial already running.
            self.free_trial_expiration.or(Some(now + FREE_TRIAL_PERIOD))
        } else {
            Some(now + FREE_TRIAL_PERIOD)
        };
        true
    }

    /// Remove the Grafana Enterprise licence of type `license_type` from this
    /// workspace, answering whether it held one of that type for this call to remove.
    ///
    /// A workspace holds at most one licence, so the type the request NAMES is removed
    /// only when it is the one stored; for any other type the record keeps every member
    /// it had, there being no licence of that type on it to remove. Everything that
    /// licence carried goes with it — the Grafana Labs token it was tied to, and the
    /// trial span a free trial was running — while a removed free trial is given up
    /// rather than handed back ([`Workspace::spend_free_trial`]).
    pub fn remove_license(&mut self, license_type: &str) -> bool {
        if self.license_type.as_deref() != Some(license_type) {
            return false;
        }
        self.spend_free_trial();
        self.license_type = None;
        self.grafana_token = None;
        self.free_trial_expiration = None;
        true
    }

    /// Whether this workspace's deletion has already been accepted and the
    /// removal the clock owes it has not fallen due yet — the span the workspace
    /// reports `DELETING` for.
    ///
    /// `DeleteWorkspace` is `@idempotent`, so this is what tells a repeated
    /// delete of a workspace already being deleted from the first one: the
    /// repeat reports the same record and leaves the removal due at the instant
    /// the first delete set.
    pub fn deletion_in_flight(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.owed == OwedChange::Removal)
    }

    /// Whether SOME change this service already accepted for this workspace is
    /// still in flight: the workspace reports one of
    /// [`IN_FLIGHT_WORKSPACE_STATUSES`], out of which the clock still owes it a
    /// further change.
    ///
    /// This is the whole in-flight set, so a create, an update, a version move, a
    /// licence upgrade and a deletion are all in flight by it — the one reading
    /// [`workspace_in_flight`] refuses a conflicting change on, and the one a call
    /// that writes to the workspace WITHOUT taking its place in the lifecycle
    /// consults before writing a status and a transition of its own.
    pub fn lifecycle_in_flight(&self) -> bool {
        IN_FLIGHT_WORKSPACE_STATUSES.contains(&self.status.as_str())
    }

    /// Whether the removal an accepted deletion owes this workspace has fallen
    /// due by `now`, so the record is gone from that instant on.
    fn removal_due(&self, now: SystemTime) -> bool {
        self.deletion_in_flight()
            && self
                .pending
                .as_ref()
                .is_some_and(|pending| now >= pending.due)
    }

    /// Whether this workspace may hold service accounts at all.
    ///
    /// `CreateWorkspaceServiceAccount` documents that only workspaces
    /// "compatible with Grafana version 9 and above" can have them, so the major
    /// component of the version decides it. The comparison goes through
    /// [`version_order`], the one place this crate reads a Grafana version as
    /// numbers: a component that is not a number contributes 0, so a version
    /// this emulator cannot classify is below the floor rather than clearing it.
    pub fn supports_service_accounts(&self) -> bool {
        version_order(&self.grafana_version)
            .first()
            .is_some_and(|major| *major >= SERVICE_ACCOUNT_MIN_GRAFANA_MAJOR)
    }

    /// This workspace's service account named `name`, if it holds one.
    ///
    /// `CreateWorkspaceServiceAccountRequest$name` documents that "the name must
    /// be unique within the workspace", so this is what a create consults
    /// before minting another.
    pub fn service_account_named(&self, name: &str) -> Option<&ServiceAccount> {
        self.service_accounts
            .iter()
            .find(|account| account.name == name)
    }

    /// This workspace's service account `id` names, if it holds one.
    ///
    /// The token operations take a `serviceAccountId` naming "the service
    /// account for which to create a token" / whose tokens to report, so this is
    /// what they resolve before reading or writing that account's tokens.
    pub fn service_account(&self, id: &str) -> Option<&ServiceAccount> {
        self.service_accounts.iter().find(|account| account.id == id)
    }

    /// This workspace's service account `id` names, for a caller about to change
    /// it. See [`Workspace::service_account`].
    pub fn service_account_mut(&mut self, id: &str) -> Option<&mut ServiceAccount> {
        self.service_accounts
            .iter_mut()
            .find(|account| account.id == id)
    }

    /// Release the service account `id` names, handing back the record that was
    /// removed, or `None` when this workspace holds no such account.
    ///
    /// Every token of the account goes with it, because the tokens live on the
    /// account record: `DeleteWorkspaceServiceAccount` documents that it "will
    /// delete any tokens created for the service account, as well", and the
    /// workspace's own Grafana HTTP API recognises a presented key only by a
    /// digest a stored token carries, so a released account's keys authorize
    /// nothing.
    pub fn remove_service_account(&mut self, id: &str) -> Option<ServiceAccount> {
        let at = self
            .service_accounts
            .iter()
            .position(|account| account.id == id)?;
        Some(self.service_accounts.remove(at))
    }

    /// Mint an id no service account of this workspace holds.
    ///
    /// Grafana identifies a service account by a positive integer, rendered as a
    /// string on the wire (`ServiceAccountSummary$id` is a plain `String`), so
    /// the id is the decimal counter value. The loop skips an id already taken,
    /// which is what makes the wrap safe.
    pub fn mint_service_account_id(&mut self) -> String {
        loop {
            self.service_account_id_seq = self.service_account_id_seq.wrapping_add(1);
            let id = self.service_account_id_seq.to_string();
            if !self.service_accounts.iter().any(|account| account.id == id) {
                return id;
            }
        }
    }

    /// True when `provider` is one of this workspace's stored authentication
    /// providers.
    fn authenticates_with(&self, provider: &str) -> bool {
        self.authentication_providers.iter().any(|p| p == provider)
    }

    /// `SamlConfigurationStatus` for this workspace: "whether the workspace's
    /// SAML configuration is complete", which it is exactly once a SAML
    /// configuration has been stored for it.
    fn saml_configuration_status(&self) -> String {
        if self.saml_configuration.is_some() {
            SAML_CONFIGURED.to_string()
        } else {
            SAML_NOT_CONFIGURED.to_string()
        }
    }

    /// `AuthenticationSummary` for this workspace.
    ///
    /// `samlConfigurationStatus` reports whether the workspace's SAML
    /// configuration is complete, so it is reported only for a workspace that
    /// authenticates with SAML at all.
    fn authentication(&self) -> AuthenticationSummary {
        AuthenticationSummary {
            providers: self.authentication_providers.clone(),
            saml_configuration_status: self
                .authenticates_with(SAML_PROVIDER)
                .then(|| self.saml_configuration_status()),
        }
    }

    /// The `AuthenticationDescription` `DescribeWorkspaceAuthentication` and
    /// `UpdateWorkspaceAuthentication` return.
    ///
    /// `providers` is the stored provider list; `saml` describes "how this
    /// workspace works with SAML" and `awsSso` "how this workspace works with
    /// IAM Identity Center", so each is reported exactly when the workspace
    /// authenticates with that provider.
    pub fn to_authentication_description(&self) -> AuthenticationDescription {
        AuthenticationDescription {
            providers: self.authentication_providers.clone(),
            saml: self
                .authenticates_with(SAML_PROVIDER)
                .then(|| SamlAuthentication {
                    status: self.saml_configuration_status(),
                    configuration: self.saml_configuration.clone(),
                }),
            aws_sso: self
                .authenticates_with(AWS_SSO_PROVIDER)
                .then_some(AwsSsoAuthentication {
                    // `ssoClientId` is "the ID of the IAM Identity Center-managed
                    // application that is created by Amazon Managed Grafana".
                    // That application is minted in IAM Identity Center, which
                    // this emulator does not model, so the optional member is
                    // omitted rather than invented.
                    sso_client_id: None,
                }),
        }
    }

    /// Whether `digest` is the [`bearer_token_digest`] of a LIVE bearer credential of this
    /// workspace: one of its API keys, or a token of one of its enabled service accounts —
    /// the two credentials the control plane mints for calling the workspace's Grafana HTTP
    /// API.
    ///
    /// The reading that says which workspace a request to the announced endpoint addresses
    /// ([`ComAmazonawsGrafanaAwsgrafanacontrolplaneState::workspace_holding_bearer_token`]),
    /// and it changes nothing: authorizing with the credential is
    /// [`Workspace::authorize_bearer_digest`].
    ///
    /// Every expiry is read HERE rather than trusted to have been pruned: an API key past
    /// its `secondsToLive` is dropped from the record by [`Workspace::settle`] as well, and
    /// a service-account token is KEPT past its expiry — `ServiceAccountTokenSummary$expiresAt`
    /// is what a report says about it — so the one thing both readings depend on is the
    /// instant, not on which caller settled the record first.
    ///
    /// The workspace's own STATUS is not read here: whether a workspace's Grafana server is
    /// serving at all is the caller's question, answered once for every addressing by
    /// `crate::service::workspace_api::serve` (which answers a non-`ACTIVE` workspace 503),
    /// and a credential of such a workspace still names it — that is what makes the 503
    /// observable instead of a refusal that says nothing.
    pub fn holds_live_bearer_digest(&self, digest: &str, now: SystemTime) -> bool {
        self.api_keys
            .values()
            .any(|key| now < key.expires && same_token_digest(&key.token_digest, digest))
            || self.service_accounts.iter().any(|account| {
                !account.disabled
                    && account.tokens.iter().any(|token| {
                        now < token.expires && same_token_digest(&token.token_digest, digest)
                    })
            })
    }

    /// Authorize the bearer credential `digest` against this workspace: whether it is a
    /// live credential of it ([`Workspace::holds_live_bearer_digest`]), and — for a
    /// service-account token — the USE of it.
    ///
    /// A service-account token that authorizes has its `lastUsedAt` set to `now`:
    /// `ServiceAccountTokenSummary$lastUsedAt` is "[t]he last time the token was used to
    /// authorize a Grafana HTTP API", and this is that use.
    ///
    /// Both expiries are read against `now` here, exactly as in the reading above, so
    /// neither decision depends on the record having been settled first.
    pub fn authorize_bearer_digest(&mut self, digest: &str, now: SystemTime) -> bool {
        if self
            .api_keys
            .values()
            .any(|key| now < key.expires && same_token_digest(&key.token_digest, digest))
        {
            return true;
        }
        for account in &mut self.service_accounts {
            if account.disabled {
                continue;
            }
            for token in &mut account.tokens {
                if now < token.expires && same_token_digest(&token.token_digest, digest) {
                    token.last_used = Some(now);
                    return true;
                }
            }
        }
        false
    }

    /// This workspace's tags, as the `TagMap` every operation that reports them
    /// serialises: `WorkspaceDescription$tags`, `WorkspaceSummary$tags` and
    /// `ListTagsForResourceResponse$tags` are all this one map.
    pub fn tag_map(&self) -> HashMap<String, String> {
        self.tags
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    }

    /// The `WorkspaceDescription` the create / describe / update / delete
    /// operations return, announced on an emulator reached at `authority`.
    ///
    /// The endpoint is composed per read rather than stored, because what it has to name is
    /// an address the client READING it can dial ([`announced_endpoint`]).
    pub fn to_description(&self, authority: &str) -> WorkspaceDescription {
        WorkspaceDescription {
            account_access_type: Some(self.account_access_type.clone()),
            created: ::aws_smithy_types::DateTime::from(self.created),
            data_sources: self.data_sources.clone(),
            description: self.description.clone(),
            endpoint: workspace_endpoint(authority),
            grafana_version: self.grafana_version.clone(),
            id: self.id.clone(),
            modified: ::aws_smithy_types::DateTime::from(self.modified),
            name: self.name.clone(),
            organization_role_name: self.organization_role_name.clone(),
            notification_destinations: Some(self.notification_destinations.clone()),
            organizational_units: Some(self.organizational_units.clone()),
            permission_type: Some(self.permission_type.clone()),
            stack_set_name: self.stack_set_name.clone(),
            status: self.status.clone(),
            workspace_role_arn: self.workspace_role_arn.clone(),
            license_type: self.license_type.clone(),
            // "Whether this workspace has already fully used its free trial": the
            // persisted fact that the one trial this workspace gets can no longer
            // run, which is also what a further trial is gated on. A workspace still
            // IN its trial has not fully used it, and reports the instant that trial
            // ends instead.
            free_trial_consumed: Some(self.free_trial_consumed),
            // `licenseExpiration` is when a licence "purchased through Amazon Web
            // Services Marketplace ... ends and will need to be renewed", and this
            // emulator models no Marketplace purchase: a licence associated through
            // `AssociateLicense` ties the workspace to a Grafana Labs account, which
            // "does not have an expiration. It is valid until the license is
            // removed."
            license_expiration: None,
            // Reported for a workspace that is currently IN a free trial, which is
            // what holding a free-trial licence is ([`Workspace::holds_free_trial`]).
            free_trial_expiration: self
                .free_trial_expiration
                .map(::aws_smithy_types::DateTime::from),
            authentication: self.authentication(),
            tags: Some(self.tag_map()),
            vpc_configuration: self.vpc_configuration.clone(),
            network_access_control: self.network_access_control.clone(),
            // The Grafana Labs token the associated licence ties this workspace to.
            grafana_token: self.grafana_token.clone(),
            ip_address_type: Some(self.ip_address_type.clone()),
            kms_key_id: self.kms_key_id.clone(),
            // Only reported "if the workspace is in the DEGRADED status".
            degraded_workspace_reason: None,
        }
    }

    /// The `WorkspaceSummary` projection `ListWorkspaces` returns, announced on an emulator
    /// reached at `authority` (see [`Workspace::to_description`]).
    pub fn to_summary(&self, authority: &str) -> WorkspaceSummary {
        WorkspaceSummary {
            created: ::aws_smithy_types::DateTime::from(self.created),
            description: self.description.clone(),
            endpoint: workspace_endpoint(authority),
            grafana_version: self.grafana_version.clone(),
            id: self.id.clone(),
            modified: ::aws_smithy_types::DateTime::from(self.modified),
            name: self.name.clone(),
            notification_destinations: Some(self.notification_destinations.clone()),
            status: self.status.clone(),
            authentication: self.authentication(),
            tags: Some(self.tag_map()),
            license_type: self.license_type.clone(),
            grafana_token: self.grafana_token.clone(),
        }
    }
}

/// One Grafana service account of a workspace, as this emulator persists it.
///
/// A service account is the identity `CreateWorkspaceServiceAccountToken` mints
/// tokens for; `ListWorkspaceServiceAccounts` reports it as a
/// [`ServiceAccountSummary`].
#[derive(Debug, Clone)]
pub struct ServiceAccount {
    /// The id minted by [`Workspace::mint_service_account_id`].
    pub id: String,
    /// The name the create named, unique within the workspace.
    pub name: String,
    /// One of `Role`'s values: `ADMIN`, `EDITOR` or `VIEWER`.
    pub grafana_role: String,
    /// Service accounts "can be disabled and enabled in the Amazon Managed
    /// Grafana console", which this emulator does not model, so an account is
    /// enabled from the moment it is created.
    pub disabled: bool,
    /// Every token of this service account, in the order
    /// `CreateWorkspaceServiceAccountToken` minted them — the stable total order
    /// `ListWorkspaceServiceAccountTokens` pages through. They live on the
    /// account record because they belong to it: deleting the account, or the
    /// workspace that holds it, releases them with it.
    pub tokens: Vec<ServiceAccountToken>,
    /// The counter this account's token ids are minted from.
    pub token_id_seq: u64,
    pub created: SystemTime,
}

impl ServiceAccount {
    /// This account's token `id` names, if it holds one.
    pub fn token(&self, id: &str) -> Option<&ServiceAccountToken> {
        self.tokens.iter().find(|token| token.id == id)
    }

    /// Release the token `id` names, handing back the record that was removed,
    /// or `None` when this account holds no such token.
    ///
    /// Removing the record is what "disable[s] the key associated with the
    /// token": the workspace's own Grafana HTTP API recognises a presented key
    /// only by a digest held on a stored token, so a released token authorizes
    /// nothing.
    pub fn remove_token(&mut self, id: &str) -> Option<ServiceAccountToken> {
        let at = self.tokens.iter().position(|token| token.id == id)?;
        Some(self.tokens.remove(at))
    }

    /// Mint an id no token of this service account holds.
    ///
    /// Grafana identifies a service account token by a positive integer,
    /// rendered as a string on the wire (`ServiceAccountTokenSummary$id` is a
    /// plain `String`), so the id is the decimal counter value — the same form
    /// [`Workspace::mint_service_account_id`] mints and [`decimal_id_order`]
    /// orders. The loop skips an id already taken, which is what makes the wrap
    /// safe.
    pub fn mint_token_id(&mut self) -> String {
        loop {
            self.token_id_seq = self.token_id_seq.wrapping_add(1);
            let id = self.token_id_seq.to_string();
            if !self.tokens.iter().any(|token| token.id == id) {
                return id;
            }
        }
    }
    /// The `ServiceAccountSummary` projection `ListWorkspaceServiceAccounts`
    /// returns.
    ///
    /// `isDisabled` is modelled as a `String` ("Returns true if the service
    /// account is disabled"), so the boolean is rendered as `true` / `false`.
    pub fn to_summary(&self) -> ServiceAccountSummary {
        ServiceAccountSummary {
            id: self.id.clone(),
            name: self.name.clone(),
            is_disabled: self.disabled.to_string(),
            grafana_role: self.grafana_role.clone(),
        }
    }
}

/// One token of a service account, as this emulator persists it.
///
/// The token KEY itself is not here: it is a secret handed to the caller once, by
/// `CreateWorkspaceServiceAccountToken` ("Do not lose this key, as it will not be
/// retrievable again"), and no operation reports it again. What is held is its
/// [`bearer_token_digest`], because the workspace's own Grafana HTTP API has to
/// recognise the bearer key a client presents among the tokens that workspace
/// minted, without the store ever holding the key itself.
///
/// An expired token stays on the record: `ServiceAccountTokenSummary$expiresAt`
/// is what a report says about it ("When the service account token will expire"),
/// so expiry stops the key authenticating rather than removing the token, which
/// is what `DeleteWorkspaceServiceAccountToken` does.
#[derive(Debug, Clone)]
pub struct ServiceAccountToken {
    /// The id minted by [`ServiceAccount::mint_token_id`].
    pub id: String,
    /// The name the create named.
    pub name: String,
    pub created: SystemTime,
    /// `created` plus the request's `secondsToLive` ("Sets how long the token
    /// will be valid, in seconds"). Past this instant the key no longer
    /// authenticates to the workspace's Grafana HTTP API.
    pub expires: SystemTime,
    /// "The last time the token was used to authorize a Grafana HTTP API" —
    /// unset until something authorizes with it, which only the workspace's own
    /// data plane can do.
    pub last_used: Option<SystemTime>,
    /// [`bearer_token_digest`] of the key `CreateWorkspaceServiceAccountToken`
    /// handed the caller, for the same reason as [`ApiKey::token_digest`]: the
    /// workspace's Grafana HTTP API recognises the key a bearer presents, and the
    /// store never holds the key itself.
    pub token_digest: String,
}

impl ServiceAccountToken {
    /// The `ServiceAccountTokenSummary` projection
    /// `ListWorkspaceServiceAccountTokens` returns.
    pub fn to_summary(&self) -> ServiceAccountTokenSummary {
        ServiceAccountTokenSummary {
            id: self.id.clone(),
            name: self.name.clone(),
            created_at: ::aws_smithy_types::DateTime::from(self.created),
            expires_at: ::aws_smithy_types::DateTime::from(self.expires),
            last_used_at: self.last_used.map(::aws_smithy_types::DateTime::from),
        }
    }
}

/// Per-service state for com-amazonaws-grafana-awsgrafanacontrolplane. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsGrafanaAwsgrafanacontrolplaneState {
    /// Every workspace, keyed by its id. A `BTreeMap` is what gives
    /// `ListWorkspaces` the stable total order its pagination token indexes
    /// into — ids sort in the order they were minted.
    pub workspaces: BTreeMap<String, Workspace>,
    /// A `CreateWorkspace` `clientToken` to the workspace that token created,
    /// so a repeated create answers with the first workspace instead of a
    /// second one.
    pub idempotency_tokens: HashMap<String, String>,
    /// The counter workspace ids are minted from.
    pub workspace_id_seq: u64,
}

impl ComAmazonawsGrafanaAwsgrafanacontrolplaneState {
    /// Mint an unused workspace id matching `WorkspaceId`'s `^g-[0-9a-f]{10}$`.
    ///
    /// Ten hex digits hold 40 bits, so the counter is masked to that width; the
    /// loop skips an id already taken, which is what makes the wrap safe.
    pub fn mint_workspace_id(&mut self) -> String {
        loop {
            self.workspace_id_seq = self.workspace_id_seq.wrapping_add(1);
            let id = format!("g-{:010x}", self.workspace_id_seq & 0xff_ffff_ffff);
            if !self.workspaces.contains_key(&id) {
                return id;
            }
        }
    }

    /// The workspace `id` names, with any status change the clock owes it
    /// already materialised.
    pub fn settled_mut(&mut self, id: &str, now: SystemTime) -> Option<&mut Workspace> {
        self.release_deleted(now);
        let workspace = self.workspaces.get_mut(id)?;
        workspace.settle(now);
        Some(workspace)
    }

    /// Materialise every status change the clock owes, for a caller that is
    /// about to report on all of them.
    pub fn settle_all(&mut self, now: SystemTime) {
        self.release_deleted(now);
        for workspace in self.workspaces.values_mut() {
            workspace.settle(now);
        }
    }

    /// The workspace holding the live bearer credential `token`, or `None` when no
    /// workspace of this store holds it.
    ///
    /// This is what says WHICH workspace a Grafana HTTP API request to the announced
    /// endpoint addresses ([`announced_endpoint`]): that endpoint is the one address this
    /// process answers on, so the workspace cannot travel in its host, and the credential
    /// the request presents — minted by `CreateWorkspaceApiKey` or
    /// `CreateWorkspaceServiceAccountToken` for ONE workspace — is what names it.
    ///
    /// Everything the clock owes is materialised first ([`Self::settle_all`]), so a
    /// credential of a workspace that has been released, and a key past its
    /// `secondsToLive`, names no workspace even if no control-plane call has run since.
    /// The store is otherwise unchanged: the USE of the credential is
    /// [`Workspace::authorize_bearer_digest`].
    pub fn workspace_holding_bearer_token(
        &mut self,
        token: &str,
        now: SystemTime,
    ) -> Option<String> {
        self.settle_all(now);
        let digest = bearer_token_digest(token);
        self.workspaces
            .values()
            .find(|workspace| workspace.holds_live_bearer_digest(&digest, now))
            .map(|workspace| workspace.id.clone())
    }

    /// Release every workspace whose accepted deletion has fallen due by `now`,
    /// with the client tokens that named it.
    ///
    /// The removal is owed by the CLOCK: the instant it falls due is when the
    /// workspace stopped existing, whether or not anybody called — so every read
    /// of the store materialises it first, and from then on the id names nothing
    /// (`ResourceNotFoundException`). Forgetting the tokens with the record is
    /// what makes a replayed `CreateWorkspace` mint a new workspace rather than
    /// report one that is gone.
    pub fn release_deleted(&mut self, now: SystemTime) {
        let released: Vec<String> = self
            .workspaces
            .values()
            .filter(|workspace| workspace.removal_due(now))
            .map(|workspace| workspace.id.clone())
            .collect();
        for id in released {
            self.workspaces.remove(&id);
            self.idempotency_tokens.retain(|_, held| held != &id);
        }
    }
}

/// The workspace id the endpoint host `host` names, or `None` when `host` is not a
/// workspace endpoint host of this service at all.
///
/// The host Amazon Managed Grafana itself publishes for a workspace,
/// `<workspaceId>.grafana-workspace.<region>.amazonaws.com`, read back: the first label must
/// be a `WorkspaceId`, the next must be [`WORKSPACE_ENDPOINT_LABEL`], and the host must end
/// in [`AWS_ENDPOINT_SUFFIX`] with a region label between them. Any `:port` a client
/// carried in its `Host` header is cut off first, and the comparison is
/// case-insensitive because a DNS name is.
///
/// That host is NOT what this emulator ANNOUNCES ([`announced_endpoint`] is): nothing here
/// answers for a name in a zone Amazon Web Services publishes its own endpoints in, so a
/// client handed one would leave this emulator entirely. It is read because this emulator
/// still ANSWERS it, for a client whose own resolver points the name at this process.
pub fn workspace_id_at_endpoint_host(host: &str) -> Option<String> {
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = host.split(':').next().unwrap_or(host);
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    let mut labels = host.split('.');
    let id = labels.next()?;
    if !is_workspace_id(id) || labels.next()? != WORKSPACE_ENDPOINT_LABEL {
        return None;
    }
    let region = labels.next()?;
    let suffix: Vec<&str> = labels.collect();
    (!region.is_empty() && suffix.join(".") == AWS_ENDPOINT_SUFFIX).then(|| id.to_string())
}

/// True when `value` satisfies `WorkspaceId`'s `^g-[0-9a-f]{10}$`.
///
/// The boundary validator already refuses a modelled `WorkspaceId` member, so
/// this is for a value the model does not constrain — a `nextToken`, which this
/// service's pagination carries a workspace id in.
pub fn is_workspace_id(value: &str) -> bool {
    let Some(hex) = value.strip_prefix("g-") else {
        return false;
    };
    hex.len() == 10 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The total order of a decimal id: the counter value
/// [`Workspace::mint_service_account_id`] and [`ServiceAccount::mint_token_id`]
/// render.
///
/// `ServiceAccountSummary$id` and `ServiceAccountTokenSummary$id` are plain
/// strings holding a decimal number, so the ids must be ordered as NUMBERS —
/// byte order puts "10" before "2", which would resume a page before the record
/// its token named. `None` for a value that is not such an id, which is what lets
/// a paginated read refuse a `nextToken` this service never issued instead of
/// silently serving the first page again.
pub fn decimal_id_order(id: &str) -> Option<u64> {
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    id.parse().ok()
}

/// The position a listing of decimal-id records resumes at, or the modelled refusal
/// of a `nextToken` of some other form.
///
/// Every paginated read of such records resumes at a value it put in the token it
/// handed out — a decimal id — so the resolution is the same for all of them and
/// lives here ONCE instead of once per handler: `None` resumes nothing (the first
/// page), an id orders the resume by [`decimal_id_order`], and anything else is a
/// member value the read cannot honour, which [`not_a_pagination_token`] reports as
/// the modelled `ValidationException` naming the operation asked.
pub fn decimal_id_resume(
    operation: &str,
    next_token: Option<&str>,
) -> Result<Option<u64>, ValidationException> {
    match next_token {
        None => Ok(None),
        Some(token) => decimal_id_order(token)
            .map(Some)
            .ok_or_else(|| not_a_pagination_token(operation, token)),
    }
}

/// A record a listing of this service pages over by its decimal id, and the projection
/// that listing reports it as.
///
/// This is what [`decimal_id_page`] needs of a record, and all that differs between the
/// listings sharing that rule: the collection walked and the summary pushed.
pub trait DecimalIdRecord {
    /// The projection one page of the listing carries.
    type Summary;

    /// This record's id — the decimal counter value a `nextToken` names it by.
    fn page_id(&self) -> &str;

    /// This record as the listing reports it.
    fn to_page_summary(&self) -> Self::Summary;
}

impl DecimalIdRecord for ServiceAccount {
    type Summary = ServiceAccountSummary;

    fn page_id(&self) -> &str {
        &self.id
    }

    fn to_page_summary(&self) -> Self::Summary {
        self.to_summary()
    }
}

impl DecimalIdRecord for ServiceAccountToken {
    type Summary = ServiceAccountTokenSummary;

    fn page_id(&self) -> &str {
        &self.id
    }

    fn to_page_summary(&self) -> Self::Summary {
        self.to_summary()
    }
}

/// One page of `records`, and the token that resumes after it.
///
/// The records are held in the order they were minted, and their ids order by
/// [`decimal_id_order`], so `resume_at` is the position the page starts at: the first
/// record at or after it, which is what still serves a page when the record the token
/// named was deleted meanwhile. The page is cut at `page_size`, and the token is `Some`
/// only when a record is left after it — the id of the first unserved record — so the
/// last page of a listing carries none.
///
/// Every listing of this service that pages over decimal-id records computes its page
/// this one way, so the rule lives here ONCE instead of once per handler, beside the
/// [`decimal_id_resume`] half that resolved the token and the [`page_size`] half that
/// resolved the cut.
pub fn decimal_id_page<Record: DecimalIdRecord>(
    records: &[Record],
    resume_at: Option<u64>,
    page_size: usize,
) -> (Vec<Record::Summary>, Option<String>) {
    let mut page = Vec::with_capacity(page_size.min(records.len()));
    let mut next_token = None;
    for record in records {
        let id = record.page_id();
        let before_token = resume_at
            .is_some_and(|start| decimal_id_order(id).is_some_and(|order| order < start));
        if before_token {
            continue;
        }
        if page.len() == page_size {
            next_token = Some(id.to_string());
            break;
        }
        page.push(record.to_page_summary());
    }
    (page, next_token)
}

/// The sort key of a Grafana version: its dot-separated components as numbers.
///
/// A Grafana version is written `major.minor` (`GrafanaVersion` is otherwise an
/// unconstrained 1..255 string), so the components must be compared as NUMBERS:
/// byte order puts "10.4" before "9.4", which would report a newer version as
/// older. A component that is not a number contributes 0, which keeps the key
/// total over any string a workspace may carry.
pub fn version_order(version: &str) -> Vec<u64> {
    version
        .split('.')
        .map(|component| {
            let digits: String = component.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse().unwrap_or(0)
        })
        .collect()
}

/// True when moving a workspace from `current` to `requested` is a DOWNGRADE.
///
/// `UpdateWorkspaceConfigurationRequest$grafanaVersion` "[c]an only be used to
/// upgrade (for example, from 8.4 to 9.4), not downgrade (for example, from 9.4
/// to 8.4)", so the version a workspace already runs is admitted and only a
/// strictly older one is refused. It reads the SAME [`version_order`] key as
/// [`upgrade_targets`], so the refusal and the catalogue `ListVersions` publishes
/// can never disagree about which way round two versions are.
pub fn is_downgrade(current: &str, requested: &str) -> bool {
    version_order(requested) < version_order(current)
}

/// The versions a workspace running `current` can be upgraded to: the supported
/// versions strictly newer than it, oldest first.
///
/// `UpdateWorkspaceConfigurationRequest$grafanaVersion` is what consumes this
/// set — it "[c]an only be used to upgrade ..., not downgrade" — so the current
/// version and every older one is not an upgrade target.
pub fn upgrade_targets(current: &str) -> Vec<String> {
    let current = version_order(current);
    SUPPORTED_GRAFANA_VERSIONS
        .iter()
        .filter(|candidate| version_order(candidate) > current)
        .map(|candidate| (*candidate).to_string())
        .collect()
}

/// The ordering key a `ListVersions` page resumes at, for a `nextToken` that
/// operation could have issued: `Some` for a version the catalogue holds, `None`
/// for any other value.
///
/// Every set `ListVersions` serves is a subset of [`SUPPORTED_GRAFANA_VERSIONS`]
/// — the whole catalogue, or one workspace's [`upgrade_targets`] — so the only
/// tokens it ever issues are catalogue versions, and a value outside the
/// catalogue is a token it never handed out. Inside the catalogue the key is
/// [`version_order`]'s, the order the catalogue and its pages are laid out in, so
/// a page can resume at the first served version AT OR AFTER the token even when
/// the version the token named is no longer in the set.
pub fn catalog_version_order(token: &str) -> Option<Vec<u64>> {
    SUPPORTED_GRAFANA_VERSIONS
        .contains(&token)
        .then(|| version_order(token))
}

/// The digest a bearer token is recognised by: the SHA-256 of the token, in
/// lowercase hex.
///
/// A token is a secret handed to its caller once, so the store keeps only this
/// one-way digest of it — enough for the workspace's Grafana HTTP API to tell
/// whether the token a client presented is the one a live key was minted with, and
/// not enough to reproduce the token from the record.
pub fn bearer_token_digest(token: &str) -> String {
    use ::sha2::Digest as _;
    let mut hasher = ::sha2::Sha256::new();
    hasher.update(token.as_bytes());
    ::hex::encode(hasher.finalize())
}

/// Whether two [`bearer_token_digest`] values are the same, compared without an
/// early exit so the time taken does not depend on how much of a presented token
/// was right.
pub fn same_token_digest(stored: &str, presented: &str) -> bool {
    let (stored, presented) = (stored.as_bytes(), presented.as_bytes());
    if stored.len() != presented.len() {
        return false;
    }
    let mut difference = 0u8;
    for (left, right) in stored.iter().zip(presented) {
        difference |= left ^ right;
    }
    difference == 0
}

/// True when `value` parses as a JSON document.
///
/// `OverridableConfigurationJson` is `@mediaType("application/json")`, so every
/// member targeting it (`CreateWorkspaceRequest$configuration`,
/// `UpdateWorkspaceConfigurationRequest$configuration`) carries a JSON document
/// and one that does not parse is refused rather than stored.
pub fn is_json_document(value: &str) -> bool {
    ::serde_json::from_str::<::serde_json::Value>(value).is_ok()
}

/// The `ValidationException` payload for a `configuration` that is not a JSON
/// document, shared by every operation that accepts the member so the two cannot
/// refuse the same request in two different ways.
pub fn configuration_not_json() -> ValidationException {
    ValidationException {
        message: "configuration must be a JSON document".to_string(),
        reason: "FIELD_VALIDATION_FAILED".to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: "configuration".to_string(),
            message: "not a JSON document".to_string(),
        }]),
    }
}

/// The `ConflictException` payload for a service-account name a workspace
/// already holds: the existing account is the resource in the way.
pub fn service_account_name_taken(
    workspace_id: &str,
    name: &str,
    existing_id: &str,
) -> crate::ops::types::ConflictException {
    crate::ops::types::ConflictException {
        message: format!(
            "workspace {workspace_id} already holds a service account named {name}"
        ),
        resource_id: existing_id.to_string(),
        resource_type: SERVICE_ACCOUNT_RESOURCE_TYPE.to_string(),
    }
}

/// The modelled `ConflictException` for a workspace whose previous accepted
/// change is still in flight, or `None` when it rests in a status a further
/// change is accepted in.
///
/// `ConflictException` documents "A resource was in an inconsistent state during
/// an update or a deletion", which is exactly what a workspace is between the
/// `202` that started a change and the status the clock owes it
/// ([`IN_FLIGHT_WORKSPACE_STATUSES`]). This is the service's ONE reading of that
/// state, shared by every operation that changes a workspace or a resource living
/// on it and is given the error, so no two of them can refuse the same workspace
/// in two different ways — the accepted DELETION, after which the id names
/// nothing and a change written to the record is one no later caller can read
/// back, is one of the statuses it covers rather than a second reading.
///
/// Reads are unaffected: the record is still there, and still reported, until the
/// removal falls due.
///
/// The message names the status the workspace is in, because that is the part of
/// the answer that tells the caller what it is waiting for; the status is read off
/// the stored record.
pub fn workspace_in_flight(workspace: &Workspace) -> Option<ConflictException> {
    workspace
        .lifecycle_in_flight()
        .then(|| ConflictException {
            message: format!(
                "Workspace operation failed. Workspace is currently in the {} state.",
                workspace.status
            ),
            resource_id: workspace.id.clone(),
            resource_type: WORKSPACE_RESOURCE_TYPE.to_string(),
        })
}

/// The modelled `ServiceQuotaExceededException` for a request that would take a
/// quota of this service past its bound.
///
/// `resourceId` is "The ID of the resource that is associated with the error" and
/// `resourceType` "The type of the resource that is associated with the error":
/// the two members describe ONE resource, so the type has to name the KIND of
/// thing the id identifies. The resource a quota refusal is about is the one that
/// HOLDS the exhausted quota, so this is private and reached through the wrapper
/// naming that kind of holder ([`account_quota_exceeded`],
/// [`workspace_quota_exceeded`], [`service_account_quota_exceeded`]) — each fills
/// BOTH members from the same resource, which is what keeps an id of one kind from
/// being reported under the type of another.
fn quota_exceeded(
    resource_id: String,
    resource_type: &str,
    quota_code: &str,
    message: String,
) -> ServiceQuotaExceededException {
    ServiceQuotaExceededException {
        message,
        resource_id,
        resource_type: resource_type.to_string(),
        service_code: GRAFANA_SERVICE_CODE.to_string(),
        quota_code: quota_code.to_string(),
    }
}

/// The quota refusal for a bound measured over the whole ACCOUNT: the account is
/// the resource that reached it, so the pair reports the account's id under
/// [`ACCOUNT_RESOURCE_TYPE`].
pub fn account_quota_exceeded(quota_code: &str, message: String) -> ServiceQuotaExceededException {
    quota_exceeded(
        ::engine::emulator_account_id().to_string(),
        ACCOUNT_RESOURCE_TYPE,
        quota_code,
        message,
    )
}

/// The quota refusal for a bound measured over ONE WORKSPACE: the workspace is the
/// resource that reached it, so the pair reports its `WorkspaceId` under
/// [`WORKSPACE_RESOURCE_TYPE`].
pub fn workspace_quota_exceeded(
    workspace_id: &str,
    quota_code: &str,
    message: String,
) -> ServiceQuotaExceededException {
    quota_exceeded(
        workspace_id.to_string(),
        WORKSPACE_RESOURCE_TYPE,
        quota_code,
        message,
    )
}

/// The quota refusal for a bound measured over ONE SERVICE ACCOUNT of a workspace:
/// the service account is the resource that reached it, so the pair reports its id
/// under [`SERVICE_ACCOUNT_RESOURCE_TYPE`].
pub fn service_account_quota_exceeded(
    service_account_id: &str,
    quota_code: &str,
    message: String,
) -> ServiceQuotaExceededException {
    quota_exceeded(
        service_account_id.to_string(),
        SERVICE_ACCOUNT_RESOURCE_TYPE,
        quota_code,
        message,
    )
}

/// The ARN of this account's WORKSPACES COLLECTION in `region`:
/// `arn:aws:grafana:<region>:<account>:/workspaces`.
///
/// The resource section of an Amazon Managed Grafana ARN carries a LEADING `/`
/// (the form this service's own `resourceArn` members take, see
/// [`not_a_workspace_arn`]), and the collection is the resource an action that
/// addresses no single workspace is about — a create, which is what mints one,
/// and a listing.
pub fn workspaces_arn(region: &str) -> String {
    ::engine::emulator_arn(
        GRAFANA_ARN_NAMESPACE,
        region,
        &format!("/{WORKSPACE_ARN_RESOURCE_TYPE}"),
    )
}

/// The ARN of ONE workspace in `region`:
/// `arn:aws:grafana:<region>:<account>:/workspaces/<workspace-id>` — the
/// resource every operation that names a `workspaceId` is about.
pub fn workspace_arn(region: &str, workspace_id: &str) -> String {
    format!("{}/{workspace_id}", workspaces_arn(region))
}

/// The signing region of the request being served, which is the region the
/// resource ARNs this service names belong to.
///
/// The region travels in the SigV4 credential scope. A request carrying no
/// usable `Authorization` header is served in [`DEFAULT_REGION`], the region a
/// generated emulator defaults to.
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .map(|scope| scope.region)
        .unwrap_or_else(|| DEFAULT_REGION.to_string())
}

/// The `ResourceNotFoundException` payload for a workspace id that names no
/// workspace.
///
/// The message is built from the request and this emulator's own identity: the
/// workspace id that was looked up, and the account it was looked up in — the
/// two things that decide whether a workspace exists, so a caller holding an id
/// from another account can tell why it was not found.
pub fn workspace_not_found(id: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: format!(
            "Workspace with id={id} of account={} does not exist.",
            ::engine::emulator_account_id()
        ),
        resource_id: id.to_string(),
        resource_type: WORKSPACE_RESOURCE_TYPE.to_string(),
    }
}

/// The `ResourceNotFoundException` payload for an id that names no service
/// account of the workspace the request named — one never created, or already
/// deleted.
///
/// The message names the account id the request asked about, the one part of the
/// request that tells two refusals apart; the workspace is already named by the
/// path the caller sent. It is worded the way the service words the same refusal
/// about a service account's token, which [`service_account_token_not_found`]
/// carries.
pub fn service_account_not_found(account_id: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: format!("Service Account with id={account_id} does not exist."),
        resource_id: account_id.to_string(),
        resource_type: SERVICE_ACCOUNT_RESOURCE_TYPE.to_string(),
    }
}

/// The `ResourceNotFoundException` payload for an id that names no token of a
/// service account — one never created, or already deleted.
///
/// The message names the token id the request asked about, the one part of the
/// request that tells two refused deletes apart; the workspace and the account are
/// already named by the path the caller sent.
pub fn service_account_token_not_found(token_id: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: format!("Service Account Token with id={token_id} does not exist."),
        resource_id: token_id.to_string(),
        resource_type: SERVICE_ACCOUNT_TOKEN_RESOURCE_TYPE.to_string(),
    }
}

/// The `ValidationException` payload for a workspace whose Grafana version is
/// below the service-account floor.
///
/// Shared by every operation that reaches a service account, so the one
/// documented rule ("Service accounts are only available for workspaces that are
/// compatible with Grafana version 9 and above") cannot be reported two
/// different ways.
pub fn service_accounts_unsupported(
    workspace_id: &str,
    grafana_version: &str,
) -> ValidationException {
    ValidationException {
        message: format!(
            "workspace {workspace_id} runs Grafana version {grafana_version}; service \
             accounts require version {SERVICE_ACCOUNT_MIN_GRAFANA_MAJOR} and above"
        ),
        reason: "FIELD_VALIDATION_FAILED".to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: "workspaceId".to_string(),
            message: format!(
                "names a workspace on Grafana version {grafana_version}, which does not \
                 support service accounts"
            ),
        }]),
    }
}

/// The `ResourceNotFoundException` payload for a key name that names no API key
/// of the workspace the request named — one never created, already deleted, or
/// expired.
///
/// The message names the key name the request asked about, the one part of the
/// request that tells two refused deletes apart, as a finished sentence; the
/// workspace is already named by the path the caller sent, so it is not repeated
/// here.
pub fn api_key_not_found(key_name: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: format!("API key {key_name} not found."),
        resource_id: key_name.to_string(),
        resource_type: API_KEY_RESOURCE_TYPE.to_string(),
    }
}

/// The `ConflictException` payload for a key name the workspace already holds:
/// "Keynames must be unique to the workspace."
pub fn api_key_name_taken(workspace_id: &str, key_name: &str) -> ConflictException {
    ConflictException {
        message: format!("workspace {workspace_id} already holds an API key named {key_name}"),
        resource_id: key_name.to_string(),
        resource_type: API_KEY_RESOURCE_TYPE.to_string(),
    }
}

/// A fresh bearer token for a workspace's own Grafana HTTP API: the `key`
/// `CreateWorkspaceApiKey` and `CreateWorkspaceServiceAccountToken` hand their
/// caller.
///
/// The token authenticates to the workspace's own Grafana HTTP API, NOT to this
/// emulator, so it must never be accepted as a SigV4 credential — but it is still
/// a secret handed to a caller, and nothing in a service may construct a secret
/// itself. It is therefore minted by the one component that generates secrets,
/// the emulator's credential store, and then removed from that store again: the
/// caller gets the secret, the emulator keeps no credential it would accept, and
/// nothing accumulates per call.
///
/// `None` when the store minted no session-token secret, which leaves the
/// operation to refuse rather than report a token it made up.
///
/// The operation that hands the token out persists only its
/// [`bearer_token_digest`], never the token: that is what lets the workspace's own
/// Grafana HTTP API recognise the token a client presents without any record
/// holding the secret.
pub fn mint_grafana_bearer_token(store: &::emulator_server::CredentialStore) -> Option<String> {
    let minted = store.create(&::emulator_server::aws_credentials::AWS_SESSION);
    let token = minted
        .secret(::emulator_server::aws_credentials::SESSION_TOKEN)
        .map(str::to_string);
    // The token is not a credential of this emulator; see above.
    let _ = store.delete(&minted.id);
    token
}

/// The workspace id the resource ARN `arn` names, or `None` when `arn` does not
/// name a Grafana workspace at all.
///
/// The tagging operations take a `resourceArn` the model constrains no further
/// than `String`, and the only resource Amazon Managed Grafana can tag is a
/// workspace — so the ARN is accepted when it is an ARN of THIS service whose
/// resource section is `workspaces/<workspace-id>` (the leading `/` the service's
/// ARNs carry is optional here, since it separates nothing). The partition, the
/// region and the account segments are not matched: this emulator serves one
/// account, and the workspace id is what identifies the resource within it.
pub fn workspace_id_in_arn(arn: &str) -> Option<&str> {
    let mut fields = arn.splitn(6, ':');
    if fields.next()? != "arn" {
        return None;
    }
    // The partition, region and account segments must be PRESENT (an ARN has
    // six colon-separated fields) but are not matched against this request.
    let _partition = fields.next()?;
    if fields.next()? != "grafana" {
        return None;
    }
    let _region = fields.next()?;
    let _account = fields.next()?;
    let resource = fields.next()?;
    let resource = resource.strip_prefix('/').unwrap_or(resource);
    let (resource_type, id) = resource.split_once('/')?;
    (resource_type == WORKSPACE_ARN_RESOURCE_TYPE && is_workspace_id(id)).then_some(id)
}

/// The modelled `ValidationException` for a request that would leave
/// `organizationRoleName` on a workspace whose `permissionType` is not
/// `CUSTOMER_MANAGED`, or `None` when the record the request leaves behind admits the
/// member.
///
/// The member "can only be used with a workspace that has the `permissionType` set to
/// `CUSTOMER_MANAGED`", which is a condition on the RECORD and not on the call that
/// writes it: every writer of a workspace judges the member against the permission type
/// its own request leaves behind — the one it sets, or the one already stored — so a
/// combination one writer refuses cannot reach the store through another for
/// `DescribeWorkspace` to report. `reason` is `FIELD_VALIDATION_FAILED` and the field
/// list names the member at fault, exactly as this service's other member refusals do.
pub fn organization_role_name_not_permitted(
    organization_role_name: Option<&str>,
    permission_type_after: &str,
) -> Option<ValidationException> {
    if organization_role_name.is_none() || permission_type_after == PERMISSION_TYPE_CUSTOMER_MANAGED
    {
        return None;
    }
    Some(ValidationException {
        message: format!(
            "organizationRoleName can only be used with a workspace whose \
             permissionType is {PERMISSION_TYPE_CUSTOMER_MANAGED}"
        ),
        reason: "FIELD_VALIDATION_FAILED".to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: "organizationRoleName".to_string(),
            message: format!(
                "permitted only when permissionType is {PERMISSION_TYPE_CUSTOMER_MANAGED}"
            ),
        }]),
    })
}

/// The modelled `ValidationException` for a `vpcConfiguration` one of whose id lists
/// carries the same id twice, or `None` when every entry of both lists is distinct.
///
/// Each member of the structure states the rule in its own documentation — the list of
/// security group ids, and the list of subnet ids, each "Duplicates not allowed."
/// (`smithy_query(query="shape",shape="VpcConfiguration")`) — while neither list shape
/// carries `@uniqueItems`, so the request-boundary validator has no modelled constraint
/// to refuse a repeat with and the rule is the handler's to enforce. It is enforced
/// here, once, so EVERY writer of the member judges it the same way: a configuration
/// one writer refuses cannot reach the store through another for `DescribeWorkspace` or
/// `ListWorkspaces` to report. `reason` is `FIELD_VALIDATION_FAILED` and the field list
/// names the member at fault, exactly as this service's other member refusals do.
pub fn duplicate_vpc_configuration_id(
    vpc_configuration: &VpcConfiguration,
) -> Option<ValidationException> {
    repeated_list_entry(
        "vpcConfiguration.securityGroupIds",
        &vpc_configuration.security_group_ids,
    )
    .or_else(|| repeated_list_entry("vpcConfiguration.subnetIds", &vpc_configuration.subnet_ids))
}

/// The modelled `ValidationException` naming the FIRST value `entries` carries more than
/// once, or `None` when they are all distinct.
///
/// The first repeat in the order the request sent is what the refusal names, so a list
/// carrying several repeats draws one deterministic answer.
fn repeated_list_entry(member: &str, entries: &[String]) -> Option<ValidationException> {
    let mut seen = ::std::collections::BTreeSet::new();
    let duplicate = entries.iter().find(|entry| !seen.insert(entry.as_str()))?;
    Some(ValidationException {
        message: format!("{member} contains {duplicate} more than once; duplicates not allowed"),
        reason: "FIELD_VALIDATION_FAILED".to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: member.to_string(),
            message: format!("{duplicate} appears more than once; duplicates not allowed"),
        }]),
    })
}

/// The modelled `ValidationException` for a tag whose key or value is outside the
/// bounds `TagKey` / `TagValue` are modelled with, or `None` when the pair is
/// within them.
///
/// The request-boundary validator refuses a modelled constraint on a member, but
/// does not walk a map's KEY and VALUE constraints, so the handler that writes
/// tags is what enforces these two. Lengths are counted in characters, as
/// `@length` on a string is defined.
pub fn out_of_bounds_tag(key: &str, value: &str) -> Option<ValidationException> {
    let key_length = key.chars().count();
    let value_length = value.chars().count();
    let message = if !(MIN_TAG_KEY_LENGTH..=MAX_TAG_KEY_LENGTH).contains(&key_length) {
        format!(
            "tag key {key:?} is {key_length} characters long; a tag key is \
             {MIN_TAG_KEY_LENGTH} to {MAX_TAG_KEY_LENGTH} characters"
        )
    } else if value_length > MAX_TAG_VALUE_LENGTH {
        format!(
            "the value of tag key {key:?} is {value_length} characters long; a tag \
             value is at most {MAX_TAG_VALUE_LENGTH} characters"
        )
    } else {
        return None;
    };
    Some(ValidationException {
        message: message.clone(),
        reason: "FIELD_VALIDATION_FAILED".to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: "tags".to_string(),
            message,
        }]),
    })
}

/// The modelled `ValidationException` for the first pair of `tags` that is outside
/// the bounds `TagKey` / `TagValue` are modelled with, or `None` when every pair is
/// within them.
///
/// This is what EVERY handler that writes a caller-supplied `TagMap` runs before it
/// persists anything, so one map does not reach the store through a path that checks
/// less than another. Walking a sorted copy makes the refusal deterministic when more
/// than one pair is out of bounds.
pub fn out_of_bounds_tag_in<'a>(
    tags: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Option<ValidationException> {
    let sorted: BTreeMap<&str, &str> = tags.into_iter().collect();
    sorted
        .into_iter()
        .find_map(|(key, value)| out_of_bounds_tag(key, value))
}

/// The modelled `ValidationException` for a `resourceArn` that names no taggable
/// Grafana resource.
///
/// `ValidationException$reason` is `FIELD_VALIDATION_FAILED`, and the field list
/// names the member at fault, exactly as the other refusals in this service do.
pub fn not_a_workspace_arn(arn: &str) -> ValidationException {
    ValidationException {
        message: format!("{arn} is not the ARN of an Amazon Managed Grafana workspace"),
        reason: "FIELD_VALIDATION_FAILED".to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: "resourceArn".to_string(),
            message: format!(
                "must be an ARN of the form arn:aws:grafana:<region>:<account>:/{WORKSPACE_ARN_RESOURCE_TYPE}/<workspaceId>"
            ),
        }]),
    }
}

/// The modelled `ValidationException` for a `nextToken` that `operation` never issued.
///
/// Every paginated read of this service resumes at a value it put in the token it handed
/// out, so a `nextToken` of some other form is a member value the read cannot honour:
/// `reason` is `FIELD_VALIDATION_FAILED`, the value this service states for a member whose
/// value it could not honour, and the field list names `nextToken`. The sentence is built
/// from the request (the token sent) and the operation that was called, so one refusal
/// names which read it came from; this is the one construction all of them refuse through,
/// so a client that branches on `reason` or reads `fieldList` gets the same answer from
/// each.
///
/// The field entry states the whole condition on the member: a token names the position a
/// page resumes at in the ordering the read lays its set out in — a workspace id, a
/// decimal account id, an identity, a catalogue version — so a value of some other form is
/// one no call of that read could have handed out, and nothing it can resume from. A token
/// whose own entry has LEFT the set meanwhile is not such a value: every paginated read of
/// this service resumes at the first entry at or after the token, so a record removed, or a
/// set narrowed, between two pages does not cut a listing short.
pub fn not_a_pagination_token(operation: &str, token: &str) -> ValidationException {
    ValidationException {
        message: format!("nextToken {token:?} is not a token returned by {operation}"),
        reason: "FIELD_VALIDATION_FAILED".to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: "nextToken".to_string(),
            message: format!(
                "must be a token returned by a previous {operation} call made with the same \
                 parameters"
            ),
        }]),
    }
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsGrafanaAwsgrafanacontrolplaneState>> {
    shared_engine(engine)
        .map(::engine::InMemoryEngine::state::<ComAmazonawsGrafanaAwsgrafanacontrolplaneState>)
}

/// The one shared engine behind a handler's `Eng`.
fn shared_engine<Eng: Send + Sync + 'static>(engine: &Eng) -> Option<&::engine::InMemoryEngine> {
    (engine as &dyn ::std::any::Any).downcast_ref::<::engine::InMemoryEngine>()
}
