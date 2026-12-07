// SPDX-License-Identifier: CC0-1.0

//! The Availability Zones a Region exposes, by name.
//!
//! A report that offers a resource "in the zones of this Region" — an orderable DB instance
//! option, a cluster's placement — names them, so the names have to be the Region's own:
//! most Regions expose three zones, several expose more, and a Region's zone letters are not
//! always the first letters of the alphabet. A report that assumed three letters refused a
//! zone that is in fact orderable in the Region, and offered one that is not.

/// The zone letters a Region exposes when its own entry does not say otherwise: every AWS
/// Region exposes at least three zones, named `<region><letter>`.
const DEFAULT_ZONE_LETTERS: &[&str] = &["a", "b", "c"];

/// The Regions whose published zone names are NOT the default three, with the letters they
/// expose, in the order AWS lists them.
///
/// Source: the zone names AWS publishes for each Region ("Regions and Zones", and the
/// `DescribeAvailabilityZones` answer for the Region). Only the Regions that differ are
/// listed; every other Region answers [`DEFAULT_ZONE_LETTERS`], so this table states a
/// difference rather than restating the rule.
const ZONE_LETTERS: &[(&str, &[&str])] = &[
    // The oldest Region, which exposes six zones.
    ("us-east-1", &["a", "b", "c", "d", "e", "f"]),
    ("us-west-2", &["a", "b", "c", "d"]),
    // A Region whose second letter names no zone: its three zones are 1a, 1c and 1d.
    ("ap-northeast-1", &["a", "c", "d"]),
];

/// The Availability Zone NAMES of `region`, in the order AWS lists them.
///
/// Matching is case-insensitive, as a Region name read off a credential scope is.
pub fn availability_zones(region: &str) -> Vec<String> {
    zone_letters(region)
        .iter()
        .map(|letter| format!("{region}{letter}"))
        .collect()
}

/// The ZONE GROUP the Availability Zones of `region` belong to: `<region>-zg-1`.
///
/// A zone group gathers the zones a Region exposes together, and the standard zones of a
/// Region are all in its first group. The form is the one the EC2
/// `DescribeAvailabilityZones` `group-name` filter documents — "The name of the zone group
/// for the Availability Zone (for example, us-east-1-zg-1)" — so a report that names the
/// group of a Region's zones, whichever service reports it, names it the same way.
pub fn zone_group(region: &str) -> String {
    format!("{region}-zg-1")
}

/// Whether `zone` NAMES an Availability Zone that exists: the Region its name begins with
/// publishes a zone with that letter.
///
/// A zone name is `<region><letter>`, so the name carries both the Region it belongs to and
/// the letter within it; a value whose letter that Region does not publish — and a value
/// that is not of that form at all — names no zone. Matching is case-insensitive, as a
/// Region name read off a credential scope is.
pub fn is_availability_zone(zone: &str) -> bool {
    split_zone(zone).is_some_and(|(region, letter)| {
        zone_letters(region)
            .iter()
            .any(|published| published.eq_ignore_ascii_case(letter))
    })
}

/// The Region part of an Availability Zone name, or `None` for a value that is not of the
/// `<region><letter>` form (the Region part ends in the Region's number).
pub fn region_of_zone(zone: &str) -> Option<&str> {
    split_zone(zone).map(|(region, _)| region)
}

/// `zone` split into its Region part and its zone letter(s): the name up to and including
/// the Region's trailing number, and the letters after it.
fn split_zone(zone: &str) -> Option<(&str, &str)> {
    let last_digit = zone.rfind(|c: char| c.is_ascii_digit())?;
    let (region, letter) = zone.split_at(last_digit + 1);
    (!letter.is_empty() && letter.chars().all(|c| c.is_ascii_alphabetic()))
        .then_some((region, letter))
}

/// A Region's ZONE-ID prefix: its leading component, then every further component
/// abbreviated by [`abbreviate_region_component`] — `us-east-1` -> `use1`,
/// `ap-northeast-2` -> `apne2`, `us-gov-west-1` -> `usgw1`.
///
/// The form is the one AWS publishes for a zone id: "the ID of the Availability Zone (for
/// example, `use1-az1`)", whose first component names the Region the zone is in. A service
/// that reports or judges a zone id therefore reads the Region out of it the same way,
/// wherever it does so.
///
/// One service still carries its own copy of this reading, written before this module held it
/// and pinned by its own suite: `service-com-amazonaws-ec2-amazonec2`
/// (`state::zone_id_prefix`, with the same components and the same abbreviations). It is to be
/// MIGRATED onto this module rather than copied again.
pub fn zone_id_prefix(region: &str) -> String {
    let parts: Vec<&str> = region.split('-').filter(|part| !part.is_empty()).collect();
    let Some((first, rest)) = parts.split_first() else {
        return region.replace('-', "");
    };
    let mut prefix = String::from(*first);
    for part in rest {
        prefix.push_str(&abbreviate_region_component(part));
    }
    prefix
}

/// One component of a Region name as it appears in a zone id: a number is kept whole, a
/// compound cardinal direction keeps one letter per direction (`northeast` -> `ne`), and
/// anything else keeps its first character.
fn abbreviate_region_component(part: &str) -> String {
    if part.bytes().all(|byte| byte.is_ascii_digit()) {
        return part.to_string();
    }
    match part {
        "northeast" => "ne".to_string(),
        "northwest" => "nw".to_string(),
        "southeast" => "se".to_string(),
        "southwest" => "sw".to_string(),
        other => other.chars().take(1).collect(),
    }
}

