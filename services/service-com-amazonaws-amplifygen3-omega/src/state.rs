// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-amplifygen3-omega service.
//!
//! The app is this service's root resource: an app is addressed by its own name, and
//! every environment is addressed by the app that holds it plus its own name
//! (`smithy_query query="operation" operation="GetEnvironment"`), so the store is a map
//! of apps, each holding its own map of environments. Both are `BTreeMap`s, which gives
//! every listing one total order over names and lets a continuation token resume at the
//! name after the last one reported.
//!
//! What a read reports is DERIVED here rather than in each handler, so two operations
//! cannot report one stored app differently.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use ::service_common::page_tokens::{page_cursor, page_token, scope_digest, PageTokenKey};

use crate::ops::types::{
    AppBackend, AppBackendRequest, AppBuildConfig, AppBuildConfigRequest, AppGitHubSource,
    AppGitLabSource, AppSourceConfig, AppSourceConfigRequest, AppWebConfig, AppWebConfigRequest,
    DatabaseConfig, DatabaseConfigRequest, EnvironmentBackend, EnvironmentBackendConfigRequest,
    EnvironmentGitSource, EnvironmentNetworkConfig, EnvironmentNetworkConfigRequest,
    EnvironmentSourceConfig, EnvironmentWebConfig,
    EnvironmentWebConfigRequest, GradualRolloutConfig, WafConfig,
};

/// The ARN namespace and SigV4 signing name of this service (`OPERATIONS.md`, the
/// `aws.api#service` trait), and so the service segment of every ARN it mints.
pub const ARN_SERVICE: &str = "amplifygen3";

/// The region a minted ARN falls back to when the request carries no usable SigV4
/// credential scope — an unsigned, in-process call, say.
pub const DEFAULT_REGION: &str = "us-east-1";

/// `AppEnvironmentType`'s value for the environment an app's production traffic is
/// served from (`smithy_query shape=AppEnvironmentType`).
pub const APP_ENVIRONMENT_TYPE_PRODUCTION: &str = "PRODUCTION";

/// `AppEnvironmentType`'s value for the environment an app's pull requests are previewed
/// in.
pub const APP_ENVIRONMENT_TYPE_PREVIEW: &str = "PREVIEW";

/// Both values of `AppEnvironmentType`, which `DefaultEnvironmentsConfiguration` carries
/// one entry for each of: "The settings for the Production and Preview environments that
/// Amplify creates for the app. Specify one entry for each environment."
pub const APP_ENVIRONMENT_TYPES: &[&str] =
    &[APP_ENVIRONMENT_TYPE_PRODUCTION, APP_ENVIRONMENT_TYPE_PREVIEW];

/// `EnvironmentType`'s value for an environment a caller created with
/// `CreateEnvironment` (`smithy_query shape=EnvironmentType`).
pub const ENVIRONMENT_TYPE_CUSTOM: &str = "CUSTOM";

/// `BackendStatus`'s value while an app's backend is still being created
/// (`smithy_query shape=BackendStatus`).
pub const BACKEND_STATUS_CREATING: &str = "CREATING";

/// `BackendStatus`'s value once the app's backend can be deployed to.
pub const BACKEND_STATUS_READY: &str = "READY";

/// `EnvironmentRolePermissionMode`'s value an environment's role takes when the request
/// names none: "The permission mode for the environment's IAM role. The default is
/// SCOPED." (`smithy_query shape=EnvironmentPermissionsConfigRequest`,
/// member `PermissionMode`).
pub const DEFAULT_PERMISSION_MODE: &str = "SCOPED";

/// The migrations directory an app's backend takes when the request names none or names
/// the empty string: "The directory that contains the migration files, relative to the
/// root of the source. The default is migrations. Specify an empty string to reset to
/// the default." (`smithy_query shape=AppBackendRequest`, member
/// `MigrationsDirectory`).
pub const DEFAULT_MIGRATIONS_DIRECTORY: &str = "migrations";

/// The install command an app's build settings take when the request names none.
///
/// `AppBuildConfigRequest` leaves every command optional while `AppBuildConfig` makes
/// `InstallCommand`, `BuildCommand` and `OutputDirectory` `@required`, so an app always
/// HAS build settings and a request that names none is asking for the defaults. Amplify
/// derives them from the source repository, which this emulator does not fetch, so the
/// stored default is the npm command for the step.
pub const DEFAULT_INSTALL_COMMAND: &str = "npm ci";

