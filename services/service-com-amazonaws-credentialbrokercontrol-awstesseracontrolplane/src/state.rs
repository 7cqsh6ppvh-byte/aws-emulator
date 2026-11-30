// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-credentialbrokercontrol-awstesseracontrolplane service:
//! the credential provider pools of this account, and the credential providers
//! nested in them.
//!
//! Everything the pool -> provider lifecycle reports is read out of here, and every
//! rule the lifecycle enforces lives here rather than in one `ops/` file, so the
//! create, the read, the list and the delete cannot drift apart about it:
//!
//! * the identifiers: a pool and a provider are addressed EITHER by the id this
//!   store minted or by the ARN it composed ([`pool_id_from_identifier`],
//!   [`provider_ref_from_identifier`]), and both spellings resolve to the same
//!   record;
//! * the asynchronous lifecycle: a create answers with a transitional status and
//!   the record carries the instant the clock owes it its terminal one
//!   ([`PendingTransition`]); a delete answers `DELETING` and the record carries
//!   the instant it owes its own removal. Nothing sleeps — whichever later call
//!   reads the store materialises what is due ([`settle`](ComAmazonawsCredentialbrokercontrolAwstesseracontrolplaneState::settle));
//! * the uniqueness rules: a pool name is unique in the account and a provider
//!   name is unique in its pool, and a repeated `clientToken` replays the record it
//!   created rather than creating a second one;
//! * the wording of every refusal the operations share.

pub mod managed_secrets;
pub mod provider_configuration;

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use crate::ops::types::{
    ConflictException, CredentialProviderConfigurationOutput, CredentialProviderSummary,
    CreateCredentialProviderOutput, CreateCredentialProviderPoolOutput,
    DeleteCredentialProviderPoolOutput, EncryptionConfiguration, GetCredentialProviderOutput,
    GetCredentialProviderPoolOutput, IdentityCenterConfiguration, ResourceNotFoundException,
    ServiceQuotaExceededException, ValidationException,
};

/// The Region a request that named none is served in, which is the Region an
/// emulator defaults to.
pub const DEFAULT_REGION: &str = "us-east-1";

/// The `arnNamespace` of this service (`smithy_query(query="service_info")`), which
/// is the service segment of every ARN it composes.
pub const ARN_SERVICE: &str = "credentialbroker";

/// The ARN resource type of a `CredentialProviderPool`, as its own ARN template
/// spells it (`CredentialProviderPoolArn`'s pattern).
pub const POOL_ARN_TYPE: &str = "credentialproviderpool";

/// The ARN resource type of a `CredentialProvider`, nested under the pool that
/// holds it (`CredentialProviderArn`'s pattern).
pub const PROVIDER_ARN_TYPE: &str = "credentialprovider";

/// The `Status`/`ProviderStatus` value a create answers with: "Creation is
/// asynchronous. The operation returns the pool with a transitional `status`".
pub const STATUS_CREATING: &str = "CREATING";
/// The terminal status a create settles to.
pub const STATUS_READY: &str = "READY";
/// The status a delete answers with: "Deletion is asynchronous; the pool
/// transitions to DELETING."
pub const STATUS_DELETING: &str = "DELETING";

/// `ProviderType` for a provider created with `oauthConfiguration`.
pub const PROVIDER_TYPE_OAUTH: &str = "OAUTH";
/// `ProviderType` for a provider created with `apiKeyConfiguration`.
pub const PROVIDER_TYPE_API_KEY: &str = "API_KEY";

/// `ConflictExceptionReason` for a name the account (or the pool) already holds.
pub const REASON_RESOURCE_ALREADY_EXISTS: &str = "RESOURCE_ALREADY_EXISTS";
/// `ConflictExceptionReason` for a resource whose current status cannot serve the
/// request.
pub const REASON_RESOURCE_STATE_CONFLICT: &str = "RESOURCE_STATE_CONFLICT";
/// `ValidationExceptionReason` for a `clientToken` replayed with other parameters.
pub const REASON_IDEMPOTENT_PARAMETER_MISMATCH: &str = "IDEMPOTENT_PARAMETER_MISMATCH";
/// `ValidationExceptionReason` for a field the request had to carry and did not.
pub const REASON_MISSING_REQUIRED_FIELD: &str = "MISSING_REQUIRED_FIELD";
/// `ValidationExceptionReason` for a field whose value cannot be served.
pub const REASON_INVALID_FIELD_VALUE: &str = "INVALID_FIELD_VALUE";
/// `ValidationExceptionReason` for a reference to a secret that cannot be read.
pub const REASON_INVALID_SECRET_REFERENCE: &str = "INVALID_SECRET_REFERENCE";

/// `EncryptionSource` for a provider that uses whatever its pool uses.
pub const ENCRYPTION_SOURCE_INHERITED: &str = "INHERITED";
/// `EncryptionSource` for a provider that overrides its pool's key with its own.
pub const ENCRYPTION_SOURCE_PROVIDER_OVERRIDE: &str = "PROVIDER_OVERRIDE";

