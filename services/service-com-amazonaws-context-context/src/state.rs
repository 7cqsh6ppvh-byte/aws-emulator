// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-context-context service.
//!
//! One store holds the two resources of the connection -> agent-context lifecycle,
//! plus the bookkeeping the modelled contract needs: a monotonic sequence so a
//! listing pages deterministically even after a delete, and the idempotency-token
//! maps the `@idempotencyToken` creates replay through.
//!
//! The derivation helpers (ids, ARNs, timestamps, the opaque page token, the
//! reported projection of a stored record) live here rather than in one
//! operation's file because several operations read them, and because each is a
//! property of the STORE rather than of a single request.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::{Duration, SystemTime};

use crate::ops::types::{
    AccessConfig, AgentContextSummary, ConflictException, ConnectionFailure, ConnectionMapping,
    DataSourceReference, DataSourceScope, EncryptionConfig, EntityResolutionConfig,
    GlueConnectionMapping, IngestionConfig, ResourceNotFoundException,
    ServiceQuotaExceededException, SyncSchedule, TraceAnalysisConfig, TrustedIdentitySource,
    ValidationException, ValidationExceptionField, WorkforceSignInConfig,
};

/// The region a resource is recorded in when the request carries no SigV4
/// credential scope to read one from (an unsigned, in-process call).
pub const DEFAULT_REGION: &str = "us-east-1";

/// This service's ARN service segment: every `*ArnString` pattern in the model is
/// `^arn:(aws|aws-cn|aws-us-gov):context:…`.
pub const ARN_SERVICE: &str = "context";

/// The ARN resource type an agent context is published under —
/// `AgentContextArnString`'s pattern is `…:agent-context/<id>`.
pub const AGENT_CONTEXT_ARN_RESOURCE: &str = "agent-context";

/// The ARN resource type a connection is published under —
/// `ConnectionArnString`'s pattern is `…:connection/<id>`.
pub const CONNECTION_ARN_RESOURCE: &str = "connection";

/// `AgentContextStatus`/`ConnectionStatus`: "ready to use".
pub const STATUS_ACTIVE: &str = "ACTIVE";

/// `AgentContextStatus`/`ConnectionStatus`: "being created".
pub const STATUS_CREATING: &str = "CREATING";

/// `AgentContextStatus`: "being updated".
pub const STATUS_UPDATING: &str = "UPDATING";

/// `ResourceSubStatus`: "AWS Glue validated the AWS Glue connection … A connection
/// created with `publish` set to `false` waits here."
pub const SUB_STATUS_GLUE_CONNECTION_VALIDATED: &str = "GLUE_CONNECTION_VALIDATED";

/// `EncryptionMode`: "Encrypted with an AWS owned key" — the mode of an agent
/// context created through an API that takes no encryption settings.
pub const ENCRYPTION_MODE_AWS_OWNED: &str = "AWS_OWNED";

/// The value `WorkforceSignInStatus`, `TraceAnalysisStatus`,
/// `EntityResolutionStatus` and `ContextAgentTracesStatus` all spell "on".
pub const STATUS_ENABLED: &str = "ENABLED";

/// The value those same enums spell "off".
pub const STATUS_DISABLED: &str = "DISABLED";

/// `ResourceType`'s value for an agent context, for the `resourceType` an error
/// about one carries.
pub const RESOURCE_TYPE_AGENT_CONTEXT: &str = "agent-context";

/// `ResourceType`'s value for a connection.
pub const RESOURCE_TYPE_CONNECTION: &str = "connection";

/// `ResourceType`'s value for a curation policy.
pub const RESOURCE_TYPE_CURATION_POLICY: &str = "curation-policy";

/// `ValidationExceptionReason`'s value for "One or more fields failed validation.
/// `fieldList` describes them."
pub const VALIDATION_REASON_FIELD: &str = "fieldValidationFailed";

/// `ConnectionType`'s value for an AWS Glue Data Catalog.
pub const CONNECTION_TYPE_GLUE_DATA_CATALOG: &str = "GLUE_DATA_CATALOG";

/// `ConnectionType`'s value for an Amazon Bedrock knowledge base.
pub const CONNECTION_TYPE_BEDROCK_KNOWLEDGE_BASE: &str = "BEDROCK_KNOWLEDGE_BASE";

/// The `SyncFrequency` a third-party connection re-syncs at when the request names
/// no schedule: `syncSchedule`'s doc on CreateConnection — "If you omit it, the
/// default is DAILY."
pub const DEFAULT_SYNC_FREQUENCY: &str = "DAILY";

/// The `SyncFrequency` values catalog synchronization actually runs, from
/// `SyncSchedule.frequency`'s doc: HOURLY "Every 60 minutes", DAILY "Every 1,440
/// minutes", while WEEKLY and MONTHLY are "Not supported. You can save this value
/// on a connection created with `publish` set to `false`, but publishing the
/// connection with this value returns `ValidationException`."
pub const PUBLISHABLE_SYNC_FREQUENCIES: &[&str] = &["HOURLY", "DAILY"];

/// The conditions `acknowledgements` accepts, from its own doc: "Specify
/// CUSTOMER_MANAGED_KEY when the knowledge base is encrypted with an AWS KMS
/// customer managed key … An unknown or repeated value also fails with
/// ValidationException."
pub const ACKNOWLEDGEMENT_VALUES: &[&str] = &["CUSTOMER_MANAGED_KEY"];

/// The prefix of an `AgentContextId`, as the model's own examples write one
/// (`ac-4f2a9c1e7b3d4a6f8e0c2b5d7a9f1e3c`).
pub const AGENT_CONTEXT_ID_PREFIX: &str = "ac-";

/// The prefix of a `ConnectionId`: `ConnectionMapping.connectionId`'s doc says a
/// connection is addressed "by its ID (which starts with `conn-`)".
pub const CONNECTION_ID_PREFIX: &str = "conn-";

