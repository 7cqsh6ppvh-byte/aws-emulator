// SPDX-License-Identifier: CC0-1.0

//! The instance-type catalog this surface reports limits from — the ONE place this
//! surface reads it, so every answer about an instance type is the same catalog's.
//!
//! An instance type is HARDWARE of one service, published through TWO API versions: the
//! 2015-01-01 Elasticsearch surface this crate serves spells it `<family>.<size>.elasticsearch`
//! and the 2021-01-01 OpenSearch surface
//! (`service-com-amazonaws-opensearch-amazonopensearchservice`) spells the same type
//! `<family>.<size>.search`. The suffix was renamed with the engine; the catalog behind both
//! spellings is one. So this module renames the type into that surface's vocabulary and reads
//! the catalog THERE — the roles an instance of it serves, how many of them a domain holds in
//! each role, the storage it attaches and the engine releases that offer it — and restates the
//! answer in the shapes THIS model declares. Two surfaces, one catalog: neither can report a
//! different limit for the same hardware.
//!
//! What the catalog decides is not what a REQUEST may name: that is this model's own
//! `ESPartitionInstanceType` value set, which the request boundary enforces ahead of every
//! handler. The two agree by construction — every value this model declares is a type the
//! catalog publishes ([`crate::state::publishes_instance_type`]) — and the catalog's release
//! scopes are what decides whether a named type can run the release the request pairs it with.

use std::collections::HashMap;

use ::service_com_amazonaws_opensearch_amazonopensearchservice::ops::types as os;
use ::service_com_amazonaws_opensearch_amazonopensearchservice::state as opensearch;

use crate::ops::types::*;

/// The trailing token every instance type is spelled with on THIS surface, which
/// `ESPartitionInstanceType`'s own values carry.
pub const INSTANCE_TYPE_TOKEN: &str = ".elasticsearch";

/// The trailing token the shared catalog spells the SAME instance type with.
const CATALOG_INSTANCE_TYPE_TOKEN: &str = ".search";

/// The prefix the shared catalog spells a release of the Elasticsearch line with, which
/// this surface's `ElasticsearchVersionString` leaves off (a bare `X.Y` here).
const ELASTICSEARCH_RELEASE_PREFIX: &str = "Elasticsearch_";

/// The prefix both surfaces spell a release of the OpenSearch line with.
const OPENSEARCH_RELEASE_PREFIX: &str = "OpenSearch_";

/// The abbreviated spelling of the same prefix that this surface's pattern also admits
/// (`^[0-9]{1}\.[0-9]{1,2}$|^OpenSearch_…$|^OS_…$`), so one release has two spellings here
/// and both name the OpenSearch line.
const OPENSEARCH_RELEASE_PREFIX_SHORT: &str = "OS_";

/// `instance_type` as the shared catalog spells it: the same family and the same size with
/// this surface's trailing token read as the catalog's.
///
/// A value not carrying this surface's token is spelled some other way already and is handed
/// over as written, so nothing is invented for a value that names no instance type at all —
/// the catalog then publishes no entry for it and every answer below says so.
pub fn catalog_instance_type(instance_type: &str) -> String {
    match instance_type.strip_suffix(INSTANCE_TYPE_TOKEN) {
        Some(head) => format!("{head}{CATALOG_INSTANCE_TYPE_TOKEN}"),
        None => instance_type.to_string(),
    }
}

/// The engine release `version` names, read apart by the shared catalog, or `None` for a
/// value that names no release at all.
///
/// This surface spells a release of the Elasticsearch line as a bare `X.Y` and the catalog
/// spells it with the engine's name, so the name is supplied here; a release of the
/// OpenSearch line is spelled the same on both, under either of the two prefixes this
/// surface's pattern admits. One release, several spellings, and the catalog is asked about
/// it under the one it states.
pub fn catalog_engine_version(version: &str) -> Option<opensearch::EngineVersion> {
    let spelled = match version.strip_prefix(OPENSEARCH_RELEASE_PREFIX_SHORT) {
        Some(release) => format!("{OPENSEARCH_RELEASE_PREFIX}{release}"),
        None if version.starts_with(OPENSEARCH_RELEASE_PREFIX) => version.to_string(),
        None => format!("{ELASTICSEARCH_RELEASE_PREFIX}{version}"),
    };
    opensearch::parse_engine_version(&spelled)
}

