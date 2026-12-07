// SPDX-License-Identifier: CC0-1.0

//! Which ZONE a directory bucket can be placed in, and what its NAME may be.
//!
//! A directory bucket is placed in ONE zone, and the zone is stated twice: in the
//! `CreateBucketConfiguration$Location` — "for directory buckets, the name of the location is
//! the Zone ID of the Availability Zone (AZ) or Local Zone (LZ) where the bucket will be
//! created. An example AZ ID value is `usw2-az1`" (`LocationInfo$Name`) — and in the bucket's
//! own name, which is `<base>--<zone-id>--x-s3` (Amazon S3 User Guide, *Directory bucket
//! naming rules*). Two things therefore have to hold before a bucket can come into being:
//! the NAME has to be one those rules admit, and the ZONE has to be a zone of the endpoint's
//! Region that S3 Express One Zone is actually offered in, of the kind the location states.
//!
//! Both are read here rather than in the create, so the one reading serves the create that
//! places a bucket and anything that later asks what a name or a zone id states.

use super::*;

/// The shortest name a directory bucket may have: "directory bucket names must be between 3
/// (min) and 63 (max) characters long" (Amazon S3 User Guide, *Directory bucket naming
/// rules*) — the length of the WHOLE name, suffix and zone id included.
pub const MIN_DIRECTORY_BUCKET_NAME_CHARS: usize = 3;

/// The longest name a directory bucket may have; see [`MIN_DIRECTORY_BUCKET_NAME_CHARS`].
pub const MAX_DIRECTORY_BUCKET_NAME_CHARS: usize = 63;

/// The BASE name and the zone id a name SHAPED like a directory bucket's states, or `None`
/// for a name that states no zone at all.
///
/// The shape is the published one — `<base>--<zone-id>--x-s3` — read without judging either
/// part: the base has rules of its own ([`directory_bucket_name_is_well_formed`]) and the zone
/// has to be one a bucket can be placed in ([`express_one_zone_kind`]), and a name that breaks
/// one of those is a different refusal from a name that states no zone at all. The ONE reading
/// of the shape — [`directory_bucket_zone`], which answers which zone an EXISTING bucket's
/// name claims, reads it through this too.
pub fn directory_bucket_name_parts(name: &str) -> Option<(&str, &str)> {
    let stem = name.strip_suffix(DIRECTORY_BUCKET_SUFFIX)?;
    let (base, zone_id) = stem.rsplit_once(DIRECTORY_BUCKET_SEPARATOR)?;
    (!zone_id.is_empty()).then_some((base, zone_id))
}

/// Whether `name` is a name Amazon S3 holds a DIRECTORY bucket under.
///
/// Every test is one sentence of the published rules (Amazon S3 User Guide, *Directory
/// bucket naming rules*): the length of the whole name
/// ([`MIN_DIRECTORY_BUCKET_NAME_CHARS`]..=[`MAX_DIRECTORY_BUCKET_NAME_CHARS`]), "directory
/// bucket names can consist only of lowercase letters, numbers, and hyphens (-)",
/// "directory bucket names must begin and end with a letter or number" — which the BASE name
/// has to satisfy as well, since the base is the beginning of the name and what follows it is
/// the zone id the rules place there — and "directory bucket names must include the zone id,
/// in the format `bucket-base-name--zone-id--x-s3`".
///
/// A name outside them is a name no directory bucket can come into being under, whatever its
/// zone, so it is judged before the placement the two halves of the request state.
pub fn directory_bucket_name_is_well_formed(name: &str) -> bool {
    // The character set FIRST, so the length rule below counts characters of a name that can
    // only be ASCII and a byte count is that character count.
    if !name
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return false;
    }
    if !(MIN_DIRECTORY_BUCKET_NAME_CHARS..=MAX_DIRECTORY_BUCKET_NAME_CHARS).contains(&name.len()) {
        return false;
    }
    let Some((base, _)) = directory_bucket_name_parts(name) else {
        return false;
    };
    let alphanumeric = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    base.bytes().next().is_some_and(alphanumeric)
        && base.bytes().next_back().is_some_and(alphanumeric)
}

