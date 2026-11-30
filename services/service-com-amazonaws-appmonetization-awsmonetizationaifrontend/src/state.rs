// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-appmonetization-awsmonetizationaifrontend
//! service, plus the helpers its handlers share.
//!
//! The store holds the apps a caller created. Every app owns TWO offerings — the
//! draft a caller edits and the published one customers see — and a plan lives on
//! one of them, so a plan's `stage` is derived from the offering it was read out of
//! rather than stored twice. `PublishDraft` replaces the published offering with a
//! clone of the draft; `ArchivePlan` takes a plan off the draft, which the next
//! publish then carries over.
//!
//! The helpers here are the ones more than one handler needs: identifier minting,
//! ARN building, the stage a read resolves against, the idempotent replay of a
//! create, the opaque page token the paginated listings hand out, and the modelled
//! refusals, so no two handlers word the same refusal differently.

use std::collections::{BTreeMap, HashMap};
use std::ops::Bound;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use ::aws_smithy_schema_server::{envelope, Violation, ViolationKind};
use ::aws_smithy_types::DateTime;
use ::service_common::page_tokens::PageTokenKey;
use ::sha2::{Digest, Sha256};

use crate::ops::types::{
    App, AppQuotaConfig, ConflictException, CostTrackingConfiguration,
    IdempotencyConflictException, InternalServerException, MetricDefinition, Plan, PlanDefinition,
    ResourceNotFoundException, ServiceQuotaExceededException, ValidationException,
    ValidationExceptionField, PLAN_STAGE_VALUES,
};

/// The service's SigV4 signing name, and so the ARN service segment.
pub const SERVICE: &str = "appmonetization";

/// The region an ARN carries when the request is unsigned, so no SigV4 credential
/// scope names one. Matches the region the emulator's generated shared config sets.
pub const DEFAULT_REGION: &str = "us-east-1";

/// The `AppStatus` of an app that is usable — one of the model's `AppStatus` values,
/// enumerated by `crate::ops::types::APP_STATUS_VALUES` (the test suite pins that
/// this constant is still a member of that set, so the two cannot drift). An app is
/// in it from the moment `CreateApp` answers: the model gives the status no
/// non-terminal value a creation would pass through.
pub const APP_STATUS_ACTIVE: &str = "ACTIVE";

/// The `AppStatus` of an app `DeleteApp` has removed, from the same value set.
pub const APP_STATUS_DELETED: &str = "DELETED";

/// `ResourceType` of an app, as `ResourceNotFoundException` / `ConflictException`
/// report it. The member's own documentation names this spelling ("for example,
/// \"App\" or \"Plan\"").
pub const RESOURCE_TYPE_APP: &str = "App";

/// `ResourceType` of a plan; see [`RESOURCE_TYPE_APP`].
pub const RESOURCE_TYPE_PLAN: &str = "Plan";

/// The `RequestScope` naming an app's live (production) environment, in the model's
/// own spelling (`smithy_query(query="shape", shape="RequestScope")` -> values
/// `["sandbox", "live"]`).
pub const SCOPE_LIVE: &str = "live";

/// The `RequestScope` naming an app's isolated test environment; see [`SCOPE_LIVE`].
pub const SCOPE_SANDBOX: &str = "sandbox";

/// The model's `RequestScope` values IN THE ORDER THE MODEL DECLARES THEM.
///
/// `crate::ops::types::REQUEST_SCOPE_VALUES` is the generated catalog and is the set
/// this service CHECKS against; it is sorted, so it cannot state the set in the
/// model's own order, which is the order a refusal quotes it in. The test suite pins
/// that the two hold the same values, so this cannot drift from the model.
pub const REQUEST_SCOPE_VALUES_IN_MODEL_ORDER: &[&str] = &[SCOPE_SANDBOX, SCOPE_LIVE];

/// The modelled maximum of `MaxResults` (`@range(min: 1, max: 100)` on
/// `com.amazonaws.appmonetization#MaxResults`), which is also the page bound when the
/// caller names no smaller one, so an unpaginated caller sees as much as one page can
/// carry. It is the bound of the output list as well (`plans` is `@length(max: 100)`).
pub const MAX_PAGE_SIZE: i32 = 100;