/// The most credential provider pools this emulator holds for the account.
///
/// CHOSEN: the API publishes no quota, and the model declares
/// `ServiceQuotaExceededException` for the creates, so there is a bound to serve.
/// It is also the emulator's OWN bound — a caller can create a pool as often as it
/// likes, so without one this store would grow in the number of requests served.
pub const POOL_QUOTA: usize = 100;

/// The most credential providers this emulator holds in one pool; CHOSEN for the
/// same reason as [`POOL_QUOTA`].
pub const PROVIDERS_PER_POOL_QUOTA: usize = 100;

/// The service code the account's quotas for this service are held under, which is
/// this service's own signing name (`smithy_query(query="service_info")`).
pub const SERVICE_CODE: &str = ARN_SERVICE;

/// How long after the call that started it a lifecycle transition falls due.
///
/// Create and delete are asynchronous ("the operation returns the pool with a
/// transitional `status`", "poll `GetCredentialProviderPool` until it returns a
/// resource-not-found error"), so the transient status has to be observable: the
/// span is deliberately NOT zero, and a caller acting straight after the call sees
/// `CREATING` or `DELETING`. The instant is stored on the record and materialised
/// by whichever later call reads it — nothing sleeps.
pub const LIFECYCLE_TRANSITION: Duration = Duration::from_secs(3);

/// How many providers one `ListCredentialProviders` page carries when the request
/// asks for no `maxResults`.
///
/// CHOSEN: the model publishes no default and no bound for `maxResults` — only
/// that "the service might return fewer than the number you request even when more
/// results are available". A hundred is small enough to page a large pool and
/// large enough that an ordinary pool comes back in one call.
pub const DEFAULT_PAGE_SIZE: usize = 100;

/// The largest page `ListCredentialProviders` serves, whatever `maxResults` asks
/// for. CHOSEN for the same reason as [`DEFAULT_PAGE_SIZE`].
pub const MAX_PAGE_SIZE: usize = 100;

/// `arn:aws:credentialbroker:<region>:<account>:credentialproviderpool/<poolId>` —
/// the ARN of the pool `pool_id`, in the one spelling `CredentialProviderPoolArn`
/// admits.
pub fn pool_arn(region: &str, pool_id: &str) -> String {
    ::engine::emulator_arn(ARN_SERVICE, region, &format!("{POOL_ARN_TYPE}/{pool_id}"))
}

/// The ARN of the provider `provider_id` of the pool `pool_id`: the provider
/// nested under its parent, as `CredentialProviderArn`'s pattern requires.
pub fn provider_arn(region: &str, pool_id: &str, provider_id: &str) -> String {
    ::engine::emulator_arn(
        ARN_SERVICE,
        region,
        &format!("{POOL_ARN_TYPE}/{pool_id}/{PROVIDER_ARN_TYPE}/{provider_id}"),
    )
}

/// The signing region of the request being served, which is the Region the
/// resources it creates belong to.
///
/// The Region travels in the SigV4 credential scope; a request carrying no usable
/// `Authorization` header is served in [`DEFAULT_REGION`].
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .map(|scope| scope.region)
        .unwrap_or_else(|| DEFAULT_REGION.to_string())
}

/// The pool id a `credentialProviderPoolIdentifier` names: the identifier itself
/// when it is an id, or the id embedded in it when it is a pool ARN.
///
/// "Accepts either the pool's ARN or its service-generated ID; both refer to the
/// same pool." An ARN that is not a pool ARN of this service names no pool.
pub fn pool_id_from_identifier(identifier: &str) -> Option<String> {
    let Some(rest) = identifier.strip_prefix(ARN_PREFIX) else {
        return Some(identifier.to_string());
    };
    // partition : service : region : account : resource
    let resource = rest.splitn(5, ':').nth(4)?;
    let mut segments = resource.split('/');
    (segments.next()? == POOL_ARN_TYPE).then_some(())?;
    let pool_id = segments.next()?;
    // A pool ARN ends at the pool: anything further is another resource's ARN.
    if segments.next().is_some() || pool_id.is_empty() {
        return None;
    }
    Some(pool_id.to_string())
}

/// The provider a `credentialProviderIdentifier` names: the pool the ARN embeds
/// (`None` when the identifier is a bare id) and the provider id.
///
/// "Accepts either the provider's ARN or its service-generated ID; both refer to
/// the same provider." The pool an ARN embeds is reported so a caller that named a
/// provider of ANOTHER pool is answered the same way as one that named a provider
/// nobody holds.
pub fn provider_ref_from_identifier(identifier: &str) -> Option<(Option<String>, String)> {
    let Some(rest) = identifier.strip_prefix(ARN_PREFIX) else {
        return Some((None, identifier.to_string()));
    };
    let resource = rest.splitn(5, ':').nth(4)?;
    let mut segments = resource.split('/');
    (segments.next()? == POOL_ARN_TYPE).then_some(())?;
    let pool_id = segments.next()?;
    (segments.next()? == PROVIDER_ARN_TYPE).then_some(())?;
    let provider_id = segments.next()?;
    if segments.next().is_some() || pool_id.is_empty() || provider_id.is_empty() {
        return None;
    }
    Some((Some(pool_id.to_string()), provider_id.to_string()))
}

/// The prefix every ARN carries, which is what tells an ARN identifier from an id
/// (`CredentialProviderPoolIdentifier` admits either).
const ARN_PREFIX: &str = "arn:";

