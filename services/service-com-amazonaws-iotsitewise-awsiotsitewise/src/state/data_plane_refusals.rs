// SPDX-License-Identifier: CC0-1.0

//! What the single-property reads of the DATA endpoint refuse a request with
//! before they reach a series: how a request NAMES the data stream it reads, and
//! the window it reads over.
//!
//! Both rules belong to the whole family rather than to one operation —
//! `GetAssetPropertyValue`, `GetAssetPropertyValueHistory`,
//! `GetAssetPropertyAggregates` and `GetInterpolatedAssetPropertyValues` each
//! document the same two sentences — so each is stated ONCE here and called from
//! every reader, which is what keeps the four from diagnosing one mistake four
//! ways.

/// WHICH data stream a single-property read is addressed to.
///
/// "To identify an asset property, you must specify one of the following: The
/// assetId and propertyId of an asset property. A propertyAlias" (the
/// documentation every reader of this family carries): the two forms are
/// alternatives, so exactly one of them names the stream and the resolution of
/// each is the reader's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropertyReference<'a> {
    /// The `(assetId, propertyId)` pair of an asset property, each exactly as the
    /// request spelled it.
    Pair {
        /// The asset half of the pair.
        asset: &'a str,
        /// The property half of the pair.
        property: &'a str,
    },
    /// The alias of a data stream, whether an asset property carries it or not.
    Alias(&'a str),
}

/// The sentence a read naming the alias ALONGSIDE both ids is refused with: it
/// has over-specified the stream, and the service states which combinations are
/// allowed instead. Entirely fixed text, naming nothing of the request.
pub const ALL_THREE_CANNOT_BE_PROVIDED: &str = "Either an alias can be provided OR both \
                                                property ID and asset ID. All three cannot be \
                                                provided.";

/// The sentence a read that has NOT named a stream is refused with: the pair is
/// incomplete (or absent altogether), and no alias stands in for it. Entirely
/// fixed text, naming nothing of the request.
///
/// A DIFFERENT diagnosis from [`ALL_THREE_CANNOT_BE_PROVIDED`], because it is a
/// different mistake: a client has to be able to tell "you named too much" from
/// "you named too little".
pub const BOTH_IDS_OR_AN_ALIAS: &str = "Both property ID and asset ID are required. \
                                        Alternatively, an alias must be provided if the IDs \
                                        are absent.";

/// The stream `asset_id`, `property_id` and `property_alias` name together, or
/// the sentence the read is refused with.
///
/// The two forms are ALTERNATIVES, so the complete pair alone and the alias alone
/// each name a stream and anything else is one of the two mistakes above: naming
/// the alias beside a complete pair is over-specification
/// ([`ALL_THREE_CANNOT_BE_PROVIDED`]), and everything else — half a pair, half a
/// pair beside an alias, or nothing at all — has not named a stream
/// ([`BOTH_IDS_OR_AN_ALIAS`]).
pub fn property_reference<'a>(
    asset_id: Option<&'a str>,
    property_id: Option<&'a str>,
    property_alias: Option<&'a str>,
) -> Result<PropertyReference<'a>, &'static str> {
    match (asset_id, property_id, property_alias) {
        (Some(asset), Some(property), None) => Ok(PropertyReference::Pair { asset, property }),
        (None, None, Some(alias)) => Ok(PropertyReference::Alias(alias)),
        (Some(_), Some(_), Some(_)) => Err(ALL_THREE_CANNOT_BE_PROVIDED),
        _ => Err(BOTH_IDS_OR_AN_ALIAS),
    }
}

/// The sentence a read whose window does not OPEN before it CLOSES is refused
/// with — a start after the end, and a start equal to it — on every reader of
/// this family that takes a window. Entirely fixed text, naming neither bound.
///
/// A window whose bounds are the same instant names no range at all, so it is the
/// same mistake as a reversed one rather than an empty answer: the readers refuse
/// it before any selection, aggregation or interpolation runs.
pub const START_DATE_MUST_BE_BEFORE_END_DATE: &str = "Start date must be before end date.";

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the complete pair alone and the alias alone each name a stream;
    /// naming the alias beside a complete pair is refused as over-specification
    /// and every other combination as a stream that was never named.
    ///
    /// The rows are every combination of the three members being present or
    /// absent, so the classification is pinned over the whole input class rather
    /// than over the combinations one recording carried.
    #[test]
    fn the_two_identification_forms_are_alternatives() {
        let asset = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
        let property = "11111111-2222-4333-8444-555555555555";
        let alias = "/company/windfarm/3/turbine/7/temperature";
        // (case, assetId, propertyId, propertyAlias, what the read is answered)
        type Row<'a> = (&'a str, bool, bool, bool, Result<PropertyReference<'a>, &'a str>);
        let rows: [Row<'_>; 8] = [
            (
                "the pair alone",
                true,
                true,
                false,
                Ok(PropertyReference::Pair { asset, property }),
            ),
            (
                "the alias alone",
                false,
                false,
                true,
                Ok(PropertyReference::Alias(alias)),
            ),
            (
                "all three",
                true,
                true,
                true,
                Err(ALL_THREE_CANNOT_BE_PROVIDED),
            ),
            (
                "an asset id with no property id",
                true,
                false,
                false,
                Err(BOTH_IDS_OR_AN_ALIAS),
            ),
            (
                "a property id with no asset id",
                false,
                true,
                false,
                Err(BOTH_IDS_OR_AN_ALIAS),
            ),
            (
                "an asset id beside an alias",
                true,
                false,
                true,
                Err(BOTH_IDS_OR_AN_ALIAS),
            ),
            (
                "a property id beside an alias",
                false,
                true,
                true,
                Err(BOTH_IDS_OR_AN_ALIAS),
            ),
            (
                "nothing at all",
                false,
                false,
                false,
                Err(BOTH_IDS_OR_AN_ALIAS),
            ),
        ];
        for (case, names_asset, names_property, names_alias, expected) in rows {
            let actual = property_reference(
                names_asset.then_some(asset),
                names_property.then_some(property),
                names_alias.then_some(alias),
            );
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