/// The name an agent context created without one carries — `name`'s doc: "If you
/// omit it, the name is default."
pub const DEFAULT_AGENT_CONTEXT_NAME: &str = "default";

/// How long after the call that starts it a pending agent-context status settles.
///
/// `CreateAgentContext`'s doc is "Creation is asynchronous. GetAgentContext returns
/// its status", so a created agent context is CREATING before it is ACTIVE. The
/// span is the emulator's own choice — the model documents no duration — and it is
/// recorded as a due INSTANT on the record rather than waited for, so no request
/// ever blocks on it.
pub const STATUS_SETTLE_AFTER: Duration = Duration::from_secs(3);

/// How many user tags a resource carries before a create refuses with the modelled
/// `ServiceQuotaExceededException`.
///
/// From `tags`' own doc on CreateAgentContext and CreateConnection: "up to 200 in
/// the request, of which at most 50 can be user tags … If you specify more than 50
/// user tags, the request fails with ServiceQuotaExceededException".
pub const MAX_USER_TAGS: usize = 50;

/// The tag-key prefix that makes a tag an AWS tag rather than a user tag — "Keys
/// can't start with aws:" in the same doc.
pub const AWS_TAG_KEY_PREFIX: &str = "aws:";

/// The `quotaCode` a tag-count refusal names, so a caller can look the quota up.
pub const USER_TAGS_QUOTA_CODE: &str = "TagsPerResource";

/// The `serviceCode` every quota of this service is published under: its SigV4
/// signing name (`smithy_query(query="service_info")`).
pub const SERVICE_CODE: &str = "context";

/// How many agent contexts this store holds before `CreateAgentContext` refuses.
///
/// The emulator's OWN ceiling rather than a claim about any account's quota: it is
/// what stops a caller looping on create from growing the store until the process
/// runs out of memory, and it is set far above any workflow an emulator serves.
pub const MAX_AGENT_CONTEXTS: usize = 10_000;

/// How many connections this store holds before `CreateConnection` refuses, for the
/// same reason as [`MAX_AGENT_CONTEXTS`].
pub const MAX_CONNECTIONS: usize = 10_000;

/// How many client tokens one store remembers. An evicted token is
/// indistinguishable from one whose idempotency window has passed: the next request
/// carrying it is served as a fresh one.
pub const MAX_REMEMBERED_CLIENT_TOKENS: usize = 4_096;

/// The page size a listing uses when the request names no `maxResults`.
///
/// `ListAgentContexts`' `maxResults` doc: "Maximum number of results per page
/// (upper bound, not a target). Defaults to 50 when absent."
pub const DEFAULT_MAX_RESULTS: i32 = 50;

/// The ceiling `maxResults` is clamped to: its own `@range(min: 1, max: 100)`.
pub const MAX_RESULTS_CEILING: i32 = 100;

/// A stored connection: everything `CreateConnection` persisted and `GetConnection`
/// reports back.
#[derive(Debug, Clone)]
pub struct StoredConnection {
    pub id: String,
    pub arn: String,
    pub name: String,
    pub data_source: DataSourceReference,
    pub scope: Option<DataSourceScope>,
    pub access_config: Option<AccessConfig>,
    pub sync_schedule: Option<SyncSchedule>,
    pub ingestion_config: IngestionConfig,
    pub glue_connection_mappings: Vec<GlueConnectionMapping>,
    pub status: String,
    pub sub_status: Option<String>,
    pub failure: Option<ConnectionFailure>,
    pub acknowledgements: Vec<String>,
    pub tags: BTreeMap<String, String>,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    /// Position in this store's insertion order, so a listing pages deterministically.
    pub seq: u64,
}

impl StoredConnection {
    /// The connection's `glueConnectionMappings` as the wire reports them: "Absent
    /// when none is configured."
    pub fn reported_glue_connection_mappings(&self) -> Option<Vec<GlueConnectionMapping>> {
        (!self.glue_connection_mappings.is_empty()).then(|| self.glue_connection_mappings.clone())
    }
}

/// A stored agent context: everything the create persisted, which every read of the
/// resource projects.
#[derive(Debug, Clone)]
pub struct StoredAgentContext {
    pub id: String,
    pub arn: String,
    pub name: String,
    pub description: Option<String>,
    pub status: String,
    /// When a pending status (CREATING, UPDATING) becomes ACTIVE, or `None` once it
    /// has. Recorded rather than slept on; a read materialises the transition the
    /// clock has already made due.
    pub settles_at: Option<SystemTime>,
    pub connection_mappings: Vec<ConnectionMapping>,
    pub encryption_config: EncryptionConfig,
    pub trace_analysis_config: TraceAnalysisConfig,
    pub workforce_sign_in_config: WorkforceSignInConfig,
    pub entity_resolution_config: EntityResolutionConfig,
    pub trusted_identity_sources: Vec<TrustedIdentitySource>,
    /// The opaque id assigned to the stored `signInUrl`, which `mcpServerUrl`
    /// carries as its `tenantId`. Minted when a sign-in URL is stored and dropped
    /// with it.
    pub sign_in_tenant_id: Option<String>,
    pub curation_policy_ids: Vec<String>,
    pub tags: BTreeMap<String, String>,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    /// Position in this store's insertion order, so a listing pages deterministically.
    pub seq: u64,
}

impl StoredAgentContext {
    /// Materialise the status transition the clock has made due, if any.
    ///
    /// This is the ONE write a read of the resource may perform: the agent context
    /// was owed ACTIVE at [`settles_at`](Self::settles_at) whether or not anybody
    /// called, so reporting it is not a change the caller caused.
    pub fn settle(&mut self, now: SystemTime) {
        if self.settles_at.is_some_and(|due| now >= due) {
            self.status = STATUS_ACTIVE.to_string();
            self.settles_at = None;
        }
    }