/// A change the clock owes a record: the instant it falls due, and what it does to
/// the record from then on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingTransition {
    pub due: SystemTime,
    pub owed: OwedChange,
}

impl PendingTransition {
    /// The transition owed [`LIFECYCLE_TRANSITION`] after `started`.
    pub fn owed_from(started: SystemTime, owed: OwedChange) -> Self {
        Self {
            due: started + LIFECYCLE_TRANSITION,
            owed,
        }
    }
}

/// What the clock owes a record at [`PendingTransition::due`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwedChange {
    /// The record carries this status from the due instant on: the `READY` a
    /// create is owed.
    Status(String),
    /// The record is gone from the store from the due instant on: the removal an
    /// accepted delete is owed, which is what makes `DELETING` observable at all.
    Removal,
}

/// One credential provider, as `CreateCredentialProvider` persisted it.
///
/// No secret VALUE is here: a provider's API key and client secrets live in the
/// Secrets Manager secrets [`managed_secrets`] put them in, and what is stored is
/// the configuration as a read reports it — ARNs of those secrets, never values.
#[derive(Debug, Clone)]
pub struct Provider {
    pub id: String,
    pub arn: String,
    pub pool_id: String,
    pub name: String,
    /// `OAUTH` or `API_KEY`, fixed by the configuration member the create set.
    pub provider_type: String,
    pub status: String,
    pub status_reason: Option<String>,
    pub provider_configuration: CredentialProviderConfigurationOutput,
    pub tags: BTreeMap<String, String>,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    /// The status change the clock owes this provider, if any.
    pub pending: Option<PendingTransition>,
}

impl Provider {
    /// Materialise whatever the clock owes this provider by `now`.
    fn settle(&mut self, now: SystemTime) {
        let Some(pending) = self.pending.clone() else {
            return;
        };
        if pending.due > now {
            return;
        }
        if let OwedChange::Status(status) = pending.owed {
            self.status = status;
            self.updated_at = pending.due;
        }
        self.pending = None;
    }

    /// This provider as `CreateCredentialProvider`'s response envelope.
    pub fn create_output(&self) -> CreateCredentialProviderOutput {
        CreateCredentialProviderOutput {
            credential_provider_arn: self.arn.clone(),
            credential_provider_id: self.id.clone(),
            credential_provider_pool_id: self.pool_id.clone(),
            name: self.name.clone(),
            provider_type: self.provider_type.clone(),
            status: self.status.clone(),
            provider_configuration: Some(self.provider_configuration.clone()),
            status_reason: self.status_reason.clone(),
            created_at: Some(::aws_smithy_types::DateTime::from(self.created_at)),
            updated_at: Some(::aws_smithy_types::DateTime::from(self.updated_at)),
            tags: Some(self.tags.clone()),
        }
    }

    /// This provider as `GetCredentialProvider`'s response envelope. The read
    /// carries no tags: "The response does not include the provider's tags."
    pub fn get_output(&self) -> GetCredentialProviderOutput {
        GetCredentialProviderOutput {
            credential_provider_arn: self.arn.clone(),
            credential_provider_id: self.id.clone(),
            credential_provider_pool_id: self.pool_id.clone(),
            name: self.name.clone(),
            provider_type: self.provider_type.clone(),
            status: self.status.clone(),
            provider_configuration: Some(self.provider_configuration.clone()),
            status_reason: self.status_reason.clone(),
            created_at: Some(::aws_smithy_types::DateTime::from(self.created_at)),
            updated_at: Some(::aws_smithy_types::DateTime::from(self.updated_at)),
        }
    }

    /// This provider as one `ListCredentialProviders` item: "a summary that omits
    /// the provider's type-specific configuration".
    pub fn summary(&self) -> CredentialProviderSummary {
        CredentialProviderSummary {
            credential_provider_arn: self.arn.clone(),
            credential_provider_id: self.id.clone(),
            credential_provider_pool_id: self.pool_id.clone(),
            name: self.name.clone(),
            provider_type: self.provider_type.clone(),
            status: self.status.clone(),
            status_reason: self.status_reason.clone(),
            created_at: Some(::aws_smithy_types::DateTime::from(self.created_at)),
            updated_at: Some(::aws_smithy_types::DateTime::from(self.updated_at)),
        }
    }
}

/// One credential provider pool, as `CreateCredentialProviderPool` persisted it.
#[derive(Debug, Clone)]
pub struct Pool {
    pub id: String,
    pub arn: String,
    pub name: String,
    pub status: String,
    pub status_reason: Option<String>,
    pub encryption_configuration: Option<EncryptionConfiguration>,
    pub identity_center_configuration: Option<IdentityCenterConfiguration>,
    /// The IAM Identity Center application created for this pool, when one has
    /// been. This emulator creates no Identity Center application, so it reports
    /// none: the member says an application EXISTS, and none does.
    pub identity_center_application_arn: Option<String>,
    pub tags: BTreeMap<String, String>,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    /// The change the clock owes this pool, if any.
    pub pending: Option<PendingTransition>,
    /// The providers of this pool, in the order their ids were minted — the stable
    /// total order `ListCredentialProviders` pages through. They live on the pool
    /// because they belong to it: removing the pool releases them with it.
    pub providers: BTreeMap<String, Provider>,
    /// `clientToken` -> the provider id that token created, so a repeated create
    /// replays the provider it made.
    pub provider_client_tokens: BTreeMap<String, String>,
}

