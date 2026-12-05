// SPDX-License-Identifier: CC0-1.0

//! Whether the tags one usage allocation carries are a tag set at all.
//!
//! A `UsageAllocation` splits a share of the reported quantity and names that share with
//! `Tags` (`smithy_query(query="shape", shape="UsageAllocation")`). A tag names one
//! dimension of the split once: two tags of ONE allocation that repeat a key name it twice
//! and leave the share described by neither, so the allocation is not a tag set and the
//! request carrying it is refused as the invalid tag it holds — `InvalidTagException`, "The
//! tag is invalid, or the number of tags is greater than 5" — before anything the request
//! identifies is resolved.
//!
//! How MANY tags one allocation may carry, and what each key and value may say, the model
//! already states (`Tags` is `@length` 0..5 and `TagKey` / `TagValue` carry `@pattern`s), so
//! the boundary walk refuses those and they never reach here. Uniqueness ACROSS allocations
//! is a different rule with a different error — each allocation must carry a distinct tag set
//! ([`crate::state::allocations_problem`]) — so the two are stated apart.

use ::service_common::validation::{rendered_list, rendered_record};

use crate::ops::types::UsageAllocation;

/// What a caller whose allocation names one tag key twice is told, up to the tags that
/// allocation carried.
///
/// Fixed text as recorded, down to the punctuation of the trailing colon; the only variable
/// part is the tag list the request carried, which is why the sentence says "one of the usage
/// allocation" rather than naming a position.
const DUPLICATE_TAG_KEYS_MESSAGE: &str = "Tag keys are not unique in one of the usage allocation";

/// Why the tags one of `allocations` carries are not a tag set, or `None` when every
/// allocation's keys are distinct.
///
/// The sentence quotes the offending allocation's tags as the request carried them, in the
/// form a modelled structure is printed in ([`rendered_record`]), so a caller reading the
/// refusal sees the tags it sent.
#[must_use]
pub fn allocation_tags_problem(allocations: &[UsageAllocation]) -> Option<String> {
    for allocation in allocations {
        let tags = allocation.tags.as_deref().unwrap_or_default();
        let mut keys: Vec<&str> = tags.iter().map(|tag| tag.key.as_str()).collect();
        let named = keys.len();
        keys.sort_unstable();
        keys.dedup();
        if keys.len() == named {
            continue;
        }
        let quoted: Vec<String> = tags
            .iter()
            .map(|tag| rendered_record("Tag", &[("key", &tag.key), ("value", &tag.value)]))
            .collect();
        let elements: Vec<&str> = quoted.iter().map(String::as_str).collect();
        return Some(format!(
            "{DUPLICATE_TAG_KEYS_MESSAGE}: {}",
            rendered_list(&elements)
        ));
    }
    None
}
