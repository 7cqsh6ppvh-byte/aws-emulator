// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-assurance-assurance service.
//!
//! The governance ENVIRONMENT is this service's root resource — nearly every operation
//! in the model takes an `environmentArn` — and a PROJECT is its child. Both live here,
//! in the single store the handlers reach through [`service_state`], so one operation's
//! write is what the next operation reads.

use std::collections::BTreeMap;

use crate::ops::types::{Environment, ProjectSummary};

/// The region an ARN is minted in when the request carries no SigV4 credential scope to
/// read one from.
pub const DEFAULT_REGION: &str = "us-east-1";

/// This service's ARN namespace (`smithy_query(query="service_info")`: arnNamespace
/// `assurance`), which every ARN it mints carries.
pub const ARN_NAMESPACE: &str = "assurance";

/// The status of a governance environment.
///
/// `EnvironmentStatus` declares exactly one value — `CREATED`
/// (`smithy_query(query="shape",shape="EnvironmentStatus")`) — so an environment reaches
/// its only, terminal status the moment it is created and no later call moves it.
pub const STATUS_CREATED: &str = "CREATED";

/// The evaluation scope an environment created without one gets.
///
/// `CreateEnvironmentInput$environmentScope`: "If you omit the scope, AWS Assurance uses
/// SINGLE_ACCOUNT."
pub const DEFAULT_ENVIRONMENT_SCOPE: &str = "SINGLE_ACCOUNT";

/// The scope whose evaluation covers an organization's member accounts, and the only one
/// an environment may be scoped to organizational units under.
///
/// `CreateEnvironmentInput$organizationalUnitIds`: "Only valid when the environment scope
/// is ORGANIZATION."
pub const ORGANIZATION_ENVIRONMENT_SCOPE: &str = "ORGANIZATION";

/// How many projects one `ListProjects` page may carry at most: the modelled maximum of
/// both `maxResults` (range 1..1000) and `ProjectSummaryList` (length ..1000), which is
/// therefore the page size a caller that set no bound is served.
pub const MAX_PROJECTS_PER_PAGE: usize = 1000;

/// How many environments this store holds at once, past which `CreateEnvironment` refuses
/// rather than growing this process's memory for as long as a caller keeps asking.
///
/// An emulator-chosen bound, not an AWS-published limit: AWS publishes no quota for the
/// number of governance environments, so this number caps the store rather than
/// reproducing a documented service limit.
pub const MAX_ENVIRONMENTS: usize = 100;

/// How many projects one environment holds at once, past which `CreateProject` refuses,
/// for the same reason.
///
/// Also an emulator-chosen bound. It is no larger than what a listing can report about
/// one environment at all: `ProjectSummaryList` is modelled `length ..1000`.
pub const MAX_PROJECTS_PER_ENVIRONMENT: usize = 100;

/// A project of one governance environment: its name, the resource filters that decide
/// which resources are in its scope, and when it was created.
#[derive(Debug, Clone)]
pub struct Project {
    /// The project's name, which is its identity within its environment.
    pub name: String,
    /// `resourceFilters` exactly as the create supplied it — absent when the create
    /// named none, which is a different statement from an empty list ("A list of filters
    /// that determine which resources are in scope",
    /// `smithy_query(query="shape",shape="ResourceFiltersList")`), so the distinction the
    /// caller made survives into every later read.
    pub resource_filters: Option<Vec<String>>,
    /// When the project was created. Not reported by any operation in this slice;
    /// `ListProjects` orders by name, so this records the fact rather than driving it.
    pub created_at: ::aws_smithy_types::DateTime,
}

/// One governance environment: the record every reader reports, plus the projects under
/// it.
///
/// The record IS the modelled `Environment` shape, so `GetEnvironment` reports what
/// `CreateEnvironment` stored rather than a second projection of it that could drift.
#[derive(Debug, Clone)]
pub struct StoredEnvironment {
    /// The environment as every read reports it.
    pub environment: Environment,
    /// The environment's projects, keyed by name — so a project lookup is scoped to its
    /// owning environment and `ListProjects` has a stable order to page through.
    pub projects: BTreeMap<String, Project>,
}

impl StoredEnvironment {
    /// The environment's id, which is what both its ARN and its portal domain are built
    /// from.
    pub fn id(&self) -> &str {
        &self.environment.environment_id
    }
}

/// Per-service state for com-amazonaws-assurance-assurance. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsAssuranceAssuranceState {
    /// Every environment, keyed by `environmentId`.
    ///
    /// Keyed by the ID rather than by the ARN because `EnvironmentArn` is modelled as
    /// EITHER the full ARN or the bare id, so both forms of one reference have to reach
    /// the same record (see [`environment_id_of`]).
    environments: BTreeMap<String, StoredEnvironment>,
    /// `environmentName` -> `environmentId`, so a create can see that the name is taken
    /// without scanning every environment.
    environments_by_name: BTreeMap<String, String>,
    /// Portal domain prefix -> `environmentId`, so the `domain` arm of
    /// `EnvironmentLookup` resolves without a scan and a create can see that the prefix
    /// is taken.
    environments_by_domain: BTreeMap<String, String>,
    /// The number of environments minted so far, which the next `environmentId` is
    /// derived from.
    next_environment_seq: u64,
}