impl Pool {
    /// Whether the clock owes this pool its own removal by `now`.
    fn removal_due(&self, now: SystemTime) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.owed == OwedChange::Removal && pending.due <= now)
    }

    /// Materialise whatever the clock owes this pool and its providers by `now`.
    /// A removal is NOT applied here — the store owns the pool, so it does that.
    fn settle(&mut self, now: SystemTime) {
        if let Some(pending) = self.pending.clone() {
            if pending.due <= now {
                if let OwedChange::Status(status) = pending.owed {
                    self.status = status;
                    self.updated_at = pending.due;
                    self.pending = None;
                }
            }
        }
        for provider in self.providers.values_mut() {
            provider.settle(now);
        }
    }

    /// The provider of this pool named `name`, if it holds one.
    ///
    /// Scanned rather than indexed: a provider name "must be unique among the
    /// providers that currently exist in the same pool", and the providers of one
    /// pool are the only candidates, so the one source of truth is the provider
    /// map itself — an index beside it could disagree with it.
    pub fn provider_named(&self, name: &str) -> Option<&Provider> {
        self.providers
            .values()
            .find(|provider| provider.name == name)
    }

    /// This pool as `CreateCredentialProviderPool`'s response envelope.
    pub fn create_output(&self) -> CreateCredentialProviderPoolOutput {
        CreateCredentialProviderPoolOutput {
            credential_provider_pool_arn: self.arn.clone(),
            credential_provider_pool_id: self.id.clone(),
            name: self.name.clone(),
            status: self.status.clone(),
            encryption_configuration: self.encryption_configuration.clone(),
            identity_center_configuration: self.identity_center_configuration.clone(),
            identity_center_application_arn: self.identity_center_application_arn.clone(),
            created_at: Some(::aws_smithy_types::DateTime::from(self.created_at)),
            updated_at: Some(::aws_smithy_types::DateTime::from(self.updated_at)),
        }
    }

    /// This pool as `GetCredentialProviderPool`'s response envelope. The read
    /// carries no tags: "The response does not include the pool's tags."
    pub fn get_output(&self) -> GetCredentialProviderPoolOutput {
        GetCredentialProviderPoolOutput {
            credential_provider_pool_arn: self.arn.clone(),
            credential_provider_pool_id: self.id.clone(),
            name: self.name.clone(),
            status: self.status.clone(),
            encryption_configuration: self.encryption_configuration.clone(),
            identity_center_configuration: self.identity_center_configuration.clone(),
            identity_center_application_arn: self.identity_center_application_arn.clone(),
            status_reason: self.status_reason.clone(),
            created_at: Some(::aws_smithy_types::DateTime::from(self.created_at)),
            updated_at: Some(::aws_smithy_types::DateTime::from(self.updated_at)),
        }
    }

    /// This pool as `DeleteCredentialProviderPool`'s response envelope.
    pub fn delete_output(&self) -> DeleteCredentialProviderPoolOutput {
        DeleteCredentialProviderPoolOutput {
            credential_provider_pool_arn: self.arn.clone(),
            credential_provider_pool_id: self.id.clone(),
            status: self.status.clone(),
        }
    }
}

/// What a create supplies for a new pool, beside the identifiers the store mints.
#[derive(Debug, Clone, Default)]
pub struct NewPool {
    pub name: String,
    pub client_token: Option<String>,
    pub encryption_configuration: Option<EncryptionConfiguration>,
    pub identity_center_configuration: Option<IdentityCenterConfiguration>,
    pub tags: BTreeMap<String, String>,
}

/// What a create supplies for a new provider, beside the identifiers the store
/// mints and the configuration the create resolved.
#[derive(Debug, Clone)]
pub struct NewProvider {
    pub name: String,
    pub client_token: Option<String>,
    pub provider_type: String,
    pub provider_configuration: CredentialProviderConfigurationOutput,
    pub tags: BTreeMap<String, String>,
}

/// Why a create cannot be served. Each maps to one modelled failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateRefusal {
    /// The account, or the pool, already holds as many of these as it may: the
    /// modelled 402.
    QuotaExceeded { limit: usize },
    /// A name the account, or the pool, already holds: the modelled 409.
    NameTaken { name: String, resource_id: String },
    /// A `clientToken` already used with other parameters: the modelled 400.
    IdempotentParameterMismatch { client_token: String },
    /// The parent pool's current status cannot accept a provider: the modelled 409.
    PoolNotReady { pool_id: String, status: String },
}

/// Per-service state for com-amazonaws-credentialbrokercontrol-awstesseracontrolplane. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsCredentialbrokercontrolAwstesseracontrolplaneState {
    /// Every pool of this account, keyed by the id this store minted.
    pools: BTreeMap<String, Pool>,
    /// `clientToken` -> the pool id that token created, so a repeated create
    /// replays the pool it made.
    pool_client_tokens: BTreeMap<String, String>,
    /// The counter pool ids are minted from.
    pool_id_seq: u64,
    /// The counter provider ids are minted from. Store-wide rather than per pool:
    /// a `CredentialProviderId` has to be "unique within its parent pool", and one
    /// that is unique across the store satisfies that and keeps a bare id of
    /// another pool's provider from resolving in this one.
    provider_id_seq: u64,
}