/// The query parameter `ListPlans` and `GetPlan` bind their `stage` member to
/// (`smithy_query(query="operation", operation="ListPlans")` reports
/// `"httpQuery": "stage"`), and so also the member path a refusal of it states — the
/// boundary walk spells a member path in lowerCamel.
pub const STAGE_QUERY: &str = "stage";

/// The query parameter the `scope` member is bound to; see [`STAGE_QUERY`].
pub const SCOPE_QUERY: &str = "scope";

/// The `nextToken` member of a paginated listing, as a refusal of it names it.
pub const NEXT_TOKEN_QUERY: &str = "nextToken";

/// The header the `identifier` member of `GetApp` / `DeleteApp` is bound to
/// (`smithy_query(query="operation", operation="GetApp")` reports
/// `"httpHeader": "x-amz-monetization-resource-arn"`).
pub const RESOURCE_ARN_HEADER: &str = "x-amz-monetization-resource-arn";

/// Which offering a read resolves against.
///
/// The model's `PlanStage`: `DRAFT` is "the latest authored draft", `PUBLISHED` is
/// "the published offering customers see". Held as a type rather than as the wire
/// string so a lookup cannot be handed a value the model does not admit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// The draft offering a caller edits, where a created plan lands.
    Draft,
    /// The offering `PublishDraft` last published.
    Published,
}

impl Stage {
    /// This stage as the `PlanStage` member carries it on the wire.
    pub fn wire(self) -> &'static str {
        match self {
            Self::Draft => "DRAFT",
            Self::Published => "PUBLISHED",
        }
    }

    /// The stage `value` names, or `None` for a value outside the model's
    /// `PlanStage`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "DRAFT" => Some(Self::Draft),
            "PUBLISHED" => Some(Self::Published),
            _ => None,
        }
    }
}

/// The offering a read of `stage` under `scope` resolves against.
///
/// The `stage` member decides it when the request carries one. Absent, the
/// environment decides: the member's own documentation states "Absent: PUBLISHED
/// when scope=live, DRAFT when scope=sandbox", which is the rule both `ListPlans`
/// and `GetPlan` document for it.
///
/// `Err` is the modelled 400 for a value outside the enum the member targets, worded
/// as the boundary walk words a constraint failure, so a caller sees one sentence for
/// a bad enum value wherever it is checked.
pub fn resolve_stage(stage: Option<&str>, scope: &str) -> Result<Stage, ValidationException> {
    if let Some(stage) = stage {
        return Stage::parse(stage)
            .ok_or_else(|| value_not_in_enum(STAGE_QUERY, stage, PLAN_STAGE_VALUES));
    }
    match scope {
        SCOPE_LIVE => Ok(Stage::Published),
        SCOPE_SANDBOX => Ok(Stage::Draft),
        other => Err(value_not_in_enum(
            SCOPE_QUERY,
            other,
            REQUEST_SCOPE_VALUES_IN_MODEL_ORDER,
        )),
    }
}

/// One stored app: its own attributes, plus the two offerings it owns.
#[derive(Debug, Clone)]
pub struct AppRecord {
    pub app_id: String,
    pub name: String,
    pub description: Option<String>,
    /// One of the model's `AppStatus` values — [`APP_STATUS_ACTIVE`] for every app
    /// in the store, since a deleted one is removed from it.
    pub status: String,
    pub created_at: DateTime,
    pub arn: String,
    pub tags: HashMap<String, String>,
    pub cost_tracking: Option<CostTrackingConfiguration>,
    /// The latest authored configuration: where `CreatePlan` puts a plan.
    pub draft: Offering,
    /// What `PublishDraft` last published, which is what customers see.
    pub published: Offering,
}

impl AppRecord {
    /// The offering `stage` names.
    pub fn offering(&self, stage: Stage) -> &Offering {
        match stage {
            Stage::Draft => &self.draft,
            Stage::Published => &self.published,
        }
    }

    /// This record as the modelled `App` every operation that reports one answers
    /// with.
    pub fn app(&self) -> App {
        App {
            app_id: self.app_id.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            status: self.status.clone(),
            created_at: Some(self.created_at),
            arn: Some(self.arn.clone()),
        }
    }
}