/// The build command an app's build settings take when the request names none; see
/// [`DEFAULT_INSTALL_COMMAND`].
pub const DEFAULT_BUILD_COMMAND: &str = "npm run build";

/// The output directory an app's build settings take when the request names none: the
/// deploy-specification directory Amplify Hosting reads a build's output from; see
/// [`DEFAULT_INSTALL_COMMAND`].
pub const DEFAULT_OUTPUT_DIRECTORY: &str = ".amplify-hosting";

/// The branch pattern the PREVIEW environment an app is created with tracks: every
/// branch, because a preview environment deploys pull requests from any branch rather
/// than one named branch. The PRODUCTION environment takes the request's
/// `ProductionBranch` instead (`smithy_query shape=AppGitHubSourceRequest`, member
/// `ProductionBranch`: "CreateApp uses this only to set the branch patterns of the
/// Production and Preview environments that it creates").
pub const PREVIEW_BRANCH_MATCH_PATTERN: &str = "*";

/// `DeploymentTriggerEvent`'s value for a push to a tracked branch — what deploys the
/// PRODUCTION environment an app is created with
/// (`smithy_query shape=DeploymentTriggerEvent`).
pub const DEPLOYMENT_TRIGGER_EVENT_PUSH: &str = "PUSH";

/// `DeploymentTriggerEvent`'s value for a pull request — what deploys the PREVIEW
/// environment an app is created with.
pub const DEPLOYMENT_TRIGGER_EVENT_PULL_REQUEST: &str = "PULL_REQUEST";

/// The largest page any listing of this service answers: the maximum of `MaxResults`'
/// own `@range(min: 1, max: 50)` (`smithy_query query="operation" operation="ListApps"`),
/// and so also the page size a request that names no `MaxResults` gets.
pub const MAX_PAGE_SIZE: i32 = 50;

/// How long after `CreateApp` the app's backend reports [`BACKEND_STATUS_READY`]
/// instead of [`BACKEND_STATUS_CREATING`].
///
/// A CHOSEN span, not an AWS-documented one: the model only states that "the backend is
/// created asynchronously, so wait until the status is READY before you deploy"
/// (`smithy_query shape=AppBackend`, member `Status`). It is long enough that a caller
/// reading the app straight after creating it still sees `CREATING`, and short enough
/// that a caller polling for `READY` is not kept waiting. Nothing sleeps on it: the
/// instant it comes due is stored and compared against the clock at each read.
pub const BACKEND_SETTLE_DELAY: Duration = Duration::from_secs(3);

/// The most apps this emulator stores.
///
/// A MEMORY BOUND, not an AWS quota: `CreateApp` is reachable by any caller and stores a
/// caller-sized record (source settings, build commands, tags, two environments) per
/// call, so without a ceiling a request loop grows the process until the host is out of
/// memory. Past it `CreateApp` answers its own modelled `ServiceQuotaExceededException`
/// (HTTP 402) — the channel this service declares for a create a limit stops.
pub const MAX_APPS: usize = 200;

/// The most environments this emulator stores for ONE app, for the same reason as
/// [`MAX_APPS`]. `CreateEnvironment` answers `ServiceQuotaExceededException` past it.
pub const MAX_ENVIRONMENTS_PER_APP: usize = 50;

/// Per-service state for com-amazonaws-amplifygen3-omega. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsAmplifygen3OmegaState {
    /// Every app this service holds, keyed by the name it is addressed by. A
    /// `BTreeMap`, so `ListApps` walks one total order and a continuation token can
    /// name the position it stopped at.
    pub apps: BTreeMap<String, App>,
    /// The secret this store's continuation tokens are authenticated under, drawn from
    /// the system's randomness when the store is created.
    page_tokens: PageTokenKey,
}

impl ComAmazonawsAmplifygen3OmegaState {
    /// The app `app_name` addresses, or `None` when this store holds none.
    pub fn app(&self, app_name: &str) -> Option<&App> {
        self.apps.get(app_name)
    }

    /// The app `app_name` addresses, for a caller about to write to it.
    pub fn app_mut(&mut self, app_name: &str) -> Option<&mut App> {
        self.apps.get_mut(app_name)
    }