    /// Start a pending status that settles to ACTIVE one span from `now`.
    pub fn begin(&mut self, status: &str, now: SystemTime) {
        self.status = status.to_string();
        self.settles_at = Some(now + STATUS_SETTLE_AFTER);
    }

    /// Whether workforce sign-in reads ENABLED: `WorkforceSignInConfig.status`
    /// "Reads ENABLED while a `signInUrl` is stored, DISABLED otherwise."
    pub fn workforce_sign_in_enabled(&self) -> bool {
        self.workforce_sign_in_config
            .sign_in_url
            .as_ref()
            .is_some_and(|url| !url.is_empty())
    }

    /// The workforce sign-in settings as the wire reports them: the stored URL, with
    /// `status` derived from whether one is stored.
    pub fn reported_workforce_sign_in_config(&self) -> WorkforceSignInConfig {
        WorkforceSignInConfig {
            status: Some(
                if self.workforce_sign_in_enabled() {
                    STATUS_ENABLED
                } else {
                    STATUS_DISABLED
                }
                .to_string(),
            ),
            sign_in_url: self.workforce_sign_in_config.sign_in_url.clone(),
        }
    }

    /// The MCP server URL, which `McpServerUrl` documents as "the agent context's
    /// MCP endpoint with two query parameters: `login_hint`, which is the
    /// percent-encoded `signInUrl`, and `tenantId`, an opaque ID that AWS Context
    /// assigns to that sign-in URL" — and "Absent while workforce sign-in is
    /// DISABLED".
    ///
    /// `endpoint` is this emulator's own base URL (`ctx.endpoint()`), so the address
    /// leads back here rather than to the real service.
    pub fn mcp_server_url(&self, endpoint: &str) -> Option<String> {
        let sign_in_url = self.workforce_sign_in_config.sign_in_url.as_ref()?;
        if sign_in_url.is_empty() {
            return None;
        }
        let tenant_id = self.sign_in_tenant_id.as_ref()?;
        let login_hint = ::percent_encoding::utf8_percent_encode(
            sign_in_url,
            ::percent_encoding::NON_ALPHANUMERIC,
        );
        Some(format!(
            "{endpoint}/api/v1/agent-contexts/{id}/mcp?login_hint={login_hint}&tenantId={tenant_id}",
            id = self.id
        ))
    }

    /// The agent context's `connectionMappings` as the wire reports them.
    pub fn reported_connection_mappings(&self) -> Option<Vec<ConnectionMapping>> {
        Some(self.connection_mappings.clone())
    }

    /// The trusted identity sources as the wire reports them —
    /// "Absent or empty: only the owner's account is trusted", so an empty stored
    /// list is reported absent.
    pub fn reported_trusted_identity_sources(&self) -> Option<Vec<TrustedIdentitySource>> {
        (!self.trusted_identity_sources.is_empty())
            .then(|| self.trusted_identity_sources.clone())
    }

    /// The condensed projection `ListAgentContexts` reports.
    pub fn summary(&self) -> AgentContextSummary {
        AgentContextSummary {
            id: self.id.clone(),
            arn: Some(self.arn.clone()),
            name: Some(self.name.clone()),
            description: self.description.clone(),
            status: Some(self.status.clone()),
            created_at: Some(timestamp(self.created_at)),
            updated_at: timestamp(self.updated_at),
            workforce_sign_in_config: Some(self.reported_workforce_sign_in_config()),
        }
    }
}

/// Per-service state for com-amazonaws-context-context. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsContextContextState {
    /// Every connection this account holds, by `connectionId`.
    pub connections: HashMap<String, StoredConnection>,
    /// Every agent context this account holds, by `agentContextId`.
    pub agent_contexts: HashMap<String, StoredAgentContext>,
    /// What a `clientToken` already produced, keyed by `<operation>#<token>`.
    pub idempotency: HashMap<String, RememberedCreate>,
    /// The order those tokens were remembered in, so the oldest is evicted first.
    idempotency_order: VecDeque<String>,
    /// The next insertion-order position, handed out by [`Self::next_seq`].
    next_seq: u64,
    /// The secret this store's `nextToken`s are authenticated under, so a cursor a
    /// caller assembled names no position at all. Drawn from the system's randomness
    /// when the store is created, held only in memory and never reported.
    page_token_key: ::service_common::page_tokens::PageTokenKey,
}

/// What one `clientToken` produced: the resource it created, and the fingerprint of
/// the request that created it — so a retry with the SAME token and a DIFFERENT
/// request can be told apart from a true retry.
#[derive(Debug, Clone)]
pub struct RememberedCreate {
    pub resource_id: String,
    pub fingerprint: String,
}

/// Why a requested connection mapping cannot be stored.
///
/// Two of the modelled errors, which the calling operation lifts into its own error
/// channel: both `CreateAgentContext` and `UpdateAgentContext` declare them, so the
/// rule lives in one place and each handler only names its own enum.
#[derive(Debug)]
pub enum MappingRejection {
    /// The mapping names a connection this account does not hold (HTTP 404).
    NotFound(ResourceNotFoundException),
    /// The mapping names a connection that has not reached ACTIVE (HTTP 409).
    NotActive(ConflictException),
}

impl ComAmazonawsContextContextState {
    /// The next insertion-order position. Never reused, so a token minted for a page
    /// keeps resuming after the same record even once that record is deleted.
    pub fn next_seq(&mut self) -> u64 {
        self.next_seq = self.next_seq.wrapping_add(1);
        self.next_seq
    }

    /// Mint an `agentContextId` no stored agent context holds.
    pub fn mint_agent_context_id(&self) -> String {
        loop {
            let candidate = format!("{AGENT_CONTEXT_ID_PREFIX}{}", fresh_hex32());
            if !self.agent_contexts.contains_key(&candidate) {
                return candidate;
            }
        }
    }