/// One offering of an app: the plans and metrics that configuration holds.
///
/// Keyed by identifier in a [`BTreeMap`], so a listing walks the plans in one stable
/// order and a page token can name the last key it returned rather than an index into
/// a collection that may have changed.
#[derive(Debug, Clone, Default)]
pub struct Offering {
    pub plans: BTreeMap<String, PlanRecord>,
    pub metrics: BTreeMap<String, MetricRecord>,
}

impl Offering {
    /// Whether this offering configures anything at all. `DeleteApp` refuses while
    /// the PUBLISHED offering does.
    pub fn is_empty(&self) -> bool {
        self.plans.is_empty() && self.metrics.is_empty()
    }
}

/// One stored plan. `stage` is NOT a field: it is derived from the [`Offering`] the
/// plan was read out of, so publishing cannot leave a plan disagreeing with where it
/// lives.
#[derive(Debug, Clone)]
pub struct PlanRecord {
    pub app_id: String,
    pub plan_id: String,
    pub definition: PlanDefinition,
    pub created_at: DateTime,
    pub updated_at: DateTime,
    pub arn: String,
    pub tags: HashMap<String, String>,
}

impl PlanRecord {
    /// This record as the modelled `Plan`, read out of the offering `stage` names —
    /// which is what `Plan$stage` reports ("The offering stage the plan was read
    /// from").
    pub fn plan(&self, stage: Stage) -> Plan {
        Plan {
            app_id: self.app_id.clone(),
            plan_id: self.plan_id.clone(),
            definition: self.definition.clone(),
            stage: Some(stage.wire().to_string()),
            created_at: Some(self.created_at),
            updated_at: Some(self.updated_at),
            arn: Some(self.arn.clone()),
        }
    }
}

/// One stored billing metric. Like a plan, it belongs to the offering that holds it.
#[derive(Debug, Clone)]
pub struct MetricRecord {
    pub app_id: String,
    pub metric_id: String,
    pub name: String,
    pub description: String,
    pub event_type: String,
    pub unit_name: String,
    pub definition: MetricDefinition,
    pub arn: String,
    pub tags: HashMap<String, String>,
}

/// What one create carried out, kept under the `clientToken` that create was sent
/// with so a repeated request answers with the same resource instead of making
/// another.
#[derive(Debug, Clone)]
pub struct IdempotentCreate {
    /// The app the create made, or the app the created plan belongs to.
    pub app_id: String,
    /// The plan the create made, for a create that made one.
    pub plan_id: Option<String>,
    /// The request the token was first sent with, as [`request_fingerprint`] renders
    /// it. The same token with a different request is the modelled
    /// `IdempotencyConflictException`.
    pub fingerprint: String,
}

/// What a create should do about the `clientToken` it was sent with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Replay {
    /// No token, or a token this store has not served: carry the create out.
    New,
    /// The token named this same request: answer with what the original call
    /// created.
    Replayed {
        app_id: String,
        plan_id: Option<String>,
    },
}

/// `CreateApp`'s namespace for a `clientToken`, so one token value used on two
/// operations names two independent creates.
pub const CREATE_APP: &str = "CreateApp";

/// `CreatePlan`'s namespace for a `clientToken`; see [`CREATE_APP`].
pub const CREATE_PLAN: &str = "CreatePlan";

/// Per-service state for com-amazonaws-appmonetization-awsmonetizationaifrontend. A
/// handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsAppmonetizationAwsmonetizationaifrontendState {
    /// Every app in the store, by `appId`.
    pub apps: HashMap<String, AppRecord>,
    /// What each `clientToken` already created, by [`idempotency_key`]. An entry is
    /// kept only while the resource it created is still in the store, which is what
    /// keeps the map bounded by the apps and plans the store holds.
    pub idempotency: HashMap<String, IdempotentCreate>,
    /// The secret this store's page tokens are authenticated under, so a paginated
    /// listing can tell a token it issued from one a caller assembled.
    pub page_tokens: PageTokenKey,
}

