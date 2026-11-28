// SPDX-License-Identifier: CC0-1.0

//! The health check SOURCE a private health check is sent from: the VPC, subnets and
//! security groups Route 53 creates its network interfaces in, and the lifecycle status a
//! source moves through.
//!
//! `HealthCheckSource`'s own documentation: "a health check source: its ID, its status, and
//! the virtual private cloud (VPC), subnets, and security groups from which Route 53 sends
//! health check requests to private endpoints." The configuration is fixed at creation —
//! "You can't change these values after you create the source"
//! (`HealthCheckSourceConfig`) — so the record below holds the configuration the create
//! accepted and never rewrites it.
//!
//! The STATUS is derived from the clock, not stored: a create is accepted before the source
//! exists ("Route 53 accepted the request to create the source and hasn't started creating
//! it"), then Route 53 is creating it, then it is ready to use; a delete moves the source
//! through the same three phases. Deriving it means no caller has to poll the source for it
//! to make progress, and a read never advances it.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::ops::types::{
    HealthCheckSource, HealthCheckSourceConfig, NoSuchHealthCheckSource, Tag,
};
use crate::state::{tags_to_list, ComAmazonawsRoute53Awsdnsv20130401State};

/// How long after an accepted create or delete a health check source reaches the terminal
/// status of that request.
///
/// Nothing in the model documents the duration, so the span is this emulator's own: short,
/// but NEVER zero, so a caller that reads the source straight back still observes the
/// transient status its request started — and the state errors that status carries, such as
/// a health check refused because its source is not ready to use yet.
pub const SOURCE_PROVISIONING: Duration = Duration::from_secs(3);

/// The status of a source Route 53 has accepted the request to create and has not started
/// creating (`HealthCheckSourceStatus$CREATE_PENDING`).
pub const CREATE_PENDING: &str = "CREATE_PENDING";
/// The status of a source Route 53 is creating (`CREATE_IN_PROGRESS`).
pub const CREATE_IN_PROGRESS: &str = "CREATE_IN_PROGRESS";
/// The status of a source that "is ready to use" (`CREATE_COMPLETED`).
pub const CREATE_COMPLETED: &str = "CREATE_COMPLETED";
/// The status of a source Route 53 has accepted the request to delete and has not started
/// deleting (`DELETE_PENDING`).
pub const DELETE_PENDING: &str = "DELETE_PENDING";
/// The status of a source Route 53 is deleting (`DELETE_IN_PROGRESS`).
pub const DELETE_IN_PROGRESS: &str = "DELETE_IN_PROGRESS";
/// The status of a source Route 53 "has deleted" (`DELETE_COMPLETED`).
pub const DELETE_COMPLETED: &str = "DELETE_COMPLETED";

/// The most health check sources the account may hold.
///
/// `TooManyHealthCheckSources` is the modelled refusal — "the current account has reached
/// its maximum number of health check sources", counting "every health check source that
/// hasn't reached `DELETE_COMPLETED` status" — and the model publishes no number for it, so
/// the cap is this emulator's own: a source is created with a caller-chosen
/// `CallerReference`, so without one a caller could add sources without end.
pub const MAX_HEALTH_CHECK_SOURCES: usize = 20;

/// A health check source, as `CreateHealthCheckSource` persists it and every source read
/// reports it.
#[derive(Debug, Clone)]
pub struct StoredHealthCheckSource {
    /// The source's id, which is also its key in
    /// [`ComAmazonawsRoute53Awsdnsv20130401State::health_check_sources`].
    pub id: String,
    /// The `CallerReference` the source was created with — the index a repeated create is
    /// recognised by.
    pub caller_reference: String,
    /// The VPC, subnets and security groups the create accepted, held verbatim: they cannot
    /// be changed after the create, so every read reports what the create was given.
    pub config: HealthCheckSourceConfig,
    /// The source's tags, keyed by tag key — the set `ChangeTagsForResource` edits and the
    /// tag reads report for `healthchecksource`. Held ON the source, so deleting it takes
    /// its tags with it.
    pub tags: BTreeMap<String, String>,
    /// The instant the create was accepted, which is what the creating phases are measured
    /// from.
    pub created_at: Instant,
    /// The instant a delete was accepted, for a source a delete has been accepted for;
    /// `None` for a source nothing has asked to delete.
    pub deleting_at: Option<Instant>,
}