    /// Mint a `connectionId` no stored connection holds.
    pub fn mint_connection_id(&self) -> String {
        loop {
            let candidate = format!("{CONNECTION_ID_PREFIX}{}", fresh_hex32());
            if !self.connections.contains_key(&candidate) {
                return candidate;
            }
        }
    }

    /// What a previous call to `operation` carrying this `client_token` produced, if
    /// the record is still remembered and the resource it names still exists.
    pub fn replayed(
        &self,
        operation: &str,
        client_token: Option<&str>,
        exists: impl Fn(&Self, &str) -> bool,
    ) -> Option<RememberedCreate> {
        let remembered = self.idempotency.get(&token_key(operation, client_token?))?;
        exists(self, &remembered.resource_id).then(|| remembered.clone())
    }

    /// Record what a `clientToken` produced, evicting the oldest record once
    /// [`MAX_REMEMBERED_CLIENT_TOKENS`] are held.
    pub fn remember(
        &mut self,
        operation: &str,
        client_token: Option<&str>,
        resource_id: &str,
        fingerprint: String,
    ) {
        let Some(token) = client_token else {
            return;
        };
        let key = token_key(operation, token);
        let produced = RememberedCreate {
            resource_id: resource_id.to_string(),
            fingerprint,
        };
        if self.idempotency.insert(key.clone(), produced).is_none() {
            self.idempotency_order.push_back(key);
        }
        while self.idempotency_order.len() > MAX_REMEMBERED_CLIENT_TOKENS {
            if let Some(oldest) = self.idempotency_order.pop_front() {
                self.idempotency.remove(&oldest);
            }
        }
    }

    /// The stored connection a `ConnectionIdentifier` — a bare id or a full ARN —
    /// addresses.
    pub fn connection(&self, identifier: &str) -> Option<&StoredConnection> {
        self.connections.get(connection_id_of(identifier))
    }

    /// `requested` as the store holds it, or why it cannot be stored.
    ///
    /// `connectionMappings`' doc on both the create and the update: "Each … must
    /// exist, be owned by your account, and be ACTIVE", and `ConnectionMapping.type`
    /// is read-only — "AWS Context sets it from the referenced connection's data
    /// source type when you create or update the mapping." Both answers come from
    /// the stored connection, so an agent context can only map connections this
    /// account really holds, and one rule serves both operations.
    pub fn resolved_connection_mappings(
        &self,
        requested: &[ConnectionMapping],
    ) -> Result<Vec<ConnectionMapping>, MappingRejection> {
        let mut resolved = Vec::with_capacity(requested.len());
        for mapping in requested {
            let Some(connection) = self.connection(&mapping.connection_id) else {
                return Err(MappingRejection::NotFound(not_found(
                    RESOURCE_TYPE_CONNECTION,
                    &mapping.connection_id,
                )));
            };
            if connection.status != STATUS_ACTIVE {
                return Err(MappingRejection::NotActive(conflict(
                    RESOURCE_TYPE_CONNECTION,
                    &connection.id,
                    format!(
                        "Connection {} is {}. A connection must be ACTIVE before an agent \
                         context can map it.",
                        connection.id, connection.status
                    ),
                )));
            }
            resolved.push(ConnectionMapping {
                r#type: Some(connection.data_source.r#type.clone()),
                ..mapping.clone()
            });
        }
        Ok(resolved)
    }

    /// One page of the agent-context listing: the summaries of at most `page_size`
    /// records that resume after `next_token`, and the `nextToken` that resumes where
    /// the page ended — `None` when nothing is left over. The whole answer is `None`
    /// when `next_token` is a value this store did not mint, which the caller refuses.
    ///
    /// Every record is settled against `now` first, so one walk both reports and
    /// materialises what the clock owes. `items`' doc orders the listing "most
    /// recently updated first"; the insertion sequence breaks a tie between two
    /// records that last changed in the same instant, which is what makes the order
    /// total and so a cursor over it sound.
    pub fn agent_context_page(
        &mut self,
        now: SystemTime,
        next_token: Option<&str>,
        page_size: usize,
    ) -> Option<(Vec<AgentContextSummary>, Option<String>)> {
        let resume_after = match next_token {
            None => None,
            Some(token) => Some(decode_agent_context_cursor(&self.page_token_key, token)?),
        };
        // `PageTokenKey` is `Copy`, so the key is taken off the store before the walk
        // borrows the records it is about to report.
        let key = self.page_token_key;
        for context in self.agent_contexts.values_mut() {
            context.settle(now);
        }
        // "Resume where the previous page stopped" is "take the records that sort
        // strictly after the cursor", which keeps resuming correctly even when the
        // record the token named has since been deleted.
        let mut remaining: Vec<&StoredAgentContext> = self
            .agent_contexts
            .values()
            .filter(|record| {
                resume_after.is_none_or(|cursor| agent_context_cursor(record) < cursor)
            })
            .collect();
        remaining.sort_by(|left, right| {
            agent_context_cursor(right).cmp(&agent_context_cursor(left))
        });
        let items = remaining
            .iter()
            .take(page_size)
            .map(|record| record.summary())
            .collect();
        let next_token = (remaining.len() > page_size).then(|| {
            encode_agent_context_cursor(
                &key,
                agent_context_cursor(remaining[page_size - 1]),
            )
        });
        Some((items, next_token))
    }

    /// The stored agent context an `AgentContextIdentifier` addresses, settled
    /// against `now`.
    pub fn settled_agent_context(
        &mut self,
        identifier: &str,
        now: SystemTime,
    ) -> Option<&mut StoredAgentContext> {
        let context = self
            .agent_contexts
            .get_mut(agent_context_id_of(identifier))?;
        context.settle(now);
        Some(context)
    }

