// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for which Availability Zone identity `CreateOutpost` accepts, and
//! for WHICH ZONE a zone name and a zone id are the two identities of, driven over the
//! wire through the same front door as [`crate::site_and_outpost_lifecycle`] (whose
//! harness this suite reuses).
//!
//! The rules under test, each stated once and then exercised over a SET of inputs:
//!
//! 1. An Availability Zone identifier is usable only where it names a zone the region
//!    the request is addressed to HAS — a zone name is that region's code plus a zone
//!    letter, a zone id is that region's abbreviation plus `-az<n>` with the indices
//!    this API can number a zone by — so anything else describes a zone that cannot
//!    exist, which this API answers as its `ValidationException` (400) rather than
//!    storing.
//! 2. A zone's NAME and its ID are the two identities of ONE zone, and which name goes
//!    with which id is a fact of the ACCOUNT's zone inventory, not of the letter's
//!    position in the alphabet: AWS "independently map[s] Availability Zones to names
//!    for each Amazon Web Services account" (the Amazon EC2 User Guide's "Regions and
//!    Zones"), and Amazon EC2 is the service that owns that inventory and publishes
//!    both identifiers of every zone in it. So the identity a create resolves from the
//!    one the request named is the account's own pairing — the pairing EC2's own
//!    `DescribeAvailabilityZones` reports — and a request naming BOTH identities must
//!    name the same zone by that pairing.
//! 3. A zone the inventory publishes no entry for carries no pairing, so the identity
//!    the request did not name is left ABSENT rather than filled from a formula AWS
//!    publishes none of.
//!
//! The cross-REGION half of rule 1 (a zone of another region) lives in
//! [`crate::error_classification`]; this suite covers the two halves that are about
//! the zone itself: an identifier that names no zone of the request's own region, and
//! a pair naming two zones.

use serde_json::{json, Value};

use crate::site_and_outpost_lifecycle::{text, Outposts};