impl StoredHealthCheckSource {
    /// The `HealthCheckSourceStatus` a read reports for this source.
    ///
    /// Derived from the clock and from whether a delete has been accepted, so the source
    /// moves through the phases on its own: `CREATE_PENDING` -> `CREATE_IN_PROGRESS` ->
    /// `CREATE_COMPLETED` after an accepted create, and the three `DELETE_` phases after an
    /// accepted delete.
    ///
    /// The two FAILED statuses are never reported: nothing this store does to a source can
    /// fail, so no source carries a `StatusReasonCode` — the member Route 53 "returns only
    /// when the status is one of those values".
    pub fn status(&self) -> &'static str {
        match self.deleting_at {
            Some(accepted_at) => phase_of(
                accepted_at,
                DELETE_PENDING,
                DELETE_IN_PROGRESS,
                DELETE_COMPLETED,
            ),
            None => phase_of(
                self.created_at,
                CREATE_PENDING,
                CREATE_IN_PROGRESS,
                CREATE_COMPLETED,
            ),
        }
    }

    /// Whether this source still exists as far as the API is concerned.
    ///
    /// A source that has reached `DELETE_COMPLETED` is one Route 53 "has deleted": "You
    /// can't retrieve a health check source in this status: `GetHealthCheckSource` returns
    /// `NoSuchHealthCheckSource`" — so it is reported by no read and counts against no
    /// quota.
    pub fn is_live(&self) -> bool {
        self.status() != DELETE_COMPLETED
    }

    /// Whether a health check may be sent from this source: "You can't use the source in a
    /// health check until its status is `CREATE_COMPLETED`."
    pub fn is_usable(&self) -> bool {
        self.status() == CREATE_COMPLETED
    }

    /// The modelled `HealthCheckSource` for this source.
    ///
    /// `StatusReasonCode` and `StatusReason` are absent for the reason
    /// [`StoredHealthCheckSource::status`] gives: they report why a create or a delete
    /// FAILED, and nothing here fails.
    pub fn to_health_check_source(&self) -> HealthCheckSource {
        HealthCheckSource {
            health_check_source_id: self.id.clone(),
            health_check_source_status: self.status().to_string(),
            health_check_source_config: self.config.clone(),
            status_reason_code: None,
            status_reason: None,
        }
    }

    /// This source's tag set as `ResourceTagSet$Tags` carries it; see
    /// [`crate::state::tags_to_list`].
    pub fn to_tag_list(&self) -> Vec<Tag> {
        tags_to_list(&self.tags)
    }

    /// Whether this source was created with exactly `config` — what tells a REPEATED create
    /// (the same reference and the same configuration) from a create that reuses a
    /// reference for a different source.
    pub fn was_created_with(&self, config: &HealthCheckSourceConfig) -> bool {
        config_key(&self.config) == config_key(config)
    }
}

/// Which of the three phases of an accepted request the clock is in.
///
/// The first half of the span is the accepted-but-not-started phase, the second half the
/// in-progress one, and from the end of the span the request is complete. The span is never
/// zero, so a caller that reads straight back still sees the first phase.
fn phase_of(
    accepted_at: Instant,
    pending: &'static str,
    in_progress: &'static str,
    completed: &'static str,
) -> &'static str {
    let now = Instant::now();
    if now >= accepted_at + SOURCE_PROVISIONING {
        completed
    } else if now >= accepted_at + SOURCE_PROVISIONING / 2 {
        in_progress
    } else {
        pending
    }
}