    /// Drop the idempotency records naming an agent context that no longer exists.
    pub fn forget_tokens_naming_agent_context(&mut self, agent_context_id: &str) {
        self.idempotency
            .retain(|_, remembered| remembered.resource_id != agent_context_id);
        self.idempotency_order
            .retain(|key| self.idempotency.contains_key(key));
    }

    /// Whether this account holds the curation policy `identifier` names.
    ///
    /// `curationPolicyIds`' doc on CreateAgentContext: "If a policy doesn't exist,
    /// the request fails with ResourceNotFoundException." No operation of this
    /// emulator creates a curation policy yet, so the account provably holds none
    /// and every id names a policy that does not exist. The lookup lives here so
    /// that implementing the curation-policy store later changes this one answer
    /// rather than each caller.
    pub fn holds_curation_policy(&self, identifier: &str) -> bool {
        let _ = identifier;
        false
    }
}

/// The key a remembered client token is held under, so one token used on two
/// operations cannot replay across them.
fn token_key(operation: &str, client_token: &str) -> String {
    format!("{operation}#{client_token}")
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsContextContextState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsContextContextState>)
}

/// A stored instant as the modelled `Timestamp`.
pub fn timestamp(at: SystemTime) -> ::aws_smithy_types::DateTime {
    let since_epoch = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    ::aws_smithy_types::DateTime::from_secs_f64(since_epoch.as_secs_f64())
}

/// The region this request was signed for, defaulting to [`DEFAULT_REGION`].
///
/// An ARN region segment must match `[a-z0-9\-]{1,32}` (every `*ArnString` pattern
/// in this model says so), so a scope region outside that grammar is not stamped
/// into an ARN.
pub fn request_region(ctx: &::smithy_server_runtime::OperationContext<'_>) -> String {
    ::emulator_server::sigv4_credential_scope(&ctx.parts().headers)
        .map(|scope| scope.region)
        .filter(|region| {
            !region.is_empty()
                && region.len() <= 32
                && region
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
        .unwrap_or_else(|| DEFAULT_REGION.to_string())
}

/// `arn:aws:context:<region>:<account>:agent-context/<id>` —
/// `AgentContextArnString`'s pattern.
pub fn agent_context_arn(region: &str, agent_context_id: &str) -> String {
    ::engine::emulator_arn(
        ARN_SERVICE,
        region,
        &format!("{AGENT_CONTEXT_ARN_RESOURCE}/{agent_context_id}"),
    )
}

/// `arn:aws:context:<region>:<account>:connection/<id>` — `ConnectionArnString`'s
/// pattern.
pub fn connection_arn(region: &str, connection_id: &str) -> String {
    ::engine::emulator_arn(
        ARN_SERVICE,
        region,
        &format!("{CONNECTION_ARN_RESOURCE}/{connection_id}"),
    )
}

/// The `agentContextId` an `AgentContextIdentifier` names: the identifier itself, or
/// the id that follows the resource type when the caller sent the full ARN form the
/// member's pattern also accepts.
pub fn agent_context_id_of(identifier: &str) -> &str {
    resource_id_of(identifier, AGENT_CONTEXT_ARN_RESOURCE)
}

/// The `connectionId` a `ConnectionIdentifier` names, by the same rule.
pub fn connection_id_of(identifier: &str) -> &str {
    resource_id_of(identifier, CONNECTION_ARN_RESOURCE)
}

/// The id an identifier names, which is either a bare id of this service or the full
/// ARN form the member's pattern also accepts.
///
/// The ARN is read through the workspace's ONE parse of a caller-supplied resource
/// ARN (`service_common::arn`), so this service cannot disagree with any other about
/// what an ARN is: the value has to be a well-formed resource ARN whose VENDOR is
/// this service, whose ACCOUNT is this emulator's, and whose resource is of the
/// expected type. Anything else is handed back unchanged, which no stored id matches
/// — so the read that follows reports it as not found, naming what the caller sent.
fn resource_id_of<'a>(identifier: &'a str, resource: &str) -> &'a str {
    if !identifier.starts_with("arn:") {
        return identifier;
    }
    ::service_common::arn::parse_of(identifier, ARN_SERVICE)
        .filter(|arn| arn.account == ::engine::emulator_account_id())
        .and_then(|_| ::service_common::arn::resource_id_of_type(identifier, resource))
        .filter(|id| !id.is_empty())
        .unwrap_or(identifier)
}

/// 32 lowercase hexadecimal digits — the body of an id of this service, as the
/// model's own examples write one (`ac-4f2a9c1e7b3d4a6f8e0c2b5d7a9f1e3c`).
///
/// The bits are a fresh version-4 UUID's, reached through `emulator_telemetry`'s
/// uuid-backed id newtype, which this crate already depends on, so nothing here is
/// a hand-rolled generator.
fn fresh_hex32() -> String {
    ::emulator_telemetry::BatchId::random()
        .as_str()
        .chars()
        .filter(|c| *c != '-')
        .collect()
}

/// A fresh opaque id for a stored sign-in URL, which `mcpServerUrl` carries as its
/// `tenantId` ("an opaque ID that AWS Context assigns to that sign-in URL in your
/// account. Don't parse `tenantId`.").
pub fn mint_tenant_id() -> String {
    fresh_hex32()
}

/// The sequence an agent-context page cursor names, so a cursor minted for one
/// collection cannot be replayed against another.
const AGENT_CONTEXT_PAGE_TOKEN_PREFIX: &str = "agent-contexts:";

/// Where one agent context sits in the order a listing reports: when it last
/// changed, and its insertion sequence to break a tie.
pub type AgentContextCursor = (u128, u64);

/// The cursor of one stored agent context.
pub fn agent_context_cursor(record: &StoredAgentContext) -> AgentContextCursor {
    (
        record
            .updated_at
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        record.seq,
    )
}

