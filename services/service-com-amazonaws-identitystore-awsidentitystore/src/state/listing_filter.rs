// SPDX-License-Identifier: CC0-1.0

//! The single-`Filter` rule `ListUsers` and `ListGroups` share, in ONE place.
//!
//! Both listings take the same (deprecated) `Filters` member — a list of
//! `length 0..1` whose element names an attribute and the value to search it for
//! (`smithy_query(query="shape",shape="Filters,Filter")`) — and both answer one rule for
//! it: the request carries at most one filter, a filter naming an attribute path other
//! than the one its listing searches is a syntax error in the request rather than a
//! listing of nothing, and a filter that names the supported path keeps the records whose
//! attribute holds its value.
//!
//! What each listing is of — the records, the accessor that reads the attribute off one,
//! the operation named in the refusal and which attribute path it searches — stays per
//! operation, exactly as the paged walk the listings share keeps its records and renderer
//! per operation ([`super::page_of`]). The rule itself lives here, so the two listings
//! cannot drift in which filters they accept or how they word the refusal.

use super::{identity_names_match, validation};
use crate::ops::types::{Filter, ValidationException};

/// The filter a listing request carries, once the rule has accepted it.
///
/// Built by [`ListingFilter::resolve`] from the request ALONE — before any state is
/// touched — so the refusal a filter earns is the answer whether or not the identifier
/// beside it names a store this emulator holds. A request with no filter, or with the
/// empty `Filters` list the modelled lower bound admits, selects every record.
#[derive(Debug, Clone, Copy)]
pub struct ListingFilter<'a> {
    /// The one filter the request carried, or `None` when it carried none.
    filter: Option<&'a Filter>,
}

impl<'a> ListingFilter<'a> {
    /// The filter `filters` carries for the listing `operation`, which searches
    /// `supported_attribute_path` and nothing else.
    ///
    /// Only the FIRST element is read: the modelled `Filters` list is `length 0..1`, so a
    /// request cannot carry a second filter past the request boundary. A filter naming
    /// another attribute path is refused with a `ValidationException`; the path is
    /// compared case-insensitively because SCIM attribute names are case-insensitive (RFC
    /// 7643 §2.1, "Attribute names are case insensitive"), as `GetGroupId` already reads
    /// its `UniqueAttribute` path, so `username` names the same attribute as `UserName`.
    pub fn resolve(
        filters: Option<&'a [Filter]>,
        operation: &str,
        supported_attribute_path: &str,
    ) -> Result<Self, ValidationException> {
        let filter = filters.unwrap_or_default().first();
        if let Some(filter) = filter {
            if !filter
                .attribute_path
                .eq_ignore_ascii_case(supported_attribute_path)
            {
                return Err(validation(format!(
                    "AttributePath {:?} is not an attribute {operation} can filter on; \
                     the supported attribute path is {supported_attribute_path}",
                    filter.attribute_path
                )));
            }
        }
        Ok(Self { filter })
    }

    /// Whether a record whose attributes `attribute_of` reads is selected by this filter.
    ///
    /// `attribute_of` is handed the filter's own attribute path and answers what the
    /// record holds at it. A record that holds nothing there is not selected, and an
    /// absent filter selects every record. The value is compared the way every other claim
    /// on an identity name is ([`identity_names_match`]): the one attribute either listing
    /// searches is the record's NAME — a `UserName` or a `DisplayName` — which is not
    /// case-exact, so the filter selects the record that HOLDS the name rather than the
    /// records that spell it a particular way.
    ///
    /// `'r` is the RECORD's lifetime: the accessor answers with a reference into the
    /// record it read, which lives as long as the state the caller holds locked and no
    /// longer, so it is a parameter of this method rather than bound to the path it was
    /// handed.
    pub fn matches<'r>(&self, attribute_of: impl FnOnce(&str) -> Option<&'r str>) -> bool {
        self.filter.is_none_or(|filter| {
            attribute_of(&filter.attribute_path)
                .is_some_and(|value| identity_names_match(value, &filter.attribute_value))
        })
    }
}