/// The comparable identity of a source's configuration: the VPC and, for each subnet, the
/// subnet, its Availability Zone and its security groups.
///
/// Two requests describe the same source when they describe the same VPC and the same
/// subnet configurations; the ORDER the subnets were listed in is not part of that (the
/// source sends checks from all of them), so the key is sorted.
fn config_key(config: &HealthCheckSourceConfig) -> (String, Vec<(String, String, Vec<String>)>) {
    let mut subnets: Vec<(String, String, Vec<String>)> = config
        .subnet_configuration_list
        .iter()
        .map(|subnet| {
            let mut groups = subnet.security_group_id_list.clone();
            groups.sort();
            (
                subnet.subnet_id.clone(),
                subnet.availability_zone_id.clone(),
                groups,
            )
        })
        .collect();
    subnets.sort();
    (config.vpc_id.clone(), subnets)
}

/// The modelled `NoSuchHealthCheckSource` (HTTP 404) for an id that names no health check
/// source in this store — a source that has reached `DELETE_COMPLETED` among them.
///
/// The ONE place this service words that refusal, so every source-addressed operation and
/// every tag operation answers a missing source identically. REQUEST-DERIVED, in the form
/// this service words a missing health check in (`crate::state::no_such_health_check`): the
/// fact about the id the request asked about, as the request wrote it.
pub fn no_such_health_check_source(requested_id: &str) -> NoSuchHealthCheckSource {
    NoSuchHealthCheckSource {
        message: Some(format!(
            "A health check source with id {requested_id} does not exist."
        )),
    }
}

/// How the service words the refusal of a private health check that names no source.
///
/// `HealthCheckConfig$HealthCheckSourceId` is "required when `EndpointType` is `PRIVATE`",
/// because a private endpoint can only be reached from the network interfaces a source owns.
pub const PRIVATE_NEEDS_SOURCE: &str =
    "HealthCheckSourceId is required when EndpointType is PRIVATE";

/// How the service words the refusal of a PUBLIC health check that names a source: "You
/// can't add it to a public health check" (`HealthCheckConfig$HealthCheckSourceId`).
pub const PUBLIC_CANNOT_NAME_SOURCE: &str =
    "HealthCheckSourceId can only be specified when EndpointType is PRIVATE";

/// How the service words the refusal of a health check sent from a source that is not ready
/// to use yet: "You can't use the source in a health check until its status is
/// CREATE_COMPLETED" (`HealthCheckSource$HealthCheckSourceStatus`).
pub fn source_not_usable_message(source_id: &str, status: &str) -> String {
    format!(
        "The health check source {source_id} has status {status}; a health check can use a \
         source only while its status is {CREATE_COMPLETED}"
    )
}

/// Why a health check's `EndpointType`/`HealthCheckSourceId` pair cannot be served, or
/// `None` when the pair is one this store can serve.
///
/// The ONE gate both the create and the update of a health check go through, so neither can
/// accept a pairing the other refuses:
///
/// * a PRIVATE check must name a source, and a PUBLIC one must not;
/// * a named source must be one the account holds, and must be ready to use.
///
/// A READ of the source store: nothing here writes, so gating a health check never changes
/// what a later caller sees.
pub fn endpoint_source_problem(
    store: &ComAmazonawsRoute53Awsdnsv20130401State,
    endpoint_type: Option<&str>,
    source_id: Option<&str>,
) -> Option<String> {
    let private = endpoint_type == Some(ENDPOINT_TYPE_PRIVATE);
    match (private, source_id) {
        (true, None) => return Some(PRIVATE_NEEDS_SOURCE.to_string()),
        (false, Some(_)) => return Some(PUBLIC_CANNOT_NAME_SOURCE.to_string()),
        _ => {}
    }
    let source_id = source_id?;
    match store.live_health_check_source(source_id) {
        None => Some(no_such_health_check_source(source_id).message.unwrap_or_default()),
        Some(source) if !source.is_usable() => {
            Some(source_not_usable_message(source_id, source.status()))
        }
        Some(_) => None,
    }
}

/// The `EndpointType` of a health check that "targets a private endpoint in your virtual
/// private cloud" — the one that needs a source.
pub const ENDPOINT_TYPE_PRIVATE: &str = "PRIVATE";