/// The zone LETTERS of `region`: its own entry when [`ZONE_LETTERS`] carries one, else
/// [`DEFAULT_ZONE_LETTERS`].
pub fn zone_letters(region: &str) -> &'static [&'static str] {
    ZONE_LETTERS
        .iter()
        .find(|(named, _)| named.eq_ignore_ascii_case(region))
        .map(|(_, letters)| *letters)
        .unwrap_or(DEFAULT_ZONE_LETTERS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Region's zones are named `<region><letter>` over the letters that Region exposes:
    /// the published list where there is one, three zones otherwise.
    #[test]
    fn a_regions_zones_are_its_published_ones() {
        let cases: &[(&str, &[&str])] = &[
            (
                "us-east-1",
                &[
                    "us-east-1a",
                    "us-east-1b",
                    "us-east-1c",
                    "us-east-1d",
                    "us-east-1e",
                    "us-east-1f",
                ],
            ),
            (
                "us-west-2",
                &["us-west-2a", "us-west-2b", "us-west-2c", "us-west-2d"],
            ),
            (
                "ap-northeast-1",
                &["ap-northeast-1a", "ap-northeast-1c", "ap-northeast-1d"],
            ),
            // A Region this table does not name exposes the default three.
            ("eu-west-1", &["eu-west-1a", "eu-west-1b", "eu-west-1c"]),
            ("eu-central-1", &["eu-central-1a", "eu-central-1b", "eu-central-1c"]),
        ];
        for (region, expected) in cases {
            let zones = availability_zones(region);
            assert_eq!(
                zones, *expected,
                "case {region}: expected zones {expected:?}, got {zones:?}"
            );
        }
        assert_eq!(
            zone_letters("US-WEST-2"),
            zone_letters("us-west-2"),
            "a Region read off a credential scope matches whatever its case"
        );
    }

    /// A value names an Availability Zone exactly when the Region its name begins with
    /// publishes a zone with that letter — the published lists above, not "any letter".
    #[test]
    fn a_value_names_a_zone_only_when_its_region_publishes_that_letter() {
        // Rows differ along what the rule generalises over: a Region with the default three
        // letters, one with more, one whose second letter names no zone, a letter past the
        // published list, a Region outside the commercial partition, a case-shifted name,
        // and values that are not zone names at all.
        let cases: &[(&str, bool)] = &[
            ("eu-west-1a", true),
            ("eu-west-1c", true),
            ("eu-west-1d", false),
            ("us-east-1f", true),
            ("us-west-2d", true),
            ("us-west-2e", false),
            ("us-west-2z", false),
            ("ap-northeast-1c", true),
            ("ap-northeast-1b", false),
            ("us-gov-west-1a", true),
            ("US-WEST-2A", true),
            ("us-west-2", false),
            ("us-west-2-", false),
            ("", false),
            ("not-a-zone", false),
        ];
        for (zone, expected) in cases {
            let named = is_availability_zone(zone);
            assert_eq!(
                named, *expected,
                "case {zone:?}: expected is_availability_zone {expected}, got {named}"
            );
        }
        assert_eq!(
            region_of_zone("ap-southeast-4b"),
            Some("ap-southeast-4"),
            "a zone name carries the Region it belongs to"
        );
        assert_eq!(
            region_of_zone("ap-southeast-4"),
            None,
            "a Region name is not a zone name"
        );
    }

    /// The zone group of a Region's Availability Zones is that Region's first group,
    /// whatever the Region: the rule is the Region name followed by the group suffix, not
    /// a table of Regions.
    #[test]
    fn a_regions_zones_belong_to_its_first_zone_group() {
        // Rows differ along the shape of the Region name: a three-part name, a four-part
        // one, a Region outside the commercial partition, and one this module's zone-letter
        // table says nothing about.
        let cases: &[(&str, &str)] = &[
            ("us-east-1", "us-east-1-zg-1"),
            ("us-west-2", "us-west-2-zg-1"),
            ("ap-southeast-4", "ap-southeast-4-zg-1"),
            ("eu-central-1", "eu-central-1-zg-1"),
            ("us-gov-west-1", "us-gov-west-1-zg-1"),
            ("cn-north-1", "cn-north-1-zg-1"),
        ];
        for (region, expected) in cases {
            let group = zone_group(region);
            assert_eq!(
                group, *expected,
                "case {region}: expected zone group {expected}, got {group}"
            );
        }
    }

    /// A Region's zone-id prefix is its leading component followed by one abbreviation per
    /// further component: the rule, not a table of Regions.
    #[test]
    fn a_regions_zone_id_prefix_abbreviates_its_components() {
        // Rows differ along the shape of the Region name: a plain cardinal direction, a
        // compound one, a four-part name outside the commercial partition, a Region in
        // another partition, and a value that is not a Region name at all.
        let cases: &[(&str, &str)] = &[
            ("us-east-1", "use1"),
            ("us-east-2", "use2"),
            ("us-west-2", "usw2"),
            ("eu-west-1", "euw1"),
            ("eu-central-1", "euc1"),
            ("ap-northeast-2", "apne2"),
            ("ap-southeast-4", "apse4"),
            ("ap-south-1", "aps1"),
            ("us-gov-west-1", "usgw1"),
            ("cn-north-1", "cnn1"),
            ("", ""),
        ];
        for (region, expected) in cases {
            let prefix = zone_id_prefix(region);
            assert_eq!(
                prefix, *expected,
                "case {region:?}: expected the zone-id prefix {expected:?}, got {prefix:?}"
            );
        }
    }
}