/// Mint the `nextToken` that resumes an agent-context listing after `cursor`.
///
/// The token is the workspace's ONE authenticated continuation token
/// (`service_common::page_tokens`): the cursor travels inside it under an
/// HMAC-SHA256 authenticator computed with this store's own secret, so a caller
/// cannot assemble a cursor the listing never issued, and a token minted by another
/// store is refused for the same reason.
fn encode_agent_context_cursor(
    key: &::service_common::page_tokens::PageTokenKey,
    cursor: AgentContextCursor,
) -> String {
    ::service_common::page_tokens::page_token(
        key,
        &format!(
            "{AGENT_CONTEXT_PAGE_TOKEN_PREFIX}{}:{}",
            cursor.0, cursor.1
        ),
    )
}

/// Read an agent-context `nextToken` back, or `None` when it is not one this store
/// minted for an agent-context listing.
fn decode_agent_context_cursor(
    key: &::service_common::page_tokens::PageTokenKey,
    token: &str,
) -> Option<AgentContextCursor> {
    let cursor = ::service_common::page_tokens::page_cursor(key, token)?;
    let (updated_at, seq) = cursor
        .strip_prefix(AGENT_CONTEXT_PAGE_TOKEN_PREFIX)?
        .split_once(':')?;
    Some((updated_at.parse().ok()?, seq.parse().ok()?))
}

/// How many entries one page holds: the caller's `maxResults`, or the member's own
/// documented default when the caller names none, clamped into the modelled range.
///
/// The boundary walk already refuses a `maxResults` outside `@range(1..100)` before
/// a handler runs, so the clamp is defensive: a page size of zero would be a silent
/// dead end.
pub fn page_size(requested: Option<i32>) -> usize {
    let size = requested
        .unwrap_or(DEFAULT_MAX_RESULTS)
        .clamp(1, MAX_RESULTS_CEILING);
    usize::try_from(size).unwrap_or(1)
}

/// A caller-supplied tag map as the store holds it: ordered by key, so two reads of
/// one resource report tags in the same order.
pub fn sorted_tags(tags: Option<HashMap<String, String>>) -> BTreeMap<String, String> {
    tags.unwrap_or_default().into_iter().collect()
}

/// How many of `tags` are USER tags — the ones the per-resource quota counts, which
/// `tags`' doc defines by excluding the reserved `aws:` key prefix.
pub fn user_tag_count(tags: &BTreeMap<String, String>) -> usize {
    tags.keys()
        .filter(|key| !key.starts_with(AWS_TAG_KEY_PREFIX))
        .count()
}

/// A description as the store holds it — `description`'s doc: "An empty string is
/// the same as none."
pub fn stored_description(description: Option<String>) -> Option<String> {
    description.filter(|text| !text.is_empty())
}

/// The agent context's encryption settings. The API takes no encryption member, so
/// a created agent context is encrypted with an AWS owned key, which
/// `EncryptionMode.AWS_OWNED` names and whose `keyArn` is "Absent for AWS_OWNED".
pub fn aws_owned_encryption() -> EncryptionConfig {
    EncryptionConfig {
        encryption_mode: ENCRYPTION_MODE_AWS_OWNED.to_string(),
        key_arn: None,
    }
}

/// The entity resolution settings a request's config is stored as.
///
/// `EntityResolutionConfig.status`: "A resource that has never set it reads
/// ENABLED", and `entityResolutionConfig`'s doc on CreateAgentContext: "When the
/// config or its status is absent, status reads ENABLED."
pub fn stored_entity_resolution_config(
    requested: Option<EntityResolutionConfig>,
) -> EntityResolutionConfig {
    EntityResolutionConfig {
        status: requested
            .and_then(|config| config.status)
            .filter(|status| !status.is_empty())
            .or_else(|| Some(STATUS_ENABLED.to_string())),
    }
}

/// The trace analysis settings a request's config is stored as.
///
/// `TraceAnalysisConfig.status`: "Defaults to ENABLED when you set
/// traceAnalysisConfig on CreateAgentContext … An agent context that has never set
/// it reads ENABLED when it has a traceAnalysisRole, and DISABLED otherwise", and
/// `includeContextAgentTraces`: "An agent context that has never set it reads
/// ENABLED."
pub fn stored_trace_analysis_config(
    requested: Option<TraceAnalysisConfig>,
) -> TraceAnalysisConfig {
    let requested = requested.unwrap_or_default();
    let role = requested
        .trace_analysis_role
        .filter(|role| !role.is_empty());
    let status = requested
        .status
        .filter(|status| !status.is_empty())
        .unwrap_or_else(|| {
            if role.is_some() {
                STATUS_ENABLED.to_string()
            } else {
                STATUS_DISABLED.to_string()
            }
        });
    TraceAnalysisConfig {
        status: Some(status),
        trace_analysis_role: role,
        include_context_agent_traces: Some(
            requested
                .include_context_agent_traces
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| STATUS_ENABLED.to_string()),
        ),
    }
}

/// The effective sync schedule of a connection of `connection_type`.
///
/// `syncSchedule`'s output doc: "Present for DATABRICKS and SNOWFLAKE connections
/// (DAILY if you didn't specify one). Absent for GLUE_DATA_CATALOG and
/// BEDROCK_KNOWLEDGE_BASE connections, which are event-driven."
pub fn effective_sync_schedule(
    connection_type: &str,
    requested: Option<SyncSchedule>,
) -> Option<SyncSchedule> {
    if !syncs_on_a_schedule(connection_type) {
        return None;
    }
    Some(requested.unwrap_or_else(|| {
        SyncSchedule::Frequency(DEFAULT_SYNC_FREQUENCY.to_string())
    }))
}

/// Whether a connection of this type re-syncs on a schedule at all: the two
/// event-driven types "have no sync job".
pub fn syncs_on_a_schedule(connection_type: &str) -> bool {
    connection_type != CONNECTION_TYPE_GLUE_DATA_CATALOG
        && connection_type != CONNECTION_TYPE_BEDROCK_KNOWLEDGE_BASE
}