impl ComAmazonawsCredentialbrokercontrolAwstesseracontrolplaneState {
    /// Materialise every change the clock owes by `now`: a create's terminal
    /// status, and an accepted delete's removal.
    ///
    /// Called by every operation before it reads or writes. It only makes due what
    /// was already owed at `now` — nothing here depends on a call having happened,
    /// so a read answers exactly as it would have answered had nobody called.
    pub fn settle(&mut self, now: SystemTime) {
        for pool in self.pools.values_mut() {
            pool.settle(now);
        }
        let gone: Vec<String> = self
            .pools
            .iter()
            .filter(|(_, pool)| pool.removal_due(now))
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            self.pools.remove(&id);
            // An idempotency token outlives nothing: replaying the create of a pool
            // that is gone creates a new pool, as it does for a token never used.
            self.pool_client_tokens.retain(|_, pool_id| *pool_id != id);
        }
    }

    /// Pull every owed transition forward so it is due now, and materialise it.
    ///
    /// The seam a test uses to observe a settled record without waiting out
    /// [`LIFECYCLE_TRANSITION`]; no handler calls it.
    pub fn settle_now(&mut self) {
        let now = SystemTime::now();
        for pool in self.pools.values_mut() {
            if let Some(pending) = pool.pending.as_mut() {
                pending.due = now;
            }
            for provider in pool.providers.values_mut() {
                if let Some(pending) = provider.pending.as_mut() {
                    pending.due = now;
                }
            }
        }
        self.settle(now);
    }

    /// The pool `pool_id`, if this account holds one.
    pub fn pool(&self, pool_id: &str) -> Option<&Pool> {
        self.pools.get(pool_id)
    }

    /// How many pools this account holds.
    pub fn pool_count(&self) -> usize {
        self.pools.len()
    }

    /// The pool a `credentialProviderPoolIdentifier` names, by id or by ARN.
    ///
    /// An ARN identifier has to be the pool's OWN ARN: an otherwise well-formed ARN
    /// of another account or another Region names a pool this store does not hold,
    /// whatever id it ends in.
    pub fn pool_for_identifier(&self, identifier: &str) -> Option<&Pool> {
        let pool = self.pools.get(&pool_id_from_identifier(identifier)?)?;
        if identifier.starts_with(ARN_PREFIX) && pool.arn != identifier {
            return None;
        }
        Some(pool)
    }

    /// The provider a pair of identifiers names: the provider of THAT pool, so a
    /// provider of another pool resolves to nothing.
    pub fn provider_for_identifiers(
        &self,
        pool_identifier: &str,
        provider_identifier: &str,
    ) -> Option<&Provider> {
        let pool = self.pool_for_identifier(pool_identifier)?;
        let (arn_pool_id, provider_id) = provider_ref_from_identifier(provider_identifier)?;
        if arn_pool_id.is_some_and(|embedded| embedded != pool.id) {
            return None;
        }
        let provider = pool.providers.get(&provider_id)?;
        if provider_identifier.starts_with(ARN_PREFIX) && provider.arn != provider_identifier {
            return None;
        }
        Some(provider)
    }

    /// The provider of the pool `pool_id` the `clientToken` `client_token`
    /// created, if that token created one.
    ///
    /// The seam an idempotent create replays through BEFORE it resolves any secret
    /// material: a retry of a create that already happened must not write anything
    /// a second time.
    pub fn provider_for_client_token(&self, pool_id: &str, client_token: &str) -> Option<&Provider> {
        let pool = self.pools.get(pool_id)?;
        pool.providers.get(pool.provider_client_tokens.get(client_token)?)
    }

    /// Create the pool `new_pool` names, or replay the one its `clientToken`
    /// already created.
    ///
    /// The ARN and the id are minted here, so no handler invents one. `region` is
    /// the Region the ARN belongs to and `now` the instant the pool was created at,
    /// from which its `READY` falls due.
    pub fn create_pool(
        &mut self,
        region: &str,
        now: SystemTime,
        new_pool: NewPool,
    ) -> Result<Pool, CreateRefusal> {
        if let Some(client_token) = new_pool.client_token.as_deref() {
            if let Some(pool) = self
                .pool_client_tokens
                .get(client_token)
                .and_then(|pool_id| self.pools.get(pool_id))
            {
                // "Repeating the same clientToken must return the SAME stored
                // pool": the same request replays it, a different one is the
                // modelled idempotent-parameter mismatch.
                return if pool.name == new_pool.name
                    && pool.encryption_configuration == new_pool.encryption_configuration
                    && pool.identity_center_configuration == new_pool.identity_center_configuration
                    && pool.tags == new_pool.tags
                {
                    Ok(pool.clone())
                } else {
                    Err(CreateRefusal::IdempotentParameterMismatch {
                        client_token: client_token.to_string(),
                    })
                };
            }
        }
        if let Some(held) = self.pools.values().find(|pool| pool.name == new_pool.name) {
            return Err(CreateRefusal::NameTaken {
                name: new_pool.name,
                resource_id: held.id.clone(),
            });
        }
        // The account's quota is checked after the replay and the name, so a retry
        // of a create that already happened is never refused for it.
        if self.pools.len() >= POOL_QUOTA {
            return Err(CreateRefusal::QuotaExceeded { limit: POOL_QUOTA });
        }

        self.pool_id_seq += 1;
        let id = minted_id(POOL_ID_PREFIX, self.pool_id_seq);
        let pool = Pool {
            arn: pool_arn(region, &id),
            id: id.clone(),
            name: new_pool.name,
            status: STATUS_CREATING.to_string(),
            status_reason: None,
            encryption_configuration: new_pool.encryption_configuration,
            identity_center_configuration: new_pool.identity_center_configuration,
            identity_center_application_arn: None,
            tags: new_pool.tags,
            created_at: now,
            updated_at: now,
            pending: Some(PendingTransition::owed_from(
                now,
                OwedChange::Status(STATUS_READY.to_string()),
            )),
            providers: BTreeMap::new(),
            provider_client_tokens: BTreeMap::new(),
        };
        if let Some(client_token) = new_pool.client_token {
            self.pool_client_tokens.insert(client_token, id.clone());
        }
        self.pools.insert(id, pool.clone());
        Ok(pool)
    }

    /// Create a provider in the pool `pool_id`, or replay the one its
    /// `clientToken` already created.
    pub fn create_provider(
        &mut self,
        region: &str,
        now: SystemTime,
        pool_id: &str,
        new_provider: NewProvider,
    ) -> Result<Provider, CreateRefusal> {
        let Some(pool) = self.pools.get(pool_id) else {
            // The caller resolved the pool before resolving the configuration, so
            // a pool that is gone by now is a pool whose removal fell due: report
            // it as the state conflict it is rather than panicking.
            return Err(CreateRefusal::PoolNotReady {
                pool_id: pool_id.to_string(),
                status: STATUS_DELETING.to_string(),
            });
        };
        if pool.status == STATUS_DELETING {
            return Err(CreateRefusal::PoolNotReady {
                pool_id: pool.id.clone(),
                status: pool.status.clone(),
            });
        }
        if let Some(client_token) = new_provider.client_token.as_deref() {
            if let Some(provider) = pool
                .provider_client_tokens
                .get(client_token)
                .and_then(|provider_id| pool.providers.get(provider_id))
            {
                // The parameters compared are the ones that identify the provider
                // the token created. The configuration is not among them: it is
                // held in its STORED form, whose secrets are ARNs, and resolving
                // the request's form to compare it would write the secret material
                // a retry must not write a second time.
                return if provider.name == new_provider.name
                    && provider.provider_type == new_provider.provider_type
                    && provider.tags == new_provider.tags
                {
                    Ok(provider.clone())
                } else {
                    Err(CreateRefusal::IdempotentParameterMismatch {
                        client_token: client_token.to_string(),
                    })
                };
            }
        }
        if let Some(held) = pool.provider_named(&new_provider.name) {
            return Err(CreateRefusal::NameTaken {
                name: new_provider.name,
                resource_id: held.id.clone(),
            });
        }
        if pool.providers.len() >= PROVIDERS_PER_POOL_QUOTA {
            return Err(CreateRefusal::QuotaExceeded {
                limit: PROVIDERS_PER_POOL_QUOTA,
            });
        }

        self.provider_id_seq += 1;
        let id = minted_id(PROVIDER_ID_PREFIX, self.provider_id_seq);
        let Some(pool) = self.pools.get_mut(pool_id) else {
            return Err(CreateRefusal::PoolNotReady {
                pool_id: pool_id.to_string(),
                status: STATUS_DELETING.to_string(),
            });
        };
        let provider = Provider {
            arn: provider_arn(region, &pool.id, &id),
            id: id.clone(),
            pool_id: pool.id.clone(),
            name: new_provider.name,
            provider_type: new_provider.provider_type,
            status: STATUS_CREATING.to_string(),
            status_reason: None,
            provider_configuration: new_provider.provider_configuration,
            tags: new_provider.tags,
            created_at: now,
            updated_at: now,
            pending: Some(PendingTransition::owed_from(
                now,
                OwedChange::Status(STATUS_READY.to_string()),
            )),
        };
        if let Some(client_token) = new_provider.client_token {
            pool.provider_client_tokens.insert(client_token, id.clone());
        }
        pool.providers.insert(id, provider.clone());
        Ok(provider)
    }

    /// Accept the deletion of the pool `pool_id`: it carries `DELETING` from now
    /// on, and its own removal — with its providers — falls due
    /// [`LIFECYCLE_TRANSITION`] later.
    ///
    /// Repeating it on a pool already deleting leaves the first acceptance's
    /// deadline alone, which is what makes the operation `@idempotent`.
    pub fn accept_pool_deletion(&mut self, pool_id: &str, now: SystemTime) -> Option<Pool> {
        let pool = self.pools.get_mut(pool_id)?;
        if pool.status != STATUS_DELETING {
            pool.status = STATUS_DELETING.to_string();
            pool.updated_at = now;
            pool.pending = Some(PendingTransition::owed_from(now, OwedChange::Removal));
            for provider in pool.providers.values_mut() {
                provider.status = STATUS_DELETING.to_string();
                provider.updated_at = now;
                provider.pending = None;
            }
        }
        Some(pool.clone())
    }

    /// One page of the providers of the pool `pool_id` that match the filters, and
    /// the `nextToken` a further page is asked for with.
    ///
    /// The filters are the modelled ones: `nameContains` ("Return only providers
    /// whose name contains this substring. Matching is case-sensitive") and
    /// `providerTypes` ("Provider types to include. When omitted, all provider
    /// types are returned"). The page is taken from the pool's own stable order,
    /// and the token is the provider to resume AFTER, so a provider created between
    /// two pages cannot displace the page boundary.
    pub fn provider_page(
        &self,
        pool_id: &str,
        filters: &ProviderFilters<'_>,
        page_size: usize,
        after: Option<&str>,
    ) -> Option<(Vec<CredentialProviderSummary>, Option<String>)> {
        let pool = self.pools.get(pool_id)?;
        let mut matching = pool
            .providers
            .values()
            .filter(|provider| filters.admits(provider))
            .skip_while(|provider| after.is_some_and(|resume| provider.id.as_str() <= resume))
            .peekable();
        let mut items = Vec::new();
        while items.len() < page_size {
            let Some(provider) = matching.next() else {
                break;
            };
            items.push(provider.summary());
        }
        // A token is emitted only when a further page really exists, so a caller
        // that pages until the token is absent is never handed an empty page.
        let next_token = match (matching.peek().is_some(), items.last()) {
            (true, Some(last)) => Some(encode_page_token(&last.credential_provider_id)),
            _ => None,
        };
        Some((items, next_token))
    }
}