impl ComAmazonawsAppmonetizationAwsmonetizationaifrontendState {
    /// The app `app_id` names, or the modelled 404.
    pub fn app(&self, app_id: &str) -> Result<&AppRecord, ResourceNotFoundException> {
        self.apps
            .get(app_id)
            .ok_or_else(|| app_not_found(app_id))
    }

    /// The app `app_id` names, for a call that is about to change it.
    pub fn app_mut(&mut self, app_id: &str) -> Result<&mut AppRecord, ResourceNotFoundException> {
        self.apps
            .get_mut(app_id)
            .ok_or_else(|| app_not_found(app_id))
    }

    /// What the create sent with `client_token` already did: [`Replay::New`] when
    /// nothing has, [`Replay::Replayed`] when the same request already ran, and the
    /// modelled 409 when the token arrives with a DIFFERENT request.
    ///
    /// Takes `&mut self` because it first drops the records whose resource has since
    /// left the store: a token cannot replay to a resource that is no longer there,
    /// and dropping it is what bounds the map.
    pub fn replay(
        &mut self,
        operation: &str,
        client_token: Option<&str>,
        fingerprint: &str,
    ) -> Result<Replay, IdempotencyConflictException> {
        self.prune_idempotency();
        let Some(client_token) = client_token else {
            return Ok(Replay::New);
        };
        let Some(record) = self.idempotency.get(&idempotency_key(operation, client_token)) else {
            return Ok(Replay::New);
        };
        if record.fingerprint != fingerprint {
            return Err(idempotency_conflict());
        }
        Ok(Replay::Replayed {
            app_id: record.app_id.clone(),
            plan_id: record.plan_id.clone(),
        })
    }

    /// Remember that the create sent with `client_token` produced this resource, so
    /// a repeated request answers with it.
    pub fn record_create(
        &mut self,
        operation: &str,
        client_token: Option<&str>,
        fingerprint: &str,
        app_id: &str,
        plan_id: Option<&str>,
    ) {
        let Some(client_token) = client_token else {
            return;
        };
        self.idempotency.insert(
            idempotency_key(operation, client_token),
            IdempotentCreate {
                app_id: app_id.to_string(),
                plan_id: plan_id.map(str::to_string),
                fingerprint: fingerprint.to_string(),
            },
        );
    }

    /// Drop every idempotency record whose resource has left the store.
    pub fn prune_idempotency(&mut self) {
        let apps = &self.apps;
        self.idempotency
            .retain(|_, record| created_resource_exists(apps, record));
    }
}

/// Whether the resource a remembered create made is still in the store.
fn created_resource_exists(
    apps: &HashMap<String, AppRecord>,
    record: &IdempotentCreate,
) -> bool {
    let Some(app) = apps.get(&record.app_id) else {
        return false;
    };
    match &record.plan_id {
        None => true,
        Some(plan_id) => {
            app.draft.plans.contains_key(plan_id) || app.published.plans.contains_key(plan_id)
        }
    }
}

/// The key a remembered create is held under: the operation that made it, then the
/// token it was sent with. `ClientToken` is `@pattern ^[!-~]+$`, so a token cannot
/// carry the separator and the two halves stay unambiguous.
pub fn idempotency_key(operation: &str, client_token: &str) -> String {
    format!("{operation}\u{1f}{client_token}")
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsAppmonetizationAwsmonetizationaifrontendState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsAppmonetizationAwsmonetizationaifrontendState>)
}

// ---------------------------------------------------------------------------
// Store bounds
//
// An app and a plan are created by a caller and reclaimed only by an explicit
// DeleteApp or ArchivePlan, so each growth site carries a cap and nothing
// caller-sized reaches the store unchecked. Everything else a record holds is
// already bounded by the model: an app's name at 128 characters and its description
// at 1024, a tag map at 50 entries of 128/256 characters, a plan's included quotas
// at 100 entries. The VALUES below are this emulator's resource guards, set well
// above any realistic use, because the model publishes no quota for either.
// ---------------------------------------------------------------------------

/// The most apps the store holds.
pub const MAX_APPS: usize = 200;