/// Why catalog synchronization cannot publish `schedule`, or `None` when it can.
///
/// From `SyncSchedule`'s own members: WEEKLY and MONTHLY are "Not supported … but
/// publishing the connection with this value returns ValidationException", and
/// `cronExpression` is "Not supported. Catalog synchronization doesn't support cron
/// schedules, so publishing a connection with this member returns
/// ValidationException."
pub fn unpublishable_sync_schedule(schedule: &SyncSchedule) -> Option<String> {
    match schedule {
        SyncSchedule::Frequency(frequency) => (!PUBLISHABLE_SYNC_FREQUENCIES
            .contains(&frequency.as_str()))
        .then(|| {
            format!(
                "Catalog synchronization does not support the {frequency} sync frequency. \
                 Specify one of {}.",
                PUBLISHABLE_SYNC_FREQUENCIES.join(", ")
            )
        }),
        SyncSchedule::cronExpression(_) => Some(
            "Catalog synchronization does not support cron schedules. Use \
             syncSchedule.frequency instead."
                .to_string(),
        ),
    }
}

/// Why a requested workforce sign-in config cannot be applied, or `None` when it
/// can.
///
/// `WorkforceSignInConfig.status`' doc: "ENABLED requires a `signInUrl`, supplied in
/// the same request or already stored on the resource", and `signInUrl`'s: "It
/// cannot be sent together with `status` DISABLED in the same request."
pub fn workforce_sign_in_rejection(
    requested: &WorkforceSignInConfig,
    stored_sign_in_url: Option<&str>,
) -> Option<String> {
    let requested_url = requested
        .sign_in_url
        .as_deref()
        .filter(|url| !url.is_empty());
    match requested.status.as_deref() {
        Some(STATUS_ENABLED) if requested_url.is_none() && stored_sign_in_url.is_none() => {
            Some("workforceSignInConfig.status ENABLED requires a signInUrl, in this request or already stored on the agent context.".to_string())
        }
        Some(STATUS_DISABLED) if requested_url.is_some() => Some(
            "workforceSignInConfig.signInUrl cannot be sent together with status DISABLED."
                .to_string(),
        ),
        _ => None,
    }
}

/// Why a requested trace analysis config cannot be applied, or `None` when it can.
///
/// `TraceAnalysisConfig.traceAnalysisRole`'s doc: "Required to set `status` to
/// `ENABLED`. You can't set it while `status` is `DISABLED`."
pub fn trace_analysis_rejection(
    requested: &TraceAnalysisConfig,
    stored_role: Option<&str>,
) -> Option<String> {
    let requested_role = requested
        .trace_analysis_role
        .as_deref()
        .filter(|role| !role.is_empty());
    match requested.status.as_deref() {
        Some(STATUS_ENABLED) if requested_role.is_none() && stored_role.is_none() => {
            Some("traceAnalysisConfig.status ENABLED requires a traceAnalysisRole, in this request or already stored on the agent context.".to_string())
        }
        Some(STATUS_DISABLED) if requested_role.is_some() => Some(
            "traceAnalysisConfig.traceAnalysisRole cannot be set while status is DISABLED."
                .to_string(),
        ),
        _ => None,
    }
}

/// The workforce sign-in settings after an update merges `requested` into `stored`.
///
/// `WorkforceSignInConfig`'s doc: "On `UpdateAgentContext`, AWS Context merges the
/// members that you send into the stored settings. Setting `status` to DISABLED
/// clears them", and `signInUrl`'s: "Sent alone, it replaces the stored URL and
/// turns sign-in ENABLED."
pub fn merged_workforce_sign_in_config(
    stored: &WorkforceSignInConfig,
    requested: WorkforceSignInConfig,
) -> WorkforceSignInConfig {
    if requested.status.as_deref() == Some(STATUS_DISABLED) {
        return WorkforceSignInConfig::default();
    }
    WorkforceSignInConfig {
        status: None,
        sign_in_url: requested
            .sign_in_url
            .filter(|url| !url.is_empty())
            .or_else(|| stored.sign_in_url.clone()),
    }
}

/// The trace analysis settings after an update merges `requested` into `stored`:
/// "an absent member leaves its stored value unchanged", while "Setting it to
/// DISABLED removes the role".
pub fn merged_trace_analysis_config(
    stored: &TraceAnalysisConfig,
    requested: TraceAnalysisConfig,
) -> TraceAnalysisConfig {
    let status = requested
        .status
        .filter(|status| !status.is_empty())
        .or_else(|| stored.status.clone());
    let role = if status.as_deref() == Some(STATUS_DISABLED) {
        None
    } else {
        requested
            .trace_analysis_role
            .filter(|role| !role.is_empty())
            .or_else(|| stored.trace_analysis_role.clone())
    };
    TraceAnalysisConfig {
        status,
        trace_analysis_role: role,
        include_context_agent_traces: requested
            .include_context_agent_traces
            .filter(|value| !value.is_empty())
            .or_else(|| stored.include_context_agent_traces.clone()),
    }
}

/// The entity resolution settings after an update merges `requested` into `stored`
/// ("Merged member-wise on Update").
pub fn merged_entity_resolution_config(
    stored: &EntityResolutionConfig,
    requested: EntityResolutionConfig,
) -> EntityResolutionConfig {
    EntityResolutionConfig {
        status: requested
            .status
            .filter(|status| !status.is_empty())
            .or_else(|| stored.status.clone()),
    }
}

/// A canonical rendering of a value a `clientToken` fingerprint covers.
///
/// The fingerprint decides whether a retry carrying a remembered token is the SAME
/// request, so it has to be stable for one request and differ for another. Each
/// member is rendered through `Debug`, which for these shapes walks only
/// structures, lists, options and strings — no map, so no iteration order to
/// disagree about. Tag maps reach it already ordered by key.
pub fn fingerprint_part(label: &str, value: &impl std::fmt::Debug) -> String {
    format!("{label}={value:?};")
}