/// The filters one `ListCredentialProviders` call applies.
#[derive(Debug, Default, Clone, Copy)]
pub struct ProviderFilters<'a> {
    /// `nameContains`: a case-sensitive substring of the provider's name.
    pub name_contains: Option<&'a str>,
    /// `providerTypes`: the provider types to include.
    pub provider_types: Option<&'a [String]>,
}

impl ProviderFilters<'_> {
    /// Whether `provider` passes every filter this call carries.
    fn admits(&self, provider: &Provider) -> bool {
        self.name_contains
            .is_none_or(|needle| provider.name.contains(needle))
            && self
                .provider_types
                .is_none_or(|types| types.contains(&provider.provider_type))
    }
}

/// The prefix of a minted pool id.
const POOL_ID_PREFIX: &str = "cpp";
/// The prefix of a minted provider id.
const PROVIDER_ID_PREFIX: &str = "cpr";

/// The id the counter `seq` mints: the prefix and the counter in lowercase hex, so
/// every id this store hands out is of the modelled form `^[a-z0-9]{1,64}$`, is
/// opaque to a caller, and is minted exactly once.
fn minted_id(prefix: &str, seq: u64) -> String {
    format!("{prefix}{seq:013x}")
}

/// The opaque `nextToken` that resumes a listing after the provider `provider_id`.
///
/// Hex rather than the id itself: a pagination token is opaque ("Set it to the
/// nextToken the previous response returned, passed back unchanged"), so a caller
/// cannot read a resource id out of it or build one by hand.
pub fn encode_page_token(provider_id: &str) -> String {
    ::hex::encode(provider_id)
}