/// The most plans one app's draft offering holds. The published offering is a clone
/// of the draft, so this bounds both.
pub const MAX_PLANS_PER_APP: usize = 100;

// ---------------------------------------------------------------------------
// Identifiers, ARNs and the clock
// ---------------------------------------------------------------------------

/// A process-monotonic sequence number, so no two identifiers minted in one run
/// digest the same bytes.
static MINT_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Mint a fresh identifier for an app or a plan.
///
/// Returns 32 lowercase hexadecimal characters, which satisfies `AppId`
/// (`^[A-Za-z0-9_-]+$`, 1..64) and `PlanId` (`^[a-z0-9-]+$`, 1..64) alike.
///
/// The digest covers a process-monotonic sequence number, the wall clock and
/// `RandomState`'s OS-seeded key, so an identifier is unique within a run — the
/// sequence number never repeats — and unguessable between runs. Nothing about the
/// request feeds it: `Plan$planId`'s own documentation says the service generates the
/// value and a caller must treat it as opaque, so it must not be derivable from the
/// caller's input.
pub fn mint_id() -> String {
    use std::hash::{BuildHasher, RandomState};

    let sequence = MINT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0_u128, |since| since.as_nanos());
    let entropy = RandomState::new().hash_one(sequence);

    let mut digest = Sha256::new();
    digest.update(sequence.to_be_bytes());
    digest.update(nanos.to_be_bytes());
    digest.update(entropy.to_be_bytes());
    ::hex::encode(&digest.finalize()[..16])
}

/// The region to stamp into an ARN: the one the request's SigV4 credential scope
/// names, else [`DEFAULT_REGION`] for an unsigned request.
pub fn request_region(ctx: &smithy_server_runtime::OperationContext<'_>) -> String {
    ::emulator_server::sigv4_credential_scope(&ctx.parts().headers)
        .map_or_else(|| DEFAULT_REGION.to_string(), |scope| scope.region)
}

/// `arn:aws:appmonetization:<region>:<account>:apps/<app_id>`.
pub fn app_arn(region: &str, app_id: &str) -> String {
    ::engine::emulator_arn(SERVICE, region, &format!("apps/{app_id}"))
}

/// `arn:aws:appmonetization:<region>:<account>:apps/<app_id>/plans/<plan_id>`.
pub fn plan_arn(region: &str, app_id: &str, plan_id: &str) -> String {
    ::engine::emulator_arn(
        SERVICE,
        region,
        &format!("apps/{app_id}/plans/{plan_id}"),
    )
}

/// The resource segment an app ARN carries ahead of the app's own identifier, which
/// is what lets the identifier be read back out of one.
const APP_RESOURCE_PREFIX: &str = ":apps/";

/// The app an `identifier` ARN names, or `None` for a value that names no app.
///
/// `GetApp` and `DeleteApp` take the app by id in the path and, optionally, by ARN in
/// a header, and the member documents that "If you provide both, they must refer to
/// the same app" — so the id inside the ARN is what the two are compared on.
pub fn app_id_in_arn(identifier: &str) -> Option<&str> {
    identifier
        .split_once(APP_RESOURCE_PREFIX)?
        .1
        .split('/')
        .next()
        .filter(|app_id| !app_id.is_empty())
}

/// Now, as the modelled `Timestamp` members carry it.
pub fn now() -> DateTime {
    DateTime::from(SystemTime::now())
}

// ---------------------------------------------------------------------------
// Idempotent replay: what makes two creates the same request
// ---------------------------------------------------------------------------

/// A fingerprint of the request a `clientToken` was first sent with.
///
/// `fields` are the request's own members, each rendered so that an absent member and
/// an empty one differ, and each map rendered in key order so that two renderings of
/// one request agree. The digest is length-prefixed per field, so no two different
/// requests can be read as one concatenation.
fn request_fingerprint(fields: &[String]) -> String {
    let mut digest = Sha256::new();
    for field in fields {
        digest.update((field.len() as u64).to_be_bytes());
        digest.update(field.as_bytes());
    }
    ::hex::encode(digest.finalize())
}