impl ComAmazonawsAssuranceAssuranceState {
    /// The environment a reference — an ARN or a bare id — names.
    pub fn environment(&self, reference: &str) -> Option<&StoredEnvironment> {
        self.environments.get(environment_id_of(reference))
    }

    /// The same record, for an operation that writes to it.
    pub fn environment_mut(&mut self, reference: &str) -> Option<&mut StoredEnvironment> {
        self.environments.get_mut(environment_id_of(reference))
    }

    /// The environment whose portal domain is `domain`.
    pub fn environment_by_domain(&self, domain: &str) -> Option<&StoredEnvironment> {
        let id = self.environments_by_domain.get(domain)?;
        self.environments.get(id)
    }

    /// Whether an environment already carries `name`, which a create may not duplicate.
    pub fn environment_name_taken(&self, name: &str) -> bool {
        self.environments_by_name.contains_key(name)
    }

    /// Whether an environment already publishes its portal under `domain`.
    ///
    /// `CreateEnvironmentInput$domainPrefix`: "The prefix must be unique within the AWS
    /// Region."
    pub fn domain_taken(&self, domain: &str) -> bool {
        self.environments_by_domain.contains_key(domain)
    }

    /// Whether this store already holds as many environments as it may
    /// ([`MAX_ENVIRONMENTS`]), past which a create is refused rather than served.
    pub fn environments_are_full(&self) -> bool {
        self.environments.len() >= MAX_ENVIRONMENTS
    }

    /// The id the next environment gets.
    ///
    /// The id is UUID-shaped for a reason the model states: the portal domain of an
    /// environment created without a `domainPrefix` IS its id
    /// (`CreateEnvironmentInput$domainPrefix`: "If you don't specify a prefix, AWS
    /// Assurance uses the environment ID"), and `EnvironmentLookup$domain` accepts "a
    /// domain prefix or UUID" — a `DomainPrefix` (`^[a-z][a-z0-9-]{1,62}[a-z0-9]$`) or a
    /// UUID. A value satisfying `EnvironmentId`, `DomainPrefix` and that UUID form at
    /// once is a lowercase-hex UUID whose first character is a letter, so that is what is
    /// minted: the sequence is written into the first and last groups, and the two groups
    /// are masked to the width they occupy so a long-lived store cannot widen the id past
    /// the 36 characters `EnvironmentId` allows.
    fn mint_environment_id(&mut self) -> String {
        self.next_environment_seq += 1;
        let seq = self.next_environment_seq;
        format!(
            "a{:07x}-0000-4000-8000-{:012x}",
            seq & 0x0fff_ffff,
            seq & 0xffff_ffff_ffff
        )
    }

    /// Mint an id for a new environment, and the ARN composed from it for `region`.
    ///
    /// Reserving the id here, before the caller fills the record, is what keeps the ARN
    /// and the id of one environment in step: both are derived from this one value.
    pub fn next_environment_identity(&mut self, region: &str) -> (String, String) {
        let id = self.mint_environment_id();
        let arn = environment_arn(region, &id);
        (id, arn)
    }

    /// Store a new environment and index it by name and by portal domain.
    ///
    /// `domain` is the environment's portal domain — the supplied `domainPrefix`, or the
    /// environment id when the create named none.
    pub fn insert_environment(&mut self, environment: Environment, domain: &str) {
        let id = environment.environment_id.clone();
        if let Some(name) = environment.environment_name.clone() {
            self.environments_by_name.insert(name, id.clone());
        }
        self.environments_by_domain
            .insert(domain.to_string(), id.clone());
        self.environments.insert(
            id,
            StoredEnvironment {
                environment,
                projects: BTreeMap::new(),
            },
        );
    }
}

/// The environment id a reference names.
///
/// `EnvironmentArn` is modelled
/// `^(arn:aws[a-zA-Z-]*:assurance:[a-z0-9-]+:[0-9]{12}:environment/<id>|<id>)$`
/// (`smithy_query(query="shape",shape="EnvironmentArn")`), so one environment is named
/// either by its whole ARN or by its bare id, and both forms have to resolve to the same
/// record.
pub fn environment_id_of(reference: &str) -> &str {
    reference
        .rsplit_once(":environment/")
        .map_or(reference, |(_, id)| id)
}

/// The ARN of the environment `environment_id` in `region`.
pub fn environment_arn(region: &str, environment_id: &str) -> String {
    ::emulator_server::emulator_arn(
        ARN_NAMESPACE,
        region,
        &format!("environment/{environment_id}"),
    )
}

/// The region this request was signed for, defaulting to [`DEFAULT_REGION`].
///
/// An environment ARN is region-scoped, and the only region a request carries is the one
/// in its SigV4 credential scope, so that is what an ARN minted while serving it uses.
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .map_or_else(|| DEFAULT_REGION.to_string(), |scope| scope.region)
}