    /// The key this store's page tokens are minted and read under. `Copy`, so a read
    /// takes it before borrowing the records it is about to report.
    pub fn page_token_key(&self) -> PageTokenKey {
        self.page_tokens
    }
}

/// One app, as the operations that read it report it.
#[derive(Debug, Clone)]
pub struct App {
    /// The name this app is addressed by, and the key it is stored under.
    pub app_name: String,
    /// The ARN minted for it when it was created, from [`app_arn`].
    pub app_arn: String,
    /// The source repository the app deploys from, absent for an app created without
    /// one.
    pub source_config: Option<AppSourceConfig>,
    /// The app's web hosting settings, with the defaults of
    /// [`DEFAULT_INSTALL_COMMAND`] and its siblings already applied.
    pub web: AppWebConfig,
    /// The app's backend, absent for a frontend-only app ("Omit this for a
    /// frontend-only app", `smithy_query query="operation" operation="CreateApp"`,
    /// member `Backend`).
    pub backend: Option<Backend>,
    /// The web ACL associations this app has. Empty until one is made, which is what
    /// makes `GetApp` omit `WafConfigs` ("Omitted when the app has no web ACL
    /// association").
    pub waf_configs: Vec<WafConfig>,
    /// The tags the app carries.
    pub tags: BTreeMap<String, String>,
    /// When the app was created.
    pub created_at: SystemTime,
    /// When it was last updated; absent for an app nothing has updated.
    pub updated_at: Option<SystemTime>,
    /// The app's environments, keyed by the name each is addressed by, in one total
    /// order for the same reason as [`ComAmazonawsAmplifygen3OmegaState::apps`].
    pub environments: BTreeMap<String, Environment>,
}

impl App {
    /// The environment `environment_name` addresses within this app.
    pub fn environment(&self, environment_name: &str) -> Option<&Environment> {
        self.environments.get(environment_name)
    }

    /// The app's `WafConfigs` as a read reports them: absent while the app has no web
    /// ACL association, which is also what keeps the reported list inside
    /// `WafConfigList`'s own `@length(min: 1, max: 1)`.
    pub fn reported_waf_configs(&self) -> Option<Vec<WafConfig>> {
        (!self.waf_configs.is_empty()).then(|| self.waf_configs.clone())
    }

    /// The app's `Backend` as a read reports it at `now`: absent for a frontend-only
    /// app, and otherwise carrying the status the clock has made due.
    pub fn reported_backend(&self, now: SystemTime) -> Option<AppBackend> {
        self.backend
            .as_ref()
            .map(|backend| backend.reported(now))
    }
}

/// An app's backend.
///
/// Its own record rather than the reported `AppBackend` shape, because the status a read
/// reports is not stored: it is whichever side of [`Backend::ready_at`] the clock is on.
#[derive(Debug, Clone)]
pub struct Backend {
    /// The directory the backend's migration files live in, never empty: an empty
    /// request value resets it to [`DEFAULT_MIGRATIONS_DIRECTORY`].
    pub migrations_directory: String,
    /// The instant from which the backend reports [`BACKEND_STATUS_READY`]. Stored,
    /// never slept on.
    pub ready_at: SystemTime,
}

impl Backend {
    /// This backend as a read reports it at `now`.
    ///
    /// The status is the transition the CLOCK owes — `CREATING` until
    /// [`Self::ready_at`], `READY` from then on — so a read performs no transition of
    /// its own and two reads at the same instant agree.
    fn reported(&self, now: SystemTime) -> AppBackend {
        AppBackend {
            migrations_directory: Some(self.migrations_directory.clone()),
            status: Some(
                if now < self.ready_at {
                    BACKEND_STATUS_CREATING
                } else {
                    BACKEND_STATUS_READY
                }
                .to_string(),
            ),
            // "The usage of the backend's databases. Absent when the usage can't be
            // read." Nothing has deployed to this backend, so there is no usage to
            // report.
            database_usage: None,
        }
    }
}