/// A tag map rendered in key order, so the rendering does not depend on the map's
/// iteration order.
fn canonical_tags(tags: Option<&HashMap<String, String>>) -> String {
    let ordered: BTreeMap<&str, &str> = tags
        .into_iter()
        .flatten()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    format!("{ordered:?}")
}

/// A plan's included quotas rendered in metric-id order; see [`canonical_tags`].
fn canonical_quotas(quotas: Option<&HashMap<String, AppQuotaConfig>>) -> String {
    let ordered: BTreeMap<&str, String> = quotas
        .into_iter()
        .flatten()
        .map(|(metric_id, quota)| (metric_id.as_str(), format!("{quota:?}")))
        .collect();
    format!("{ordered:?}")
}

/// The fingerprint of one `CreateApp` request: every member a repeated request would
/// have to repeat for the replay to be the SAME request.
pub fn create_app_fingerprint(
    name: &str,
    description: Option<&str>,
    tags: Option<&HashMap<String, String>>,
    cost_tracking: Option<&CostTrackingConfiguration>,
) -> String {
    request_fingerprint(&[
        format!("{name:?}"),
        format!("{description:?}"),
        canonical_tags(tags),
        format!("{:?}", cost_tracking.map(|tracking| &tracking.role_arn)),
    ])
}

/// The fingerprint of one `CreatePlan` request; see [`create_app_fingerprint`]. The
/// app the plan is created on is part of it, so the same token sent to another app is
/// another request.
pub fn create_plan_fingerprint(
    app_id: &str,
    definition: &PlanDefinition,
    tags: Option<&HashMap<String, String>>,
) -> String {
    request_fingerprint(&[
        format!("{app_id:?}"),
        format!("{:?}", definition.name),
        format!("{:?}", definition.description),
        format!("{:?}", definition.billing_cycle),
        format!(
            "{:?}",
            (
                &definition.subscription_price.currency_code,
                &definition.subscription_price.amount
            )
        ),
        canonical_quotas(definition.included_quotas.as_ref()),
        format!("{:?}", definition.tax_code),
        format!("{:?}", definition.payment_failure_policy),
        canonical_tags(tags),
    ])
}

// ---------------------------------------------------------------------------
// Pagination
// ---------------------------------------------------------------------------

/// The walk a `ListPlans` continuation token belongs to: the app being listed and the
/// offering it is listed from, ahead of the position itself.
///
/// A token continues ONE walk, so a token issued for an app's draft names no position
/// in another app's listing or in its published offering. `AppId` is
/// `^[A-Za-z0-9_-]+$`, so it cannot carry the separator.
pub fn plans_page_scope(app_id: &str, stage: Stage) -> String {
    format!("{app_id}\u{1f}{}\u{1f}", stage.wire())
}

/// The opaque `NextToken` a listing hands back to resume after `plan_id`.
///
/// The position travels inside the token, authenticated under this store's own key,
/// so a value a caller assembled names no position at all. Hexadecimal is this
/// service's spelling for an opaque token: `nextToken` is bound to a QUERY parameter,
/// so the rendering has to survive a URI unchanged.
pub fn encode_page_token(key: &PageTokenKey, scope: &str, plan_id: &str) -> String {
    ::hex::encode(key.mint(&format!("{scope}{plan_id}")))
}

/// The position a `NextToken` of THIS walk resumes after, or `None` for any token this
/// store did not issue for this walk: a value that is not hexadecimal, one too short to
/// carry an authenticator, one whose authenticator does not match the position it
/// travels with, and one issued for another app or another offering.
pub fn decode_page_token(key: &PageTokenKey, scope: &str, token: &str) -> Option<String> {
    key.cursor_of(&::hex::decode(token).ok()?)?
        .strip_prefix(scope)
        .map(str::to_string)
}

/// How many plans one page reports: the `maxResults` the request carries when it
/// carries one, else [`MAX_PAGE_SIZE`].
///
/// The modelled `@range(min: 1, max: 100)` is refused by the boundary validator
/// before any handler runs; the clamp here is what keeps the invariant the paging
/// relies on — a page of at least one entry — so a page can never come back empty
/// while plans remain.
pub fn resolve_page_size(max_results: Option<i32>) -> usize {
    max_results.unwrap_or(MAX_PAGE_SIZE).clamp(1, MAX_PAGE_SIZE) as usize
}