/// One zone of a region, as this account has it: the zone LETTER its name ends in, and
/// the `az<n>` number the account's inventory maps that name onto.
type AccountZone = (&'static str, u32);

/// One region the rules below are exercised over: its code, the zone-ID abbreviation
/// AWS forms it as, and the zones this account has in it.
type RegionZones = (&'static str, &'static str, &'static [AccountZone]);

/// The Availability Zones this account HAS in each region the rules below are
/// exercised over: the region code, the zone-ID abbreviation AWS forms it as (the
/// two-letter area code, the initials of each word of the rest of the code, then the
/// region number), and one entry per zone of the region — its zone LETTER and the
/// `az<n>` number the account's inventory maps that name onto.
///
/// Source: the account's own zone inventory, which Amazon EC2 owns and reports both
/// identifiers of (`DescribeAvailabilityZones`) — the zone names AWS publishes for
/// each Region ("Regions and Zones"), and the per-account name -> id mapping, which
/// for `us-west-2` makes `us-west-2a` this account's SECOND zone and `us-west-2b` its
/// first. The rows span a Region with more zones than the usual three (`us-east-1`), a
/// Region whose mapping is not the letter's position (`us-west-2`), one whose
/// published letters SKIP a letter (`ap-northeast-1`, whose zones are `1a`, `1c` and
/// `1d`), a compound direction word, a non-direction word and a partition segment —
/// and [`the agreement test`](zone_identities_are_the_pairing_amazon_ec2_publishes)
/// checks every row against what EC2 itself answers, so no row states a pairing of its
/// own.
pub(crate) const ZONES: &[RegionZones] = &[
    (
        "us-east-1",
        "use1",
        &[("a", 1), ("b", 2), ("c", 3), ("d", 4), ("e", 5), ("f", 6)],
    ),
    ("us-west-2", "usw2", &[("a", 2), ("b", 1), ("c", 3), ("d", 4)]),
    ("ap-northeast-1", "apne1", &[("a", 1), ("c", 2), ("d", 3)]),
    ("ap-southeast-2", "apse2", &[("a", 1), ("b", 2), ("c", 3)]),
    ("eu-central-1", "euc1", &[("a", 1), ("b", 2), ("c", 3)]),
    ("us-gov-west-1", "usgw1", &[("a", 1), ("b", 2), ("c", 3)]),
];

/// The lowest `az<n>` index a zone of a region can carry: AWS numbers a region's zones
/// from `az1`.
const FIRST_ZONE_INDEX: u32 = 1;

/// The highest one: the modelled `AvailabilityZoneId` pattern
/// `^[a-zA-Z]+\d-[a-zA-Z]+\d$` ends in exactly ONE digit, so `az9` is the last index
/// this API can name — and no Region has that many zones, so it is also an index no
/// account's inventory publishes a zone for.
const LAST_ZONE_INDEX: u32 = 9;

/// The zones of a region whose own entry [`ZONES`] does not carry: every AWS Region
/// exposes at least three zones, named `<region><letter>` from `a`, and an account
/// whose mapping for that Region is not known maps its `n`th zone name onto its `n`th
/// zone.
const DEFAULT_ZONES: &[AccountZone] = &[("a", 1), ("b", 2), ("c", 3)];

/// The `(zone name, zone id)` pairs the account has in `region`, whose zone-ID
/// abbreviation is `abbreviation`: its own [`ZONES`] entry, else [`DEFAULT_ZONES`].
pub(crate) fn published_pairs(region: &str, abbreviation: &str) -> Vec<(String, String)> {
    ZONES
        .iter()
        .find(|(named, _, _)| *named == region)
        .map(|(_, _, zones)| *zones)
        .unwrap_or(DEFAULT_ZONES)
        .iter()
        .map(|(letter, index)| {
            (
                format!("{region}{letter}"),
                format!("{abbreviation}-az{index}"),
            )
        })
        .collect()
}

/// The zone letter at `index` counting from `a` — how a case names a zone LETTER
/// whose position in the alphabet is known, which is not the same thing as the zone
/// the account maps that letter onto (see [`ZONES`]).
fn letter_at(index: u32) -> char {
    char::from(b'a' + u8::try_from(index - 1).expect("a zone index fits in a byte offset"))
}

/// The text of EVERY `<name>…</name>` element of an `ec2Query` response body, in the
/// order the answer carries them — how a case reads one member of a reported LIST,
/// where [`crate::site_and_outpost_lifecycle::xml_element`] reads only the first.
fn every_element(xml: &str, name: &str) -> Vec<String> {
    let (open, close) = (format!("<{name}>"), format!("</{name}>"));
    let mut found = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find(&close) else {
            break;
        };
        found.push(after[..end].to_string());
        rest = &after[end + close.len()..];
    }
    found
}

/// The `Name` of every Outpost the list reports — how a case proves a refused create
/// stored nothing.
fn listed_names(output: &Value) -> Vec<String> {
    output
        .get("Outposts")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(|item| text(item, "Name")).collect())
        .unwrap_or_default()
}

/// Dispatch one `CreateOutpost` in `region` and require it to be refused as a bad
/// parameter whose message names every value in `named` back, with nothing stored for
/// the Outpost `Name` the request carried.
async fn refused(outposts: &Outposts, case: &str, region: &str, request: &Value, named: &[&str]) {
    let reply = outposts
        .call_in(region, "POST", "/outposts", Some(request))
        .await;
    assert_eq!(
        (
            reply.status,
            reply.error_code.as_str(),
            reply.errortype_header.as_str()
        ),
        (400, "ValidationException", "ValidationException"),
        "case {case:?} in {region}: a zone identity naming no one zone is a bad \
         parameter, got {} {:?}",
        reply.status,
        reply.body
    );
    let message = text(&reply.body, "Message");
    for value in named {
        assert!(
            message.contains(value),
            "case {case:?} in {region}: the refusal must name the value it refused \
             ({value}), got {message:?}"
        );
    }
    let name = text(request, "Name");
    let listed = listed_names(&outposts.list_outposts_in(region, "").await);
    assert!(
        !listed.contains(&name),
        "case {case:?} in {region}: a refused create must store nothing, yet \
         {name:?} is listed among {listed:?}"
    );
}