/// One environment of one app, as the operations that read it report it.
#[derive(Debug, Clone)]
pub struct Environment {
    /// The app that holds this environment.
    pub app_name: String,
    /// The name this environment is addressed by within its app.
    pub environment_name: String,
    /// The ARN minted for it, from [`environment_arn`].
    pub environment_arn: String,
    /// `EnvironmentType`: `PRODUCTION` or `PREVIEW` for an environment `CreateApp`
    /// created with the app, [`ENVIRONMENT_TYPE_CUSTOM`] for one `CreateEnvironment`
    /// added.
    pub environment_type: String,
    /// The IAM role the environment runs under.
    pub environment_role_arn: String,
    /// The permission mode of that role.
    pub environment_role_permission_mode: Option<String>,
    /// The branches the environment deploys, absent for an app with no source
    /// repository.
    pub source_config: Option<EnvironmentSourceConfig>,
    /// The environment's gradual-rollout settings, absent when the request named none.
    pub gradual_rollout_config: Option<GradualRolloutConfig>,
    /// The environment's web hosting settings.
    pub web: Option<EnvironmentWebConfig>,
    /// The environment's backend settings, present only when the app has a backend.
    pub backend: Option<EnvironmentBackend>,
    /// The VPC connectors the environment's build and compute use.
    pub network_config: Option<EnvironmentNetworkConfig>,
    /// The tags the environment carries.
    pub tags: BTreeMap<String, String>,
    /// When the environment was created.
    pub created_at: SystemTime,
    /// When it was last updated; absent for an environment nothing has updated.
    pub updated_at: Option<SystemTime>,
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsAmplifygen3OmegaState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsAmplifygen3OmegaState>)
}

// =============================================================================
// ARNs, names and instants
// =============================================================================

/// The ARN of the app named `app_name`:
/// `arn:aws:amplifygen3:<region>:<account>:app/<AppName>`.
///
/// The form the model's own ARN patterns describe: `BranchArn` is
/// `^arn:(aws|aws-cn|aws-us-gov):amplifygen3:[a-z0-9-]+:[0-9]{12}:app/<app>/environment/<environment>/branch/<branch>$`
/// (`smithy_query shape=BranchArn`), so an app's own ARN is the `app/<AppName>` prefix
/// of it and an environment's is that plus `/environment/<EnvironmentName>`.
pub fn app_arn(region: &str, app_name: &str) -> String {
    ::engine::emulator_arn(ARN_SERVICE, region, &format!("app/{app_name}"))
}

/// The ARN of the environment named `environment_name` under the app whose ARN is
/// `app_arn`: that ARN plus `/environment/<EnvironmentName>`. See [`app_arn`].
pub fn environment_arn(app_arn: &str, environment_name: &str) -> String {
    format!("{app_arn}/environment/{environment_name}")
}

/// The name of the environment `CreateApp` creates for `environment_type`.
///
/// `DefaultEnvironmentConfiguration` carries no name member — it names only the
/// environment's TYPE (`smithy_query shape=DefaultEnvironmentConfiguration`) — so the
/// service names each of the two environments it creates after the type it is for,
/// lowercased, which is a name a caller can address and which satisfies both
/// `EnvironmentName`'s `@length(min: 1, max: 40)` and the environment segment of
/// [`app_arn`]'s pattern.
pub fn default_environment_name(environment_type: &str) -> String {
    environment_type.to_ascii_lowercase()
}

/// Whether `name` is a name this service's ARNs can carry: the charset the model's own
/// ARN patterns give the app and environment segments,
/// `[a-zA-Z0-9]([a-zA-Z0-9_-]*[a-zA-Z0-9])?` (`smithy_query shape=BranchArn`).
///
/// Checked by hand because this crate carries no regex engine. `AppName` and
/// `EnvironmentName` are modelled by LENGTH alone, so the boundary validator cannot
/// reach this rule and the handler that mints the ARN is where it is enforced: a name
/// outside it would make an ARN no reader of this service's resources can match, and a
/// name carrying `/` would address a path no route resolves.
pub fn is_arn_safe_name(name: &str) -> bool {
    // One pass over the characters, nothing collected: the name is request-controlled,
    // so this allocates nothing per call.
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    // The last character is bounded exactly like the first; for a one-character name it
    // IS the first, which is already checked.
    if name
        .chars()
        .next_back()
        .is_some_and(|last| !last.is_ascii_alphanumeric())
    {
        return false;
    }
    // Everything after the first may also carry a hyphen or an underscore.
    characters.all(|character| {
        character.is_ascii_alphanumeric() || character == '_' || character == '-'
    })
}