/// One page of an offering's plans: the records to report, and the plan to resume
/// after when more remain.
///
/// The walk is over the offering's own key order, and the resume position is the LAST
/// KEY RETURNED rather than a count, so a plan created or archived between two calls
/// can neither make a page repeat an entry nor skip one.
pub fn page_of_plans<'a>(
    offering: &'a Offering,
    after: Option<&str>,
    size: usize,
) -> (Vec<&'a PlanRecord>, Option<&'a str>) {
    let lower = match after {
        Some(plan_id) => Bound::Excluded(plan_id),
        None => Bound::Unbounded,
    };
    // One past the page is read, so "are there more" is answered by the walk rather
    // than by counting the whole offering.
    let mut page: Vec<&PlanRecord> = offering
        .plans
        .range::<str, _>((lower, Bound::Unbounded))
        .map(|(_, plan)| plan)
        .take(size + 1)
        .collect();
    let more = page.len() > size;
    page.truncate(size);
    let next = more
        .then(|| page.last().map(|plan| plan.plan_id.as_str()))
        .flatten();
    (page, next)
}

// ---------------------------------------------------------------------------
// The modelled refusals
// ---------------------------------------------------------------------------

/// The 500 a handler answers with when the shared engine is not the one this
/// service's store lives in. Never a fresh engine: that would drop the write.
pub fn store_unavailable() -> InternalServerException {
    InternalServerException {
        message: "The appmonetization store is unavailable.".to_string(),
        retry_after_seconds: None,
    }
}

/// The modelled 404 for an `appId` that addresses no stored app.
pub fn app_not_found(app_id: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: format!("App {app_id} does not exist."),
        resource_id: Some(app_id.to_string()),
        resource_type: Some(RESOURCE_TYPE_APP.to_string()),
    }
}

/// The modelled 404 for a `planId` that addresses no plan on the offering the read
/// resolved against. The stage is part of the sentence because a plan absent from one
/// offering may well be present in the other.
pub fn plan_not_found(app_id: &str, plan_id: &str, stage: Stage) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: format!(
            "Plan {plan_id} does not exist in the {} offering of app {app_id}.",
            stage.wire()
        ),
        resource_id: Some(plan_id.to_string()),
        resource_type: Some(RESOURCE_TYPE_PLAN.to_string()),
    }
}

/// The modelled 409 for deleting an app whose published offering still configures
/// something.
///
/// `DeleteApp`'s own documentation states both the condition and the wording: "If the
/// app's published offering still has plans or metrics, the request fails with a
/// `ConflictException`". The app is the one variable part, and travels in the sentence
/// and in the exception's `resourceId` alike.
pub fn published_offering_in_use(app_id: &str) -> ConflictException {
    ConflictException {
        message: format!(
            "The published offering of app {app_id} still has plans or metrics. Archive them and \
             publish the draft offering before deleting the app."
        ),
        resource_id: Some(app_id.to_string()),
        resource_type: Some(RESOURCE_TYPE_APP.to_string()),
    }
}

/// The modelled 409 for a `clientToken` sent with a request that differs from the one
/// it was first sent with.
///
/// The shape's own documentation states the sentence ("The clientToken was reused with
/// a request that differs from the original request. Retry the operation with a new
/// clientToken.") and says the message "Names clientToken as the field at fault"; it
/// has no variable part, and the token is deliberately not echoed.
pub fn idempotency_conflict() -> IdempotencyConflictException {
    IdempotencyConflictException {
        message: "The clientToken was reused with a request that differs from the original \
                  request. Retry the operation with a new clientToken."
            .to_string(),
    }
}

/// The modelled 402 for a create that would take the store past [`MAX_APPS`].
pub fn app_quota_exceeded() -> ServiceQuotaExceededException {
    ServiceQuotaExceededException {
        message: format!("The quota of {MAX_APPS} apps per account has been reached."),
        resource_id: None,
        resource_type: Some(RESOURCE_TYPE_APP.to_string()),
        service_code: Some(SERVICE.to_string()),
        quota_code: None,
    }
}