/// The provider id a `nextToken` resumes after, or `None` when the token is not
/// one this service issued.
///
/// "There is no dedicated error for a token that is invalid or no longer current,
/// so one is rejected as ValidationException" — which is what `None` becomes.
pub fn decode_page_token(next_token: &str) -> Option<String> {
    String::from_utf8(::hex::decode(next_token).ok()?).ok()
}

/// How many providers a page carries for the `maxResults` a request asked for.
///
/// `maxResults` has no modelled bound, so a value at or below zero is no page at
/// all and is refused by the caller; anything larger than [`MAX_PAGE_SIZE`] is
/// served as that many, which the model allows ("The service might return fewer
/// than the number you request even when more results are available").
pub fn page_size(max_results: Option<i32>) -> usize {
    match max_results {
        None => DEFAULT_PAGE_SIZE,
        Some(asked) => usize::try_from(asked)
            .unwrap_or(DEFAULT_PAGE_SIZE)
            .min(MAX_PAGE_SIZE),
    }
}

/// The `ResourceNotFoundException` for a pool identifier that names no pool: one
/// never created, or one whose deletion has finished.
pub fn pool_not_found(identifier: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: format!(
            "No credential provider pool with identifier {identifier} exists in account {}.",
            ::engine::emulator_account_id()
        ),
        resource_id: Some(identifier.to_string()),
        resource_type: Some(POOL_ARN_TYPE.to_string()),
    }
}

/// The `ResourceNotFoundException` for a provider identifier that names no
/// provider OF THE POOL the request named.
pub fn provider_not_found(pool_identifier: &str, identifier: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: format!(
            "No credential provider with identifier {identifier} exists in credential provider \
             pool {pool_identifier}."
        ),
        resource_id: Some(identifier.to_string()),
        resource_type: Some(PROVIDER_ARN_TYPE.to_string()),
    }
}