/// `CreateOutpost` in `region` carrying `member: value`, read back through
/// `GetOutpost` in that same region, as the `(AvailabilityZone, AvailabilityZoneId)`
/// the store holds — each read as the empty string when the answer omits it.
///
/// The site the Outpost is placed on is created in `region` too: a site belongs to
/// the region it was created in, and an Outpost can only be placed on a site of its
/// own region.
pub(crate) async fn accepted_pair(
    outposts: &Outposts,
    region: &str,
    name: &str,
    identity: &[(&str, &str)],
) -> (String, String) {
    let site_id = outposts.site_id_in(region, &format!("{name} site")).await;
    let mut request = json!({ "Name": name, "SiteId": site_id });
    for (member, value) in identity {
        request[*member] = json!(value);
    }
    let outpost = outposts.create_outpost_in(region, &request).await;
    let read = outposts
        .get_outpost_in(region, &text(&outpost, "OutpostId"))
        .await;
    (
        text(&read, "AvailabilityZone"),
        text(&read, "AvailabilityZoneId"),
    )
}

/// Rule 1's first half: an identifier whose ZONE part names no zone of the region is
/// refused, and nothing is stored for it.
///
/// Every row is addressed to the region its value names, so none is refused as a
/// cross-region mismatch: each is refused because that region has no such zone. The
/// index one below the first (`az0`), a letter one past the last index this API can
/// name and one far past it are each refused; the identifiers the rule DOES admit are
/// the subject of the two tests below.
#[tokio::test]
async fn create_outpost_refuses_an_identifier_that_names_no_zone_of_the_region() {
    let outposts = Outposts::new();

    // (case, region, member, value)
    let mut refusals: Vec<(String, &str, &str, String)> = Vec::new();
    for &(region, abbreviation, _) in ZONES {
        refusals.push((
            format!("{abbreviation}: a zone id one index below the first"),
            region,
            "AvailabilityZoneId",
            format!("{abbreviation}-az{}", FIRST_ZONE_INDEX - 1),
        ));
        refusals.push((
            format!("{region}: a zone letter one past the last index"),
            region,
            "AvailabilityZone",
            format!("{region}{}", letter_at(LAST_ZONE_INDEX + 1)),
        ));
        refusals.push((
            format!("{region}: a zone letter far past the last index"),
            region,
            "AvailabilityZone",
            format!("{region}z"),
        ));
        refusals.push((
            format!("{region}: a region code with no zone letter"),
            region,
            "AvailabilityZone",
            region.to_string(),
        ));
        refusals.push((
            format!("{abbreviation}: an id whose zone part is not az<n>"),
            region,
            "AvailabilityZoneId",
            format!("{abbreviation}-ab1"),
        ));
    }
    for (case, region, member, value) in &refusals {
        // An Outpost is placed on a site of its OWN region, so the site each row
        // names is created in the region that row is addressed to: what the row is
        // refused for is the zone, not the site.
        let site_id = outposts
            .site_id_in(region, &format!("zone identity site {region}"))
            .await;
        let mut request = json!({ "Name": format!("refused {case}"), "SiteId": site_id });
        request[*member] = json!(value);
        refused(&outposts, case, region, &request, &[value.as_str()]).await;
    }
}

/// Rule 2: the identity a create resolves is the one the account's inventory pairs
/// with the identity the request named — in BOTH directions, over every zone the
/// account has in every region of [`ZONES`].
///
/// A row that passed only because the letter's position in the alphabet happens to be
/// the zone's az number fails on the `us-west-2` rows, where the account's mapping is
/// not the letter's position, and on the `ap-northeast-1` rows, where the published
/// letters skip one.
#[tokio::test]
async fn an_outpost_reports_the_zone_identities_the_account_pairs() {
    let outposts = Outposts::new();

    for &(region, abbreviation, _) in ZONES {
        for (zone, zone_id) in published_pairs(region, abbreviation) {
            for (named_by, member, value) in [
                ("by name", "AvailabilityZone", zone.as_str()),
                ("by id", "AvailabilityZoneId", zone_id.as_str()),
            ] {
                let case = format!("{zone}/{zone_id} {named_by}");
                let stored = accepted_pair(
                    &outposts,
                    region,
                    &format!("paired {case}"),
                    &[(member, value)],
                )
                .await;
                assert_eq!(
                    stored,
                    (zone.clone(), zone_id.clone()),
                    "case {case:?}: the Outpost must report both identities of the zone \
                     the account's inventory pairs, got {stored:?}"
                );
            }
        }
    }
}