/// The Availability Zones S3 Express One Zone is offered in, by the Region they belong to.
///
/// Source: the Availability Zone IDs the Amazon S3 User Guide lists for directory buckets in
/// Availability Zones (*Availability Zones and Regions supported for directory buckets*). A
/// Region offers the storage class in SOME of its zones rather than in all of them, which is
/// why this is a list of zone ids and not a list of Regions: `usw2-az1` is one of Oregon's
/// Express zones and `usw2-az2` is not.
///
/// Keyed by the Region, which a zone id states through the Region's zone-id prefix
/// (`usw2-az1` is a zone of Oregon;
/// `service_common::aws_availability_zones::zone_id_prefix` is that reading). A Region this
/// table does not name is one it says nothing about, and a zone OF that Region is admitted on
/// its form alone ([`zone_id_kind`]): the table states where the published set is known rather
/// than standing in for the whole of AWS.
const EXPRESS_AVAILABILITY_ZONE_IDS: &[(&str, &[&str])] = &[
    ("us-east-1", &["use1-az4", "use1-az5", "use1-az6"]),
    ("us-east-2", &["use2-az1", "use2-az2", "use2-az3"]),
    ("us-west-2", &["usw2-az1", "usw2-az3", "usw2-az4"]),
    ("ap-northeast-1", &["apne1-az1", "apne1-az4"]),
    ("ap-south-1", &["aps1-az1", "aps1-az2", "aps1-az3"]),
    ("eu-north-1", &["eun1-az1", "eun1-az2", "eun1-az3"]),
    ("eu-west-1", &["euw1-az1", "euw1-az2", "euw1-az3"]),
];

/// The KIND of zone a zone id names — [`LOCATION_TYPE_AVAILABILITY_ZONE`] or
/// [`LOCATION_TYPE_LOCAL_ZONE`] — or `None` for a value that names no zone at all.
///
/// An Availability Zone's id is the Region's zone-id prefix and the zone's number
/// (`usw2-az1`, the example `LocationInfo$Name` gives); a Local Zone's carries the Local
/// Zone's own code between the two (`usw2-lax1-az1`, the form EC2 publishes for a Local Zone
/// id). What the id carries between its Region's prefix and its zone number is therefore what
/// tells the two kinds apart, and it is what makes a location and a zone id disagree: a
/// `LocalZone` location naming an Availability Zone's id places the bucket in no Local Zone.
pub fn zone_id_kind(zone_id: &str) -> Option<&'static str> {
    let alphanumeric = |segment: &str| {
        !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_alphanumeric())
    };
    // The zone NUMBER is the last segment, so what precedes it is the Region's prefix alone
    // for an Availability Zone and the prefix with the Local Zone's code for a Local Zone.
    let (region_and_zone, number) = zone_id.rsplit_once('-')?;
    let digits = number.strip_prefix("az")?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    match region_and_zone.split_once('-') {
        None => alphanumeric(region_and_zone).then_some(LOCATION_TYPE_AVAILABILITY_ZONE),
        Some((region_prefix, local_zone)) => (alphanumeric(region_prefix)
            && alphanumeric(local_zone))
        .then_some(LOCATION_TYPE_LOCAL_ZONE),
    }
}