/// The region to mint this request's ARNs in: the region of the caller's SigV4
/// credential scope, or [`DEFAULT_REGION`] when the request is unsigned or scoped to a
/// region outside the `[a-z0-9-]+` the model's ARN patterns allow there.
///
/// The grammar itself is not restated here: it is
/// [`::service_common::arn::region_label`], the one place this workspace states what a
/// well-formed region label is, so a value this service puts in an ARN is held to the
/// same rule every other service holds one to.
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .filter(|scope| ::service_common::arn::region_label(&scope.region).is_some())
        .map(|scope| scope.region)
        .unwrap_or_else(|| DEFAULT_REGION.to_string())
}

/// "Now", as an instant the store holds.
pub fn now() -> SystemTime {
    SystemTime::now()
}

/// How much of a second a `Timestamp` member carries on the wire: thousandths.
///
/// Every timestamp this service answers targets `Timestamp`, which restJson1 carries as
/// epoch seconds with a fraction, and the finest fraction AWS states one at is the
/// millisecond — while an instant read off the host clock counts in nanoseconds.
const NANOS_PER_WIRE_FRACTION: u32 = 1_000_000;

/// `instant` as a `Timestamp` member carries it, truncated to the precision the encoding
/// states so a reader parsing it reads the instant this service recorded.
pub fn wire_timestamp(instant: SystemTime) -> ::aws_smithy_types::DateTime {
    let unrounded = ::aws_smithy_types::DateTime::from(instant);
    ::aws_smithy_types::DateTime::from_secs_and_nanos(
        unrounded.secs(),
        unrounded.subsec_nanos() / NANOS_PER_WIRE_FRACTION * NANOS_PER_WIRE_FRACTION,
    )
}

// =============================================================================
// Continuation tokens
//
// ONE encode/decode pair for every paginated read of this service, so a token any
// listing issues is read back the same way and a listing refuses a token issued for
// another sequence.
// =============================================================================

/// How the sequence a cursor belongs to is separated from the cursor inside a token: a
/// unit separator, which no sequence name and no resource name of this service carries.
const TOKEN_FIELD_SEPARATOR: char = '\u{1f}';

/// The `NextToken` a listing of `sequence` hands back to resume after `cursor`.
///
/// Opaque and AUTHENTICATED: the cursor travels inside the token under the HMAC the
/// store's own key puts over it, so a caller cannot name a position the service never
/// offered, and the sequence it belongs to travels as a fixed-width digest so the token
/// a listing issues is the same size whatever the request asked for.
pub fn encode_next_token(key: &PageTokenKey, sequence: &str, cursor: &str) -> String {
    page_token(
        key,
        &format!(
            "{}{TOKEN_FIELD_SEPARATOR}{cursor}",
            scope_digest(sequence)
        ),
    )
}

/// The cursor a token of `sequence` resumes after, or `None` for any value this store
/// did not issue for that sequence: one it did not mint at all, and one it minted for
/// another listing. The caller refuses such a token rather than restarting its listing
/// somewhere else.
pub fn decode_next_token(key: &PageTokenKey, sequence: &str, token: &str) -> Option<String> {
    let payload = page_cursor(key, token)?;
    let (issued_for, cursor) = payload.split_once(TOKEN_FIELD_SEPARATOR)?;
    (issued_for == scope_digest(sequence)).then(|| cursor.to_string())
}

/// The sequence `ListApps` pages over: every app this store holds.
pub fn apps_sequence() -> String {
    "apps".to_string()
}

/// The page size a listing serves: what the request asked for, or [`MAX_PAGE_SIZE`]
/// when it asked for nothing. `MaxResults` is modelled `@range(min: 1, max: 50)`, which
/// the boundary validator already enforces.
pub fn page_size(max_results: Option<i32>) -> usize {
    max_results.unwrap_or(MAX_PAGE_SIZE).clamp(1, MAX_PAGE_SIZE) as usize
}

// =============================================================================
// Request values as the store holds them
//
// Written once here rather than in each handler, so `CreateApp` and the reads that
// report what it stored cannot disagree about one request value.
// =============================================================================