/// The modelled 402 for a create that would take an app past [`MAX_PLANS_PER_APP`].
pub fn plan_quota_exceeded(app_id: &str) -> ServiceQuotaExceededException {
    ServiceQuotaExceededException {
        message: format!(
            "The quota of {MAX_PLANS_PER_APP} plans per app has been reached for app {app_id}."
        ),
        resource_id: Some(app_id.to_string()),
        resource_type: Some(RESOURCE_TYPE_PLAN.to_string()),
        service_code: Some(SERVICE.to_string()),
        quota_code: None,
    }
}

/// `ValidationExceptionReason` for a request whose field values did not hold — one of
/// the model's values, enumerated by
/// `crate::ops::types::VALIDATION_EXCEPTION_REASON_VALUES`. It is the machine-readable
/// half of a refusal, "so callers act without parsing the message".
pub const VALIDATION_FIELD_FAILED: &str = "FIELD_VALIDATION_FAILED";

/// `ValidationExceptionReason` for a value the service cannot read at all, from the
/// same value set.
pub const VALIDATION_CANNOT_PARSE: &str = "CANNOT_PARSE";

/// The modelled 400 for a member whose value is outside the enum it targets.
///
/// Worded the way the framework's own boundary walk words a constraint failure, so one
/// sentence describes a bad enum value wherever it is checked, and the offending value
/// is elided there to a bounded length. `admitted` is the model's own value set in the
/// model's own order.
pub fn value_not_in_enum(member: &str, value: &str, admitted: &[&str]) -> ValidationException {
    let violation = Violation {
        path: member.to_string(),
        kind: ViolationKind::EnumValue(admitted.iter().map(|value| (*value).to_string()).collect()),
        value: Some(elide(value)),
        sensitive: false,
    };
    ValidationException {
        message: envelope(std::slice::from_ref(&violation)).unwrap_or_else(|| violation.message()),
        reason: Some(VALIDATION_FIELD_FAILED.to_string()),
        field_list: Some(vec![ValidationExceptionField {
            name: member.to_string(),
            message: violation.message(),
        }]),
    }
}

/// The modelled 400 for a `nextToken` this store did not issue for the listing
/// replaying it: another store's token, another walk's token, or a value the caller
/// assembled.
///
/// The token is NOT echoed: `NextToken` carries no modelled length, so a sentence
/// quoting it would let a small request produce an arbitrarily large response. The
/// member is named instead, which is what a caller has to act on.
pub fn unissued_page_token() -> ValidationException {
    let message =
        "The nextToken value is not a pagination token this service issued for this listing."
            .to_string();
    ValidationException {
        message: message.clone(),
        reason: Some(VALIDATION_CANNOT_PARSE.to_string()),
        field_list: Some(vec![ValidationExceptionField {
            name: NEXT_TOKEN_QUERY.to_string(),
            message,
        }]),
    }
}

/// The modelled 400 for a request that names one app in its path and another in its
/// `identifier` header: the member documents that "If you provide both, they must
/// refer to the same app".
///
/// Neither value is echoed — the header carries up to 2048 characters — so the
/// sentence states the rule and names the member at fault.
pub fn identifier_names_another_app() -> ValidationException {
    let message = format!(
        "The app named by the {RESOURCE_ARN_HEADER} header and the appId in the request path must \
         refer to the same app."
    );
    ValidationException {
        message: message.clone(),
        reason: Some(VALIDATION_FIELD_FAILED.to_string()),
        field_list: Some(vec![ValidationExceptionField {
            name: "identifier".to_string(),
            message,
        }]),
    }
}

/// The most characters of a caller's value a refusal quotes, matching what the
/// framework's own boundary refusals quote: a caller controls the length, so a
/// sentence interpolating it unelided would amplify a request into a large response.
const MAX_ECHOED_VALUE: usize = 256;

/// `value`, cut to [`MAX_ECHOED_VALUE`] characters on a character boundary.
fn elide(value: &str) -> String {
    match value.char_indices().nth(MAX_ECHOED_VALUE) {
        Some((end, _)) => value[..end].to_string(),
        None => value.to_string(),
    }
}