/// The KIND of zone a directory bucket placed in `zone_id` through an endpoint of `region` is
/// in — the value its `DataRedundancy` and its `LocationType` have to agree with — or `None`
/// when no directory bucket can be placed there at all.
///
/// Three sentences, all about the zone the request names: the id has to name a zone
/// ([`zone_id_kind`] reads which kind it names); the zone has to be one OF the Region the
/// request reached, since "for directory buckets, you must make requests for this API
/// operation to the Regional endpoint" (`CreateBucket`'s own documentation) and a Region's
/// endpoint places a bucket in that Region alone; and an Availability Zone of a Region whose
/// published set is carried here has to be one of that set
/// ([`EXPRESS_AVAILABILITY_ZONE_IDS`]) — the storage class is not offered in every zone of a
/// Region, and a bucket cannot be placed in a zone it is not offered in, so no name stating
/// such a zone names a bucket S3 could hold.
pub fn express_one_zone_kind(region: &str, zone_id: &str) -> Option<&'static str> {
    let kind = zone_id_kind(zone_id)?;
    let (prefix, _) = zone_id.split_once('-')?;
    if !prefix.eq_ignore_ascii_case(&::service_common::aws_availability_zones::zone_id_prefix(
        region,
    )) {
        return None;
    }
    // A Local Zone is named by its own code within the Region, so the table of a Region's
    // Express Availability Zones says nothing about one: what is known of a Local Zone id is
    // its form and its Region, both read above.
    if kind == LOCATION_TYPE_LOCAL_ZONE {
        return Some(kind);
    }
    EXPRESS_AVAILABILITY_ZONE_IDS
        .iter()
        .find(|(named, _)| named.eq_ignore_ascii_case(region))
        .is_none_or(|(_, zones)| zones.contains(&zone_id))
        .then_some(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The published naming rules admit a directory bucket's name and nothing else.
    #[test]
    fn the_published_rules_admit_a_directory_bucket_name_and_nothing_else() {
        // The rows differ along what the rule generalises over: the kind of zone the name
        // states, the base name's characters and its ends, the whole name's length, and each
        // way a name can state no zone at all.
        let cases: &[(&str, bool)] = &[
            ("base--usw2-az1--x-s3", true),
            ("b--usw2-az1--x-s3", true),
            ("base-name-2--usw2-lax1-az1--x-s3", true),
            ("9--use1-az4--x-s3", true),
            ("-base--usw2-az1--x-s3", false),
            ("base---usw2-az1--x-s3", false),
            ("Base--usw2-az1--x-s3", false),
            ("base.name--usw2-az1--x-s3", false),
            ("base_name--usw2-az1--x-s3", false),
            ("--usw2-az1--x-s3", false),
            ("base--x-s3", false),
            ("base--usw2-az1", false),
            ("base", false),
            ("", false),
        ];
        for (name, admitted) in cases {
            let well_formed = directory_bucket_name_is_well_formed(name);
            assert_eq!(
                well_formed, *admitted,
                "case {name:?}: expected well_formed={admitted}, got {well_formed}"
            );
        }
    }

    /// The length bound holds at each published edge, counted over the WHOLE name.
    #[test]
    fn the_length_bound_holds_at_each_published_edge() {
        let suffix = format!("--usw2-az1{DIRECTORY_BUCKET_SUFFIX}");
        for (length, admitted) in [
            (MIN_DIRECTORY_BUCKET_NAME_CHARS, false),
            (suffix.len(), false),
            (suffix.len() + 1, true),
            (MAX_DIRECTORY_BUCKET_NAME_CHARS - 1, true),
            (MAX_DIRECTORY_BUCKET_NAME_CHARS, true),
            (MAX_DIRECTORY_BUCKET_NAME_CHARS + 1, false),
        ] {
            let name = match length > suffix.len() {
                true => format!("{}{suffix}", "b".repeat(length - suffix.len())),
                false => "b".repeat(length),
            };
            let well_formed = directory_bucket_name_is_well_formed(&name);
            assert_eq!(
                well_formed, admitted,
                "case {length} characters ({name:?}): expected well_formed={admitted}, got \
                 {well_formed}"
            );
        }
    }

    /// A zone id names a zone a directory bucket can be placed in only when it is a zone of
    /// the Region the request reached and the storage class is offered in it, and the kind it
    /// reports is the kind its form names.
    #[test]
    fn a_zone_is_admitted_only_where_the_storage_class_is_offered() {
        // The rows differ along what the rule generalises over: the kind of zone, a zone the
        // published set of its Region omits, a zone of another Region than the request
        // reached, a zone of a Region the table names nothing of, and values that name no
        // zone at all.
        let cases: &[(&str, &str, Option<&str>)] = &[
            ("us-west-2", "usw2-az1", Some(LOCATION_TYPE_AVAILABILITY_ZONE)),
            ("us-west-2", "usw2-az4", Some(LOCATION_TYPE_AVAILABILITY_ZONE)),
            ("us-west-2", "usw2-az2", None),
            ("us-east-1", "use1-az4", Some(LOCATION_TYPE_AVAILABILITY_ZONE)),
            ("us-east-1", "use1-az1", None),
            ("ap-northeast-1", "apne1-az4", Some(LOCATION_TYPE_AVAILABILITY_ZONE)),
            ("ap-northeast-1", "apne1-az2", None),
            // A Region whose published set this table does not carry.
            ("eu-central-1", "euc1-az1", Some(LOCATION_TYPE_AVAILABILITY_ZONE)),
            // A zone of another Region than the endpoint the request reached.
            ("us-east-1", "usw2-az1", None),
            ("us-west-2", "use1-az4", None),
            ("us-west-2", "usw2-lax1-az1", Some(LOCATION_TYPE_LOCAL_ZONE)),
            ("us-east-1", "usw2-lax1-az1", None),
            ("us-west-2", "usw2-az", None),
            ("us-west-2", "usw2", None),
            ("us-west-2", "us-west-2a", None),
            ("us-west-2", "", None),
            // A Region read off a credential scope matches whatever its case.
            ("US-WEST-2", "usw2-az1", Some(LOCATION_TYPE_AVAILABILITY_ZONE)),
        ];
        for (region, zone_id, admitted) in cases {
            let placed = express_one_zone_kind(region, zone_id);
            assert_eq!(
                placed, *admitted,
                "case {zone_id:?} in {region}: expected express_one_zone_kind={admitted:?}, got \
                 {placed:?}"
            );
        }
    }

    /// Every zone id the published table carries is one of its Region's own Availability
    /// Zones and is admitted for that Region, so a row added to the table cannot state a zone
    /// of another Region or one the kind reading would refuse.
    #[test]
    fn the_published_table_carries_its_own_regions_availability_zones() {
        for (region, zones) in EXPRESS_AVAILABILITY_ZONE_IDS {
            let prefix = ::service_common::aws_availability_zones::zone_id_prefix(region);
            for zone_id in *zones {
                assert!(
                    zone_id.starts_with(&format!("{prefix}-")),
                    "case {zone_id:?}: a zone of {region} must carry that Region's prefix \
                     {prefix:?}"
                );
                assert_eq!(
                    express_one_zone_kind(region, zone_id),
                    Some(LOCATION_TYPE_AVAILABILITY_ZONE),
                    "case {zone_id:?}: a published Express zone of {region} is an admitted \
                     Availability Zone"
                );
            }
        }
    }
}
