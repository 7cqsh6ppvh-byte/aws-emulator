// SPDX-License-Identifier: CC0-1.0

//! The replica definitions a domain holds: the replication configuration
//! `CreateDomainReplicaDefinition` persisted, the timestamps it generated, and the sentences
//! every operation addressing one words its refusals with.
//!
//! A replica definition is a resource OF its domain, identified by the replica REGION — the
//! `{Region}` label of `GetDomainReplicaDefinition` and `UpdateDomainReplicaDefinition`, and
//! the `Region` member of the definition itself — so the records live on [`super::Domain`],
//! keyed by that Region, and are dropped with the domain.
//!
//! THE REPLICA REGION IS NOT FREE. `CreateDomainReplicaDefinition` is documented
//! "Replication is supported between US East (N. Virginia) and US West (Oregon), so the
//! replica Region is the other Region of this pair", so the acceptable value is a function of
//! the Region the call was signed for ([`replica_region_for`]): one of the pair replicates to
//! the other, and a domain in any other Region replicates nowhere.
//!
//! HOW MANY. "A domain can have only one replica definition", so the map holds at most
//! [`MAX_REPLICA_DEFINITIONS_PER_DOMAIN`] — a counted limit rather than a single slot,
//! because the surface reads the definitions back as a Region-keyed resource collection
//! (`GET /domains/{DomainName}/replica-definitions/{Region}`) and lists them a page at a
//! time.
//!
//! WHAT IS NOT STORED. The definition carries no status member, and nothing of this surface
//! deletes one or creates a domain BY replication, so the refusal
//! `CreateDomainReplicaDefinition` documents for "a domain that was itself created by
//! replication" has no reachable input here: every domain this emulator holds was created by
//! `CreateDomain`.

use std::time::SystemTime;

use crate::ops::types::DomainReplicaDefinition;

/// The two Regions domain replication is supported between:
/// `CreateDomainReplicaDefinition` is documented "Replication is supported between US East
/// (N. Virginia) and US West (Oregon), so the replica Region is the other Region of this
/// pair".
pub const REPLICATION_REGION_PAIR: [&str; 2] = ["us-east-1", "us-west-2"];

/// How many replica definitions one domain holds: "A domain can have only one replica
/// definition" (`CreateDomainReplicaDefinition`).
pub const MAX_REPLICA_DEFINITIONS_PER_DOMAIN: usize = 1;

/// The resource kind as this API spells it: the shape the surface reports a definition as,
/// and what a `ConflictException` names as "the type of the resource that caused the
/// conflict".
pub const REPLICA_DEFINITION_RESOURCE_TYPE: &str = "DomainReplicaDefinition";

/// The Region a domain in `home_region` replicates TO, or `None` when `home_region` is not
/// one of the supported pair and so replicates nowhere.
pub fn replica_region_for(home_region: &str) -> Option<&'static str> {
    let [first, second] = REPLICATION_REGION_PAIR;
    match home_region {
        region if region == first => Some(second),
        region if region == second => Some(first),
        _ => None,
    }
}

/// One stored replica definition: the replica Region it replicates to, the key that Region's
/// data is encrypted under, the dead letter queue configured in it, and the instants the
/// definition was created and last edited at.
#[derive(Debug, Clone)]
pub struct StoredDomainReplicaDefinition {
    /// `Region`, as stored: "The Region that the domain is replicated to" (also this
    /// record's key in [`super::Domain::replica_definitions`]).
    pub region: String,
    /// `KmsKey`, as stored: the key the replica Region's data is encrypted under. "You
    /// cannot change this value after the replica definition is created", so nothing but the
    /// create writes it.
    pub kms_key: String,
    /// `DeadLetterQueueUrl`, as stored: a queue of ANOTHER service, so it is persisted as
    /// the request stated it and reported back unchanged. `None` for a definition that
    /// configures no queue — which is what an empty string asks for
    /// ([`super::clear_if_empty`]).
    pub dead_letter_queue_url: Option<String>,
    /// `CreatedAt`: "The timestamp of when the replica definition was created", generated
    /// once by the create and never recomputed.
    pub created_at: SystemTime,
    /// `LastUpdatedAt`: "The timestamp of when the replica definition was most recently
    /// updated", moved forward by every successful edit ([`super::edited_at`]).
    pub last_updated_at: SystemTime,
}

impl StoredDomainReplicaDefinition {
    /// The definition a create stores: the replica Region and key the request named, the
    /// queue it configured, and the instant of the call as both timestamps — a definition
    /// nothing has edited yet was last updated when it was created.
    pub fn new(
        region: String,
        kms_key: String,
        dead_letter_queue_url: Option<String>,
        now: SystemTime,
    ) -> Self {
        Self {
            region,
            kms_key,
            dead_letter_queue_url: dead_letter_queue_url.and_then(super::clear_if_empty),
            created_at: now,
            last_updated_at: now,
        }
    }

    /// `DomainReplicaDefinition` as every operation of this surface reports it, so a create,
    /// a read and a listing cannot disagree about one definition.
    pub fn projection(&self) -> DomainReplicaDefinition {
        DomainReplicaDefinition {
            region: self.region.clone(),
            kms_key: self.kms_key.clone(),
            dead_letter_queue_url: self.dead_letter_queue_url.clone(),
            created_at: super::to_date_time(self.created_at),
            last_updated_at: super::to_date_time(self.last_updated_at),
        }
    }
}

/// The `ResourceNotFoundException` message for a replica definition a domain does not hold,
/// as this surface words that refusal: the resource kind as the API spells it, the replica
/// Region the request's `{Region}` label carried, and the domain its `{DomainName}` label
/// named — both labels verbatim, so a caller can tell WHICH domain the definition was looked
/// for in (the form [`super::event_stream_not_found`] takes for the other resource addressed
/// under a domain by a second label). Shared by the read and the update, so the same absent
/// Region reads the same whichever of them was called.
pub fn replica_definition_not_found(region: &str, domain_name: &str) -> String {
    format!("DomainReplicaDefinition with Region {region} not found for domain {domain_name}")
}

/// The `ConflictException` message for a domain that already holds its one replica
/// definition: the fixed sentence naming what already exists, whose only variable part is the
/// `DomainName` the request's URI label carried.
pub fn replica_definition_exists(domain_name: &str) -> String {
    format!("A replica definition already exists for domain {domain_name}")
}

/// The `BadRequestException` message for a `Region` that is not the one the domain's own
/// Region replicates to, as the documented rule words it: the pair replication is supported
/// between, and — for a domain in one of that pair — the one Region it may replicate to.
pub fn unsupported_replica_region(home_region: &str, requested_region: &str) -> String {
    let [first, second] = REPLICATION_REGION_PAIR;
    match replica_region_for(home_region) {
        Some(expected) => format!(
            "Region {requested_region} is not a valid replica Region for a domain in Region \
             {home_region}: the replica Region must be {expected}"
        ),
        None => format!(
            "Replication is supported only between {first} and {second}, so a domain in Region \
             {home_region} cannot be replicated"
        ),
    }
}

/// The `BadRequestException` message for a domain that holds profiles: "You can create a
/// replica definition only for a domain that contains no profiles"
/// (`CreateDomainReplicaDefinition`), whose only variable part is the `DomainName` the
/// request's URI label carried.
pub fn domain_contains_profiles(domain_name: &str) -> String {
    format!(
        "A replica definition cannot be created for domain {domain_name} because it contains \
         profiles"
    )
}
