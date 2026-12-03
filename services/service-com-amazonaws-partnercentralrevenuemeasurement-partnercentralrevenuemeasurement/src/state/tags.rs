// SPDX-License-Identifier: CC0-1.0

//! The tag plane: which resource a `ResourceARN` names, and the tag set that
//! resource holds.
//!
//! `TagResource` / `UntagResource` / `ListTagsForResource` address a resource by
//! ARN rather than by catalog and id, and the one `ResourceARN` shape admits the
//! ARN of either resource this service holds — a revenue attribution or a
//! marketplace revenue share (`@pattern
//! ^arn:aws:partnercentral:[a-z0-9-]+:[0-9]{12}:catalog/[a-zA-Z]+/(revenue-attribution/[a-zA-Z0-9-]+|marketplace-revenue-share/mrs-[a-z0-9]{13})$`).
//! So the tags live where the resource lives — `RevenueAttribution::tags` and
//! `MarketplaceRevenueShare::tags`, the same fields a create writes — and this
//! module is only the reading of the ARN's own resource path — its six fields
//! are read by `service-common`'s one ARN parse — and the set algebra over one
//! tag list.
//!
//! Tagging does NOT write a revision: `Tags` is not a revisioned member of
//! either resource (no revisioned read answers it, and neither resource's
//! revision history holds one), so a tag write leaves every revisioned read
//! exactly as it was.

use crate::ops::types::{Tag, ValidationException};
use crate::state::attributions::REVENUE_ATTRIBUTION_RESOURCE;
use crate::state::{
    field_validation, CatalogName, MARKETPLACE_REVENUE_SHARE_RESOURCE, SHARE_ID_PREFIX,
};

/// The most tags one resource holds at once: `TagList`'s own `@length 1..200`
/// maximum, which bounds the set a resource can carry however many writes build
/// it up.
pub const MAX_TAGS_PER_RESOURCE: usize = 200;

/// The input member a tag write carries its tags in, as the wire spells it
/// (`TagResourceInput.tags`).
const TAGS_MEMBER: &str = "tags";

/// Which resource a `ResourceARN` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaggedResource {
    /// A revenue attribution in `catalog`, by its `ra-…` id.
    Attribution {
        catalog: CatalogName,
        attribution_id: String,
    },
    /// A marketplace revenue share in `catalog`, by its `mrs-…` id.
    Share {
        catalog: CatalogName,
        share_id: String,
    },
}

/// The resource `arn` names, or `None` when no resource of this service could
/// wear that ARN.
///
/// The ARN itself is read through `service-common`'s one ARN parse, which owns
/// the six-field grammar and the vendor field that says whose resource an ARN
/// addresses; what is left here is this service's own resource path,
/// `catalog/<Catalog>/<kind>/<id>`. A catalog segment outside `CatalogName`
/// names no resource, because the two catalogs are this service's whole
/// namespace.
pub fn parse_resource_arn(arn: &str) -> Option<TaggedResource> {
    let parsed = ::service_common::arn::parse_of(arn, crate::state::ARN_SERVICE)?;
    let mut parts = parsed.resource.split('/');
    let (Some("catalog"), Some(catalog), Some(kind), Some(id), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return None;
    };
    let catalog = CatalogName::from_wire(catalog)?;
    match kind {
        REVENUE_ATTRIBUTION_RESOURCE => Some(TaggedResource::Attribution {
            catalog,
            attribution_id: id.to_string(),
        }),
        MARKETPLACE_REVENUE_SHARE_RESOURCE if id.starts_with(SHARE_ID_PREFIX) => {
            Some(TaggedResource::Share {
                catalog,
                share_id: id.to_string(),
            })
        }
        _ => None,
    }
}

/// The modelled 404 for an ARN that names no resource this service holds, worded
/// as the resource reads of this service word a miss.
pub fn tagged_resource_not_found(arn: &str) -> crate::ops::types::ResourceNotFoundException {
    crate::state::not_found(format!(
        "We couldn't find resource '{arn}'. Verify the ARN and try again."
    ))
}

/// Add `incoming` to `held`, replacing the value of a key already there.
///
/// A key appearing twice in ONE request is refused rather than silently
/// collapsed: the caller asked for two values for one key and cannot be told
/// which one won. A write that would carry the resource past
/// [`MAX_TAGS_PER_RESOURCE`] is refused as a whole, so a partially applied tag
/// set is never stored.
pub fn apply_tags(held: &mut Vec<Tag>, incoming: &[Tag]) -> Result<(), ValidationException> {
    let mut seen: Vec<&str> = Vec::with_capacity(incoming.len());
    for tag in incoming {
        if seen.contains(&tag.key.as_str()) {
            return Err(field_validation(
                "REQUEST_VALIDATION_FAILED",
                "DUPLICATE_VALUE",
                TAGS_MEMBER,
                format!("tag key {:?} appears more than once in this request", tag.key),
            ));
        }
        seen.push(tag.key.as_str());
    }
    let added = incoming
        .iter()
        .filter(|tag| !held.iter().any(|existing| existing.key == tag.key))
        .count();
    if held.len() + added > MAX_TAGS_PER_RESOURCE {
        return Err(field_validation(
            "REQUEST_VALIDATION_FAILED",
            "TOO_MANY_VALUES",
            TAGS_MEMBER,
            format!("a resource holds at most {MAX_TAGS_PER_RESOURCE} tags"),
        ));
    }
    for tag in incoming {
        match held.iter_mut().find(|existing| existing.key == tag.key) {
            Some(existing) => existing.value = tag.value.clone(),
            None => held.push(tag.clone()),
        }
    }
    Ok(())
}

/// Remove every tag whose key is in `keys`. A key the resource does not hold is
/// not an error: removing it leaves the set it already was, which is what makes
/// the call idempotent.
pub fn remove_tags(held: &mut Vec<Tag>, keys: &[String]) {
    held.retain(|tag| !keys.contains(&tag.key));
}