/// Now, truncated to milliseconds, which is the one clock this service reads.
///
/// Truncated so a stored timestamp survives the wire unchanged and a later read reports
/// the same instant the create did.
pub fn now() -> ::aws_smithy_types::DateTime {
    let millis = ::std::time::SystemTime::now()
        .duration_since(::std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        });
    ::aws_smithy_types::DateTime::from_millis(millis)
}

/// How many projects to serve for a `ListProjects` whose `maxResults` member is
/// `max_results`.
///
/// `maxResults` carries no default, so an absent member is "the caller set no bound",
/// which is served with the modelled maximum rather than with an empty page. A supplied
/// bound is already inside the modelled range by the time a handler runs — the boundary
/// validator refuses anything else — and clamping again keeps this total.
pub fn page_size(max_results: Option<i32>) -> usize {
    match max_results {
        None => MAX_PROJECTS_PER_PAGE,
        Some(bound) => usize::try_from(bound)
            .unwrap_or(MAX_PROJECTS_PER_PAGE)
            .clamp(1, MAX_PROJECTS_PER_PAGE),
    }
}

/// One page of an environment's projects, in name order, plus the `nextToken` to continue
/// from — `None` when the page reached the end, which is what tells a client it holds the
/// last page.
///
/// The token is the NAME OF THE FIRST PROJECT NOT RETURNED, and a resumed call starts at
/// the first name at or after the token. Resuming is therefore well defined even when the
/// project the token names was deleted between the two calls: the scan simply carries on
/// at the next name.
pub fn page_of_projects(
    projects: &BTreeMap<String, Project>,
    next_token: Option<&str>,
    page_size: usize,
) -> (Vec<ProjectSummary>, Option<String>) {
    let mut page = Vec::new();
    // The token is sought rather than scanned past: the map is ordered by the very key
    // the token carries, so a resumed call starts at the first name at or after it.
    let resume_at = next_token.unwrap_or_default().to_string();
    for (name, project) in projects.range(resume_at..) {
        if page.len() == page_size {
            return (page, Some(name.clone()));
        }
        page.push(ProjectSummary {
            project: project.name.clone(),
        });
    }
    (page, None)
}

/// How this service states that it was mounted on an engine holding no store for it —
/// the one failure a handler cannot serve a request through.
pub fn no_store_message() -> String {
    "the Assurance emulator has no state store attached".to_string()
}

/// How this service states that the environment a request named does not exist.
pub fn environment_not_found_message(reference: &str) -> String {
    format!("Environment {reference} not found.")
}

/// How this service states that the project a request named does not exist under the
/// environment it named.
pub fn project_not_found_message(environment_id: &str, project: &str) -> String {
    format!("Project {project} not found in environment {environment_id}.")
}

/// How this service states that another environment already carries the name a create
/// asked for.
pub fn environment_name_conflict_message(name: &str) -> String {
    format!("An environment named {name} already exists.")
}

/// How this service states that another environment already publishes its portal under
/// the domain prefix a create asked for.
pub fn domain_prefix_conflict_message(domain_prefix: &str) -> String {
    format!("The domain prefix {domain_prefix} is already in use.")
}

/// How this service states that the environment already holds a project of that name.
pub fn project_conflict_message(environment_id: &str, project: &str) -> String {
    format!("A project named {project} already exists in environment {environment_id}.")
}

/// How this service states that this store holds as many environments as it may.
///
/// The limit is [`MAX_ENVIRONMENTS`], and the sentence names it so a caller can act on
/// the refusal from the message alone.
pub fn environment_quota_message() -> String {
    format!(
        "The request would exceed the quota of {MAX_ENVIRONMENTS} environments for this \
         account. Review your quota and request an increase if needed."
    )
}

/// How this service states that an environment holds as many projects as it may.
pub fn project_quota_message(environment_id: &str) -> String {
    format!(
        "The request would exceed the quota of {MAX_PROJECTS_PER_ENVIRONMENT} projects for \
         environment {environment_id}. Review your quota and request an increase if needed."
    )
}

/// How this service states that an environment may be scoped to organizational units
/// only when it evaluates an organization.
///
/// `CreateEnvironmentInput$organizationalUnitIds`: "Only valid when the environment scope
/// is ORGANIZATION."
pub fn organizational_unit_scope_message() -> String {
    format!(
        "organizationalUnitIds is valid only when environmentScope is \
         {ORGANIZATION_ENVIRONMENT_SCOPE}."
    )
}

/// The confirmation a `DeleteProject` answers with.
///
/// `DeleteProjectOutput$message` is "A human-readable confirmation message describing the
/// deletion result", and `DeleteProject` is `@idempotent`: repeating the call leaves the
/// same state behind and reports the same result, so the confirmation does not depend on
/// whether this call or an earlier one was the one that removed the project.
pub fn project_deleted_message(project: &str) -> String {
    format!("Deleted project {project}.")
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsAssuranceAssuranceState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsAssuranceAssuranceState>)
}