/// Rule 2 again, this time against the inventory ITSELF rather than against [`ZONES`]:
/// for every zone Amazon EC2 reports for a region, the pair this service stores for an
/// Outpost created in that zone is the pair EC2 published — and the rows of [`ZONES`]
/// are exactly those zones, so the table states no pairing of its own.
///
/// Two services of one emulator cannot place one zone name in two physical zones, so
/// this is the invariant the pairing has to keep; it is asked of the service that OWNS
/// the account's zone inventory, over its own front door.
#[tokio::test]
async fn zone_identities_are_the_pairing_amazon_ec2_publishes() {
    let outposts = Outposts::with_amazon_ec2();

    // Every region [`ZONES`] states a mapping for, and two whose zones it leaves to
    // [`DEFAULT_ZONES`], so the fallback is checked against the inventory too.
    let regions: Vec<(&str, &str)> = ZONES
        .iter()
        .map(|(region, abbreviation, _)| (*region, *abbreviation))
        .chain([("eu-west-1", "euw1"), ("ca-central-1", "cac1")])
        .collect();
    for (region, abbreviation) in regions {
        let answer = outposts
            .ec2_ok_in(region, "DescribeAvailabilityZones", &[])
            .await;
        // Both identifiers of every zone the answer reports, in the order it reports
        // them: one `<zoneName>` and one `<zoneId>` per zone.
        let mut reported: Vec<(String, String)> = every_element(&answer, "zoneName")
            .into_iter()
            .zip(every_element(&answer, "zoneId"))
            .collect();
        reported.sort();
        let mut expected = published_pairs(region, abbreviation);
        expected.sort();
        assert_eq!(
            reported, expected,
            "in {region}: the zones this account has are the ones the table states, \
             got {reported:?}"
        );

        for (zone, zone_id) in &reported {
            let case = format!("{zone} as Amazon EC2 pairs it");
            let stored = accepted_pair(
                &outposts,
                region,
                &format!("ec2 paired {zone}"),
                &[("AvailabilityZone", zone.as_str())],
            )
            .await;
            assert_eq!(
                stored,
                (zone.clone(), zone_id.clone()),
                "case {case:?}: an Outpost placed in a zone by name reports the zone id \
                 Amazon EC2 publishes for it, got {stored:?}"
            );
        }
    }
}

/// Rule 1's second half and rule 2's other side: a request naming BOTH identities
/// names one zone with them, so a pair the account's inventory does not pair is
/// refused, and a pair it does is stored and read back exactly as supplied.
///
/// The rows span every region of [`ZONES`] crossed with its own zones: each zone's
/// name against every OTHER zone's id — which covers neighbouring zones, the whole
/// width of the region's zone list and both directions round — plus each zone's name
/// against an index no inventory publishes. The accepted rows add a pair that agrees in
/// mixed case, since the modelled patterns admit either case.
#[tokio::test]
async fn create_outpost_refuses_two_identities_that_name_different_zones() {
    let outposts = Outposts::new();

    for &(region, abbreviation, _) in ZONES {
        // See `accepted_pair`: the site every row of this region names is created in
        // that region.
        let site_id = outposts
            .site_id_in(region, &format!("zone pair site {region}"))
            .await;
        let pairs = published_pairs(region, abbreviation);
        let mut mismatched: Vec<(String, String)> = Vec::new();
        for (zone, _) in &pairs {
            for (other, other_id) in &pairs {
                if other != zone {
                    mismatched.push((zone.clone(), other_id.clone()));
                }
            }
            // An index no account's inventory publishes a zone for: the name resolves
            // to a zone, the id resolves to none, and they are still two zones.
            mismatched.push((zone.clone(), format!("{abbreviation}-az{LAST_ZONE_INDEX}")));
        }
        for (zone, zone_id) in mismatched {
            let case = format!("{zone} with {zone_id}");
            let request = json!({
                "Name": format!("refused {case}"),
                "SiteId": site_id,
                "AvailabilityZone": zone,
                "AvailabilityZoneId": zone_id,
            });
            refused(
                &outposts,
                &case,
                region,
                &request,
                &[zone.as_str(), zone_id.as_str()],
            )
            .await;
        }

        // The pairs the inventory DOES pair are accepted and come back as supplied.
        for (zone, zone_id) in &pairs {
            let agreeing = [
                (format!("{zone} with {zone_id}"), zone.clone()),
                (
                    format!("{zone} with {zone_id}, the name in upper case"),
                    zone.to_ascii_uppercase(),
                ),
            ];
            for (case, named_zone) in agreeing {
                let stored = accepted_pair(
                    &outposts,
                    region,
                    &format!("accepted {case}"),
                    &[
                        ("AvailabilityZone", named_zone.as_str()),
                        ("AvailabilityZoneId", zone_id.as_str()),
                    ],
                )
                .await;
                assert_eq!(
                    stored,
                    (named_zone.clone(), zone_id.clone()),
                    "case {case:?}: a pair naming one zone is stored as supplied, \
                     got {stored:?}"
                );
            }
        }
    }
}