/// The app source an app stores for `request`.
///
/// `ProductionBranch` is deliberately dropped: "CreateApp uses this only to set the
/// branch patterns of the Production and Preview environments that it creates. The app
/// doesn't store it." (`smithy_query shape=AppGitHubSourceRequest`, member
/// `ProductionBranch`) — [`default_environment_source`] is what uses it.
pub fn stored_app_source(request: &AppSourceConfigRequest) -> AppSourceConfig {
    match request {
        AppSourceConfigRequest::GitHubSource(source) => {
            AppSourceConfig::GitHubSource(AppGitHubSource {
                repository_url: source.repository_url.clone(),
            })
        }
        AppSourceConfigRequest::GitLabSource(source) => {
            AppSourceConfig::GitLabSource(AppGitLabSource {
                repository_url: source.repository_url.clone(),
                owner: source.owner.clone(),
            })
        }
    }
}

/// The production branch `request` names, which the two default environments track.
pub fn production_branch(request: &AppSourceConfigRequest) -> String {
    match request {
        AppSourceConfigRequest::GitHubSource(source) => source.production_branch.clone(),
        AppSourceConfigRequest::GitLabSource(source) => source.production_branch.clone(),
    }
}

/// The source settings `CreateApp` gives the environment of `environment_type` it
/// creates: the production branch for the PRODUCTION environment, and every branch for
/// the PREVIEW one, each with the Git event that deploys it. `None` for an app created
/// without a source repository, which has no branches to track.
pub fn default_environment_source(
    source: Option<&AppSourceConfigRequest>,
    environment_type: &str,
) -> Option<EnvironmentSourceConfig> {
    let source = source?;
    let (patterns, event) = if environment_type == APP_ENVIRONMENT_TYPE_PRODUCTION {
        (
            vec![production_branch(source)],
            DEPLOYMENT_TRIGGER_EVENT_PUSH,
        )
    } else {
        (
            vec![PREVIEW_BRANCH_MATCH_PATTERN.to_string()],
            DEPLOYMENT_TRIGGER_EVENT_PULL_REQUEST,
        )
    };
    Some(EnvironmentSourceConfig::GitSource(EnvironmentGitSource {
        branch_match_patterns: patterns,
        deployment_trigger_events: Some(vec![event.to_string()]),
    }))
}

/// The web hosting settings an app stores for `request`, with every default applied —
/// see [`DEFAULT_INSTALL_COMMAND`].
pub fn stored_app_web(request: Option<&AppWebConfigRequest>) -> AppWebConfig {
    let build = request.and_then(|web| web.build_config.as_ref());
    AppWebConfig {
        build_config: stored_build_config(build),
    }
}

/// The build settings an app stores for `request`, with every default applied.
fn stored_build_config(request: Option<&AppBuildConfigRequest>) -> AppBuildConfig {
    AppBuildConfig {
        install_command: request
            .and_then(|build| build.install_command.clone())
            .unwrap_or_else(|| DEFAULT_INSTALL_COMMAND.to_string()),
        build_command: request
            .and_then(|build| build.build_command.clone())
            .unwrap_or_else(|| DEFAULT_BUILD_COMMAND.to_string()),
        // The only build member the read leaves optional: an app whose source sits at
        // the root of the repository has no root directory to report.
        root_directory: request.and_then(|build| build.root_directory.clone()),
        output_directory: request
            .and_then(|build| build.output_directory.clone())
            .unwrap_or_else(|| DEFAULT_OUTPUT_DIRECTORY.to_string()),
    }
}

/// The backend an app stores for `request`, due to report [`BACKEND_STATUS_READY`] one
/// [`BACKEND_SETTLE_DELAY`] after `created_at`.
pub fn stored_backend(request: &AppBackendRequest, created_at: SystemTime) -> Backend {
    let migrations_directory = request
        .migrations_directory
        .as_deref()
        .filter(|directory| !directory.is_empty())
        .unwrap_or(DEFAULT_MIGRATIONS_DIRECTORY)
        .to_string();
    Backend {
        migrations_directory,
        ready_at: created_at + BACKEND_SETTLE_DELAY,
    }
}

/// The backend settings an environment stores for `request`.
///
/// `None` when the app has no backend: "The backend settings for the environment.
/// Present only when the app has a backend." An app that HAS one gives every
/// environment a backend, defaulted when the request named nothing: "If you omit this,
/// the default authentication settings and the plan's default database settings are
/// used."
pub fn stored_environment_backend(
    app_has_backend: bool,
    request: Option<&EnvironmentBackendConfigRequest>,
) -> Option<EnvironmentBackend> {
    if !app_has_backend {
        return None;
    }
    Some(EnvironmentBackend {
        auth: request.and_then(|backend| backend.auth.clone()),
        database: request
            .and_then(|backend| backend.database.as_ref())
            .map(stored_database_config),
        // The delivery settings for the environment's database logs, which nothing has
        // configured yet.
        database_log_config: None,
    })
}

