// SPDX-License-Identifier: CC0-1.0

//! The Region a global-endpoint request names, judged BEFORE the endpoint is
//! resolved.
//!
//! RULE: a member documented as an Amazon Web Services Region has to NAME one. A
//! value that satisfies the member's modelled grammar but names no Region
//! addresses nothing — there is no such Region to hold an endpoint, in this
//! account or any other — so it is a bad REQUEST, refused on the input rather
//! than answered as a resource that does not exist there.
//!
//! The model cannot express it: `HomeRegion` is `@length 9..20` with
//! `@pattern ^[\-a-z0-9]+$` (`smithy_query(query="shape", shape="HomeRegion")`),
//! which admits any lowercase hyphenated run of that length, so the boundary
//! passes a value no Region answers to and the set has to be read here. The set
//! is the shared catalog `emulator_telemetry::policy::KNOWN_REGIONS` ("every AWS
//! region the wire may carry, sorted for binary search"), already a dependency of
//! this crate, rather than a list copied into this service — so the Regions this
//! service admits cannot drift from the ones the rest of the emulator knows. The
//! lookup is the binary search that ordering is maintained for.
//!
//! The refusal names the PARAMETER and stops there: the service discloses nothing
//! about what is wrong with a Region it does not know — not the value submitted,
//! not the set that was expected — so the message is the subject clause alone
//! ([`super::parameter_not_valid`]).

/// Whether `value` names an Amazon Web Services Region.
///
/// The comparison is exact: a Region name is a fixed lowercase token, which is
/// also all `HomeRegion`'s modelled pattern admits.
pub fn is_aws_region(value: &str) -> bool {
    ::emulator_telemetry::policy::KNOWN_REGIONS
        .binary_search(&value)
        .is_ok()
}

/// Why the `HomeRegion` a request named is not a Region, or `None` when it names
/// one — or when the request named none, which addresses the Region the call
/// itself was signed for ([`super::endpoint_region`]).
///
/// Reached by every operation of this service that takes the member, so one
/// value is refused the same way whichever read carried it.
pub fn home_region_violation(home_region: Option<&str>) -> Option<String> {
    home_region
        .filter(|region| !is_aws_region(region))
        .map(|_| super::parameter_not_valid("HomeRegion"))
}

#[cfg(test)]
mod tests {
    //! The rule over a SET of values. It is driven through real requests, on both
    //! operations that take the member, in `tests/all/malformed_input_refusals.rs`.

    use super::*;

    /// A value names a Region exactly when the shared catalog holds it: Regions
    /// from several partitions, and values the member's modelled grammar admits
    /// that name no Region at all.
    #[test]
    fn only_a_region_of_the_shared_catalog_is_a_region() {
        let rows: [(&str, &str, bool); 9] = [
            ("the oldest commercial Region", "us-east-1", true),
            ("a Region with a two-word area", "ap-southeast-4", true),
            ("a Region of another partition", "cn-north-1", true),
            ("a GovCloud Region", "us-gov-west-1", true),
            ("a lowercase run of the modelled length", "aaaaaaaaa", false),
            ("a plausible but unpublished Region", "us-east-9", false),
            ("a Region name with a trailing hyphen", "us-east-1-", false),
            ("an area with no number", "us-east", false),
            ("the empty value", "", false),
        ];
        for (case, value, expected) in rows {
            let named = is_aws_region(value);
            assert_eq!(
                named, expected,
                "case {case:?}: expected is_aws_region to be {expected}, got {named}"
            );
            let refusal = home_region_violation(Some(value));
            assert_eq!(
                refusal.is_none(),
                expected,
                "case {case:?}: expected a refusal {}, got {refusal:?}",
                if expected { "to be absent" } else { "to be stated" }
            );
        }
        assert_eq!(
            home_region_violation(None),
            None,
            "a read naming no HomeRegion addresses the Region it was signed for"
        );
    }

    /// The refusal is the subject clause alone, naming the member.
    #[test]
    fn the_refusal_names_the_member_and_no_reason() {
        assert_eq!(
            home_region_violation(Some("aaaaaaaaa")).as_deref(),
            Some("Parameter HomeRegion is not valid."),
            "the refusal states the member and discloses no reason"
        );
    }
}