/// Whether the service publishes `instance_type` at all, whatever the release: the shared
/// catalog is the record of which instance types exist, so a value it carries no entry for
/// names no instance type.
pub fn publishes_instance_type(instance_type: &str) -> bool {
    opensearch::publishes_instance_type(&catalog_instance_type(instance_type))
}

/// Whether `version` offers `instance_type` — whether that release runs that hardware at
/// all, which the catalog's published release scope for the type decides.
pub fn offers_instance_type(version: opensearch::EngineVersion, instance_type: &str) -> bool {
    opensearch::offers_instance_type(version, &catalog_instance_type(instance_type))
}

/// The modelled refusal for an instance type the engine release in play does not offer:
/// `InvalidTypeException`, "an exception for trying to create or access sub-resource that is
/// either invalid or not supported", which this model classifies with HTTP 409.
///
/// The sentence is the service's own for that pairing — one wording for both of its API
/// surfaces, so it is taken from the shared statement of it rather than written again — and
/// the type is echoed exactly as this request carried it.
pub fn invalid_instance_type(named: &str) -> InvalidTypeException {
    InvalidTypeException {
        message: opensearch::invalid_instance_type(named).message,
    }
}

/// The refusal for `instance_type` when `version` does not offer it, and `None` when the
/// pairing is one the service offers (and for a request naming no type, which pairs nothing
/// with the release).
///
/// An instance family the service introduced for a later release cannot run an earlier one,
/// and a size it offers only up to a release cannot run a later one, so such a pairing names
/// a cluster the service never provisions and has no limits to report.
pub fn unoffered_instance_type_refusal(
    version: opensearch::EngineVersion,
    instance_type: Option<&str>,
) -> Option<InvalidTypeException> {
    let instance_type = instance_type?;
    (!offers_instance_type(version, instance_type)).then(|| invalid_instance_type(instance_type))
}

/// Every limit `instance_type` publishes, keyed by the node role it applies to: the
/// `LimitsByRole` map `DescribeElasticsearchInstanceTypeLimits` answers with.
///
/// The map's own documentation names the roles it is keyed by — `data`, `master` and
/// `ultra_warm` — and which of them an instance of a family can take is the catalog's
/// answer, so a warm-tier type publishes the warm entry alone and a hot-tier one publishes
/// the data and master entries. An instance type the catalog publishes no entry for
/// publishes no limit either, which is an empty map and not a fabricated one.
pub fn instance_type_limits(instance_type: &str) -> HashMap<String, Limits> {
    opensearch::instance_type_limits(&catalog_instance_type(instance_type))
        .into_iter()
        .map(|(role, limits)| (role, declared_limits(limits)))
        .collect()
}

/// One role's `Limits` restated in the shape THIS model declares.
fn declared_limits(limits: os::Limits) -> Limits {
    Limits {
        storage_types: limits
            .storage_types
            .map(|types| types.into_iter().map(declared_storage_type).collect()),
        instance_limits: limits.instance_limits.map(declared_instance_limits),
        additional_limits: limits
            .additional_limits
            .map(|limits| limits.into_iter().map(declared_additional_limit).collect()),
    }
}

/// One published storage type, restated.
fn declared_storage_type(storage_type: os::StorageType) -> StorageType {
    StorageType {
        storage_type_name: storage_type.storage_type_name,
        storage_sub_type_name: storage_type.storage_sub_type_name,
        storage_type_limits: storage_type
            .storage_type_limits
            .map(|limits| limits.into_iter().map(declared_storage_type_limit).collect()),
    }
}

/// One storage limit, restated.
fn declared_storage_type_limit(limit: os::StorageTypeLimit) -> StorageTypeLimit {
    StorageTypeLimit {
        limit_name: limit.limit_name,
        limit_values: limit.limit_values,
    }
}

/// One role's instance-count limits, restated.
fn declared_instance_limits(limits: os::InstanceLimits) -> InstanceLimits {
    InstanceLimits {
        instance_count_limits: limits
            .instance_count_limits
            .map(|counts| InstanceCountLimits {
                minimum_instance_count: counts.minimum_instance_count,
                maximum_instance_count: counts.maximum_instance_count,
            }),
    }
}

/// One additional limit of a role, restated.
fn declared_additional_limit(limit: os::AdditionalLimit) -> AdditionalLimit {
    AdditionalLimit {
        limit_name: limit.limit_name,
        limit_values: limit.limit_values,
    }
}