/// The database settings an environment stores for `request`.
fn stored_database_config(request: &DatabaseConfigRequest) -> DatabaseConfig {
    DatabaseConfig {
        max_backend_capacity_units: request.max_backend_capacity_units,
        backup_retention_days: request.backup_retention_days,
    }
}

/// The web hosting settings an environment stores for `request`.
pub fn stored_environment_web(
    request: Option<&EnvironmentWebConfigRequest>,
) -> Option<EnvironmentWebConfig> {
    request.map(|web| EnvironmentWebConfig {
        // The access log delivery settings, which `CreateEnvironment` does not take and
        // nothing has configured yet.
        access_log_config: None,
        environment_alias_config: web.environment_alias_config.clone(),
        skew_protection_config: web.skew_protection_config.clone(),
    })
}

/// The VPC settings an environment stores for `request`.
pub fn stored_environment_network(
    request: Option<&EnvironmentNetworkConfigRequest>,
) -> Option<EnvironmentNetworkConfig> {
    request.map(|network| EnvironmentNetworkConfig {
        build_network_connector_arn: network.build_network_connector_arn.clone(),
        compute_network_connector_arn: network.compute_network_connector_arn.clone(),
    })
}

/// The tags a resource stores for `request`: an absent map is no tags.
pub fn stored_tags(
    request: Option<&std::collections::HashMap<String, String>>,
) -> BTreeMap<String, String> {
    request
        .map(|tags| {
            tags.iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default()
}

// =============================================================================
// Refusal wording
//
// The message of a refusal is part of the contract, so each sentence this service
// states is written ONCE here and interpolated with values taken from the request and
// from what is stored.
// =============================================================================

/// The `ResourceNotFoundException` message for an app name this service holds no app
/// under — never created, or deleted since.
pub fn app_not_found_message(app_name: &str) -> String {
    format!("There is no app named {app_name} in this account.")
}

/// The `ResourceNotFoundException` message for an environment name the app that was
/// asked for does not have.
pub fn environment_not_found_message(app_name: &str, environment_name: &str) -> String {
    format!("The app {app_name} has no environment named {environment_name}.")
}

/// The `ConflictException` message for a `CreateApp` naming an app that already exists.
pub fn app_exists_message(app_name: &str) -> String {
    format!("There is already an app named {app_name} in this account.")
}

/// The `ConflictException` message for a `CreateEnvironment` naming an environment the
/// app already has.
pub fn environment_exists_message(app_name: &str, environment_name: &str) -> String {
    format!("The app {app_name} already has an environment named {environment_name}.")
}

/// The `ValidationException` message for a name outside the charset
/// [`is_arn_safe_name`] accepts.
pub fn invalid_name_message(member: &str, name: &str) -> String {
    format!(
        "{member} must begin and end with a letter or a number and may otherwise contain \
         only letters, numbers, hyphens and underscores; got {name}."
    )
}

/// The `ValidationException` message for a `NextToken` this store did not issue for the
/// listing replaying it.
pub fn invalid_next_token_message(operation: &str) -> String {
    format!(
        "NextToken is not valid. Use the NextToken value from a previous {operation} response."
    )
}

/// The `ServiceQuotaExceededException` message for a create the store's own ceiling
/// stops.
pub fn too_many_apps_message() -> String {
    format!("This account holds the maximum of {MAX_APPS} apps. Delete one before creating another.")
}

/// The `ServiceQuotaExceededException` message for an environment the app's own ceiling
/// stops.
pub fn too_many_environments_message(app_name: &str) -> String {
    format!(
        "The app {app_name} holds the maximum of {MAX_ENVIRONMENTS_PER_APP} environments. \
         Delete one before creating another."
    )
}

/// The `InternalServerException` message for this service mounted on an engine that
/// holds no state for it.
pub fn state_unavailable_message() -> String {
    "amplifygen3 state is unavailable on this engine".to_string()
}