/// Rule 3: an identifier this API admits that the account's inventory publishes no
/// zone for is stored as supplied, with the OTHER identity absent — no formula fills
/// it in.
///
/// The rows are the identifiers at the modelled index bound, named both ways round, in
/// every region of [`ZONES`]: no Region has nine zones, so `az9` and the ninth zone
/// letter name a zone no inventory publishes, while the modelled patterns admit both.
#[tokio::test]
async fn an_identifier_the_inventory_does_not_publish_resolves_no_second_identity() {
    let outposts = Outposts::new();

    for &(region, abbreviation, _) in ZONES {
        let zone = format!("{region}{}", letter_at(LAST_ZONE_INDEX));
        let zone_id = format!("{abbreviation}-az{LAST_ZONE_INDEX}");
        for (named_by, member, value, expected) in [
            (
                "by name",
                "AvailabilityZone",
                zone.as_str(),
                (zone.clone(), String::new()),
            ),
            (
                "by id",
                "AvailabilityZoneId",
                zone_id.as_str(),
                (String::new(), zone_id.clone()),
            ),
        ] {
            let case = format!("{region}: an unpublished zone {named_by}");
            let stored = accepted_pair(
                &outposts,
                region,
                &format!("unpublished {value}"),
                &[(member, value)],
            )
            .await;
            assert_eq!(
                stored, expected,
                "case {case:?}: the identity supplied is stored and the one the \
                 inventory cannot pair is left absent, got {stored:?}"
            );
        }
    }
}

/// The one pair the name <-> id pairing cannot judge at all: both identities of a
/// region whose code carries no zone-ID abbreviation, where neither identity resolves
/// to the other.
///
/// That pair is taken on trust — the same tolerance the region part of an id in such
/// a region gets — and stored as supplied, rather than being refused as two zones. A
/// pair of that region's name with an id that DOES resolve, to a different zone, is
/// still two zones and still refused.
#[tokio::test]
async fn a_pair_of_a_region_with_no_zone_id_abbreviation_is_judged_by_what_resolves() {
    let outposts = Outposts::new();
    // A region code whose final segment is not the single digit a zone-ID
    // abbreviation ends in, so the pairing has nothing to map it through.
    let region = "zz-testing-12";
    let zone = "zz-testing-12a";

    let stored = accepted_pair(
        &outposts,
        region,
        "accepted unmappable pair",
        &[
            ("AvailabilityZone", zone),
            ("AvailabilityZoneId", "zzt1-az1"),
        ],
    )
    .await;
    assert_eq!(
        stored,
        (zone.to_string(), "zzt1-az1".to_string()),
        "a pair neither direction can map is stored as supplied, got {stored:?}"
    );

    // See `accepted_pair`: the site this row names is created in the region the row
    // is addressed to.
    let site_id = outposts
        .site_id_in(region, "unabbreviable region site")
        .await;
    let resolving_id = "use1-az1";
    let request = json!({
        "Name": "refused unmappable name with a resolving id",
        "SiteId": site_id,
        "AvailabilityZone": zone,
        "AvailabilityZoneId": resolving_id,
    });
    refused(
        &outposts,
        "an unmappable name with an id that resolves elsewhere",
        region,
        &request,
        &[zone, resolving_id],
    )
    .await;
}