/// The same rendering for a list whose ORDER is not significant, which the model
/// says of `trustedIdentitySources` ("Order is not significant … a list with the
/// stored entries in another order changes nothing").
pub fn unordered_fingerprint_part(label: &str, values: &[impl std::fmt::Debug]) -> String {
    let mut rendered: Vec<String> = values.iter().map(|value| format!("{value:?}")).collect();
    rendered.sort();
    format!("{label}=[{}];", rendered.join(","))
}

/// The display noun an error uses for a resource of `resource_type`, so the message
/// reads as a sentence while `resourceType` carries the modelled enum value.
fn resource_noun(resource_type: &str) -> &'static str {
    match resource_type {
        RESOURCE_TYPE_CONNECTION => "Connection",
        RESOURCE_TYPE_CURATION_POLICY => "Curation policy",
        _ => "Agent context",
    }
}

/// The modelled 404 for a resource this account does not hold, carrying the
/// identifier the caller sent and the resource type it addressed.
pub fn not_found(resource_type: &str, identifier: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: format!(
            "{} {identifier} not found.",
            resource_noun(resource_type)
        ),
        resource_id: Some(identifier.to_string()),
        resource_type: Some(resource_type.to_string()),
    }
}

/// The modelled 409 for a request the addressed resource's current state refuses.
pub fn conflict(
    resource_type: &str,
    resource_id: &str,
    message: String,
) -> ConflictException {
    ConflictException {
        message,
        resource_id: Some(resource_id.to_string()),
        resource_type: Some(resource_type.to_string()),
    }
}

/// The modelled 400 for one request member the service refuses, with the member
/// named in `fieldList` as `ValidationException.reason`'s `fieldValidationFailed`
/// requires ("One or more fields failed validation. `fieldList` describes them").
pub fn field_validation(field: &str, message: impl Into<String>) -> ValidationException {
    let message = message.into();
    ValidationException {
        message: message.clone(),
        reason: VALIDATION_REASON_FIELD.to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: field.to_string(),
            message,
        }]),
    }
}

/// The modelled 402 for a request that would carry more user tags than one resource
/// may hold.
pub fn user_tag_quota_exceeded(requested: usize) -> ServiceQuotaExceededException {
    ServiceQuotaExceededException {
        message: format!(
            "The request specifies {requested} user tags, which exceeds the quota of \
             {MAX_USER_TAGS} user tags per resource."
        ),
        quota_code: Some(USER_TAGS_QUOTA_CODE.to_string()),
        service_code: Some(SERVICE_CODE.to_string()),
        resource_id: None,
        resource_type: None,
    }
}

/// The modelled 402 for a create that would grow a store past the ceiling this
/// emulator holds it at.
pub fn store_full(resource_type: &str, ceiling: usize) -> ServiceQuotaExceededException {
    ServiceQuotaExceededException {
        message: format!(
            "This account already holds the maximum of {ceiling} {resource_type} resources in \
             this Region."
        ),
        quota_code: Some(format!("{resource_type}-per-region")),
        service_code: Some(SERVICE_CODE.to_string()),
        resource_id: None,
        resource_type: Some(resource_type.to_string()),
    }
}

/// Project a stored connection into one of the output shapes that report the whole
/// resource.
///
/// `CreateConnection` and `GetConnection` each generate their OWN output struct from
/// the model, and the model gives both the same fourteen members — so the projection
/// is written once here and instantiated with the shape the calling operation
/// answers in, rather than copied where the copies could drift.
#[macro_export]
macro_rules! connection_output {
    ($shape:ident, $record:expr) => {{
        let record: &$crate::state::StoredConnection = $record;
        $shape {
            id: record.id.clone(),
            arn: record.arn.clone(),
            name: record.name.clone(),
            data_source: record.data_source.clone(),
            scope: record.scope.clone(),
            access_config: record.access_config.clone(),
            sync_schedule: record.sync_schedule.clone(),
            ingestion_config: Some(record.ingestion_config.clone()),
            glue_connection_mappings: record.reported_glue_connection_mappings(),
            status: record.status.clone(),
            failure: record.failure.clone(),
            sub_status: record.sub_status.clone(),
            created_at: $crate::state::timestamp(record.created_at),
            updated_at: $crate::state::timestamp(record.updated_at),
        }
    }};
}

/// Project a stored agent context into one of the output shapes that report the
/// whole resource.
///
/// `CreateAgentContext`, `GetAgentContext` and `UpdateAgentContext` each generate
/// their OWN output struct from the model, and the model gives all three the same
/// fourteen members — so the projection is written once here and instantiated with
/// the shape the calling operation answers in, rather than copied three times where
/// the copies could drift.
#[macro_export]
macro_rules! agent_context_output {
    ($shape:ident, $record:expr, $endpoint:expr) => {{
        let record: &$crate::state::StoredAgentContext = $record;
        $shape {
            id: record.id.clone(),
            arn: record.arn.clone(),
            name: record.name.clone(),
            description: record.description.clone(),
            status: record.status.clone(),
            created_at: $crate::state::timestamp(record.created_at),
            updated_at: $crate::state::timestamp(record.updated_at),
            connection_mappings: record.reported_connection_mappings(),
            encryption_config: record.encryption_config.clone(),
            trace_analysis_config: Some(record.trace_analysis_config.clone()),
            workforce_sign_in_config: Some(record.reported_workforce_sign_in_config()),
            entity_resolution_config: Some(record.entity_resolution_config.clone()),
            mcp_server_url: record.mcp_server_url($endpoint),
            trusted_identity_sources: record.reported_trusted_identity_sources(),
        }
    }};
}