/// The `ConflictException` for a pool name the account already holds: the create
/// "may require different input (for example a name that is not already taken)".
pub fn pool_name_taken(name: &str, pool_id: &str) -> ConflictException {
    ConflictException {
        message: format!(
            "A credential provider pool named {name} already exists in account {}.",
            ::engine::emulator_account_id()
        ),
        resource_id: Some(pool_id.to_string()),
        resource_type: Some(POOL_ARN_TYPE.to_string()),
        reason: REASON_RESOURCE_ALREADY_EXISTS.to_string(),
    }
}

/// The `ConflictException` for a provider name the pool already holds.
pub fn provider_name_taken(name: &str, pool_id: &str, provider_id: &str) -> ConflictException {
    ConflictException {
        message: format!(
            "A credential provider named {name} already exists in credential provider pool \
             {pool_id}."
        ),
        resource_id: Some(provider_id.to_string()),
        resource_type: Some(PROVIDER_ARN_TYPE.to_string()),
        reason: REASON_RESOURCE_ALREADY_EXISTS.to_string(),
    }
}

/// The `ConflictException` for a pool whose current status cannot serve the
/// request.
pub fn pool_state_conflict(pool_id: &str, status: &str) -> ConflictException {
    ConflictException {
        message: format!(
            "Credential provider pool {pool_id} is {status} and cannot accept this request."
        ),
        resource_id: Some(pool_id.to_string()),
        resource_type: Some(POOL_ARN_TYPE.to_string()),
        reason: REASON_RESOURCE_STATE_CONFLICT.to_string(),
    }
}

/// The `ValidationException` for a `clientToken` replayed with other parameters.
pub fn idempotent_parameter_mismatch(client_token: &str) -> ValidationException {
    ValidationException {
        message: format!(
            "The clientToken {client_token} was used for a different request. Retry with the same \
             parameters, or use a different clientToken."
        ),
        reason: REASON_IDEMPOTENT_PARAMETER_MISMATCH.to_string(),
    }
}

/// The `ValidationException` for a field the request had to carry and did not.
pub fn missing_required_field(field: &str, detail: &str) -> ValidationException {
    ValidationException {
        message: format!("{field} is required: {detail}"),
        reason: REASON_MISSING_REQUIRED_FIELD.to_string(),
    }
}

/// The `ValidationException` for a field whose value cannot be served.
pub fn invalid_field_value(field: &str, detail: &str) -> ValidationException {
    ValidationException {
        message: format!("{field} is not valid: {detail}"),
        reason: REASON_INVALID_FIELD_VALUE.to_string(),
    }
}

/// The `ValidationException` for a `nextToken` this service did not issue, or that
/// no longer names a provider of the pool being listed.
pub fn invalid_next_token(next_token: &str) -> ValidationException {
    invalid_field_value(
        "nextToken",
        &format!(
            "{next_token} is not a pagination token this service issued. Pass back the nextToken \
             from the previous response, unchanged."
        ),
    )
}

/// The `ServiceQuotaExceededException` for a resource the account, or the pool,
/// already holds as many of as it may.
pub fn quota_exceeded(resource_type: &str, limit: usize) -> ServiceQuotaExceededException {
    ServiceQuotaExceededException {
        message: format!(
            "The maximum number of {resource_type} resources ({limit}) has been reached. Delete \
             one before creating another, or request a quota increase."
        ),
        resource_id: None,
        resource_type: Some(resource_type.to_string()),
        service_code: Some(SERVICE_CODE.to_string()),
        quota_code: None,
    }
}

/// The modelled failure a [`CreateRefusal`] is answered with — kept here so the pool
/// create and the provider create word one refusal one way.
#[derive(Debug, Clone)]
pub enum RefusedCreate {
    Conflict(ConflictException),
    Validation(ValidationException),
    Quota(ServiceQuotaExceededException),
}

impl CreateRefusal {
    /// This refusal as the modelled failure it is answered with. `resource_type`
    /// says which resource's name was taken.
    pub fn modelled(self, pool_id: Option<&str>) -> RefusedCreate {
        let resource_type = match pool_id {
            Some(_) => PROVIDER_ARN_TYPE,
            None => POOL_ARN_TYPE,
        };
        match self {
            Self::QuotaExceeded { limit } => {
                RefusedCreate::Quota(quota_exceeded(resource_type, limit))
            }
            Self::NameTaken { name, resource_id } => match pool_id {
                Some(pool_id) => {
                    RefusedCreate::Conflict(provider_name_taken(&name, pool_id, &resource_id))
                }
                None => RefusedCreate::Conflict(pool_name_taken(&name, &resource_id)),
            },
            Self::IdempotentParameterMismatch { client_token } => {
                RefusedCreate::Validation(idempotent_parameter_mismatch(&client_token))
            }
            Self::PoolNotReady { pool_id, status } => {
                RefusedCreate::Conflict(pool_state_conflict(&pool_id, &status))
            }
        }
    }
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsCredentialbrokercontrolAwstesseracontrolplaneState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsCredentialbrokercontrolAwstesseracontrolplaneState>)
}
