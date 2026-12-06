// SPDX-License-Identifier: CC0-1.0

//! `DescribeLocations`: the Direct Connect location catalog, end to end over the
//! wire.
//!
//! Every assertion goes through `POST /` with
//! `X-Amz-Target: OvertureService.DescribeLocations` (awsJson1_1), the same path a
//! client takes, and every expectation is about what the SERVICE HOLDS: the catalog
//! seeded into this service's state.
//!
//! The rule under test: `DescribeLocations` answers 200 with one `Location` per
//! location the catalog publishes in the Region the request is signed for, and every
//! value AWS PUBLISHES for that location is answered as the catalog holds it, not
//! assembled out of another value —
//!
//! * `locationCode` is the published code, whether that is a building's own code with
//!   no partner suffix (`SNAP`) or a building's code suffixed with a colocation
//!   partner's (`EqSe2-WBE`);
//! * `locationName` is the published name, whether that is the building alone or the
//!   building and the partner's own site inside it, which is what
//!   `Location$locationName` means by "the name of the colocation partner and the
//!   physical site of the building";
//! * `availableProviders` is that location's OWN delivery partners, which may name a
//!   partner no other location in its Region names, published in the catalog's own
//!   (non-alphabetical) roster order and in the trade forms AWS prints;
//! * `availableBillingModes` opens with the usage-based mode, on the location's own
//!   port speeds and with no `includedRegions`, and then carries the flat-rate modes
//!   published at that location, each with its OWN `includedRegions` — any set of
//!   Regions, in the order published, the location's own Region among them where that
//!   mode's fee covers it;
//! * a flat-rate mode's `availablePortSpeeds` are the speeds THAT MODE is sold on —
//!   "the port speeds available for the billing mode" — the same ones wherever the mode
//!   is published, neither the location's own list nor a narrowing of it, while the
//!   usage-based mode alone is published on the location's own speeds;
//! * a location's flat-rate tiers are DISJOINT bands: they come in ascending order and
//!   each names only the Regions its own fee covers, so no Region a nearer tier covers
//!   is named again further up and a Region no published fee covers is named by no
//!   tier;
//! * a ladder is the LOCATION's, measured from where it stands: two locations of one
//!   Region in one metro publish that metro's bands alike, and two in different metros
//!   need not — a location's nearest band may be its own Region or the Region next
//!   door;
//! * `availablePortSpeeds` is that location's own subset of the dedicated-connection
//!   speeds and `availableMacSecPortSpeeds` that same list narrowed to the speeds
//!   MACsec is offered on (or empty), so no two lists of one location disagree.
//!
//! The tables span the class the rule generalises over: every Region the catalog holds
//! (and one it holds none in), codes with and without a partner suffix, names with and
//! without a partner site, port-speed sets with and without 100G and 400G, locations
//! with and without MACsec, partner lists from a thirty-name carrier hotel down to a
//! handful at a metro site, and locations publishing no flat-rate mode, one, several,
//! and a port-pair tier.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use service_com_amazonaws_directconnect_overtureservice::ops::types::BILLING_MODE_VALUES;
use service_com_amazonaws_directconnect_overtureservice::state::{
    built_in_location_catalog, ComAmazonawsDirectconnectOvertureserviceState, LocationFlatRateMode,
    LocationRecord, DEDICATED_PORT_SPEEDS, DIRECT_CONNECT_PROVIDERS, FLAT_RATE_PORT_SPEEDS,
    MAC_SEC_PORT_SPEEDS, USAGE_BILLING_MODE,
};

use crate::connection_and_virtual_interface_lifecycle::Emulator;

/// The `locations` list `DescribeLocations` answers, with the response status.
async fn describe_locations(dx: &Emulator) -> (u16, Vec<Value>) {
    // The operation's input is `smithy.api#Unit`: an empty payload is the whole
    // request.
    let (status, response) = dx.call("DescribeLocations", json!({})).await;
    (
        status,
        response["locations"].as_array().cloned().unwrap_or_default(),
    )
}

/// The `availableBillingModes` a catalog record must publish, computed here from the
/// record's own fields: the usage-based mode on every speed the location offers, then
/// the flat-rate modes the record carries, in the record's order, each on the speeds
/// flat-rate transfer is sold on and naming the Regions the record says that mode
/// includes.
fn expected_billing_modes(record: &LocationRecord) -> Vec<Value> {
    let port_speeds: Vec<&str> = record
        .available_port_speeds
        .iter()
        .map(String::as_str)
        .collect();
    let mut modes = vec![json!({
        "billingMode": USAGE_BILLING_MODE,
        "availablePortSpeeds": port_speeds,
    })];

    // A flat-rate mode is published on the ports THAT MODE is sold on, not on the
    // location's own; a location landing none of them could have no such mode ordered
    // at it, so it publishes none.
    if !port_speeds
        .iter()
        .any(|speed| FLAT_RATE_PORT_SPEEDS.contains(speed))
    {
        return modes;
    }
    let flat_rate_speeds: Vec<&str> = FLAT_RATE_PORT_SPEEDS.to_vec();
    for mode in &record.flat_rate_modes {
        // A mode the modelled `BillingMode` enum does not name, or one whose fee
        // includes no Region's transfer, is not a mode a client could order.
        if !BILLING_MODE_VALUES.contains(&mode.billing_mode.as_str())
            || mode.billing_mode == USAGE_BILLING_MODE
            || mode.included_regions.is_empty()
        {
            continue;
        }
        modes.push(json!({
            "billingMode": mode.billing_mode,
            "availablePortSpeeds": flat_rate_speeds,
            "includedRegions": mode.included_regions,
        }));
    }
    modes
}

/// The `Location` JSON a catalog record must render to, computed here from the
/// record's own fields by the rules the handler has to follow, so the expectation is
/// derived independently of the service's renderer.
fn expected_location(record: &LocationRecord) -> Value {
    let port_speeds: Vec<&str> = record
        .available_port_speeds
        .iter()
        .map(String::as_str)
        .collect();
    let mac_sec_speeds: Vec<&str> = if record.offers_mac_sec {
        port_speeds
            .iter()
            .filter(|speed| MAC_SEC_PORT_SPEEDS.contains(*speed))
            .copied()
            .collect()
    } else {
        Vec::new()
    };

    json!({
        "locationCode": record.location_code,
        "locationName": record.location_name,
        "region": record.region,
        "availablePortSpeeds": port_speeds,
        "availableProviders": record.available_providers,
        "availableMacSecPortSpeeds": mac_sec_speeds,
        "availableBillingModes": expected_billing_modes(record),
    })
}

/// The answered `Location` whose `locationCode` is `code`.
fn location_of(locations: &[Value], code: &str) -> Value {
    locations
        .iter()
        .find(|location| location["locationCode"] == json!(code))
        .cloned()
        .unwrap_or_else(|| panic!("case {code:?}: the Region's catalog must publish this location, got {locations:?}"))
}

/// The `availableBillingModes` of the location `code` names.
fn billing_modes_of(locations: &[Value], code: &str) -> Vec<Value> {
    location_of(locations, code)["availableBillingModes"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Whether `providers` is the delivery-partner roster NARROWED: every name is a
/// partner the catalog knows, and they come in the roster's own order.
///
/// Walking one iterator over the roster is what makes this an order check and not a
/// membership check: a list that names two partners in the opposite order to the
/// roster runs the iterator past the second one and fails.
fn in_published_order(providers: &[&str]) -> bool {
    let mut roster = DIRECT_CONNECT_PROVIDERS.iter();
    providers
        .iter()
        .all(|provider| roster.any(|known| known == provider))
}

#[tokio::test]
async fn every_region_answers_its_own_catalog_locations_in_full() {
    let catalog = built_in_location_catalog();
    let regions: BTreeSet<&str> = catalog
        .iter()
        .map(|location| location.region.as_str())
        .collect();
    assert!(
        regions.len() > 1,
        "the catalog must span more than one Region for this rule to be observable, got {regions:?}"
    );

    // Each Region the catalog holds a location in, plus one it holds none in: the
    // operation is scoped to "the current Amazon Web Services Region".
    let mut cases: Vec<&str> = regions.iter().copied().collect();
    cases.push("eu-north-1");

    for case in cases {
        let dx = Emulator::in_region(case);
        let (status, locations) = describe_locations(&dx).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} with {locations:?}"
        );

        let expected: Vec<Value> = catalog
            .iter()
            .filter(|location| location.region == case)
            .map(expected_location)
            .collect();
        assert_eq!(
            locations, expected,
            "case {case:?}: expected the Region's catalog locations in published order, got {locations:?}"
        );
        // A Region with no location is an empty list on 200, not an error.
        if case == "eu-north-1" {
            assert!(
                locations.is_empty(),
                "case {case:?}: a Region the catalog holds no location in answers an empty list, got {locations:?}"
            );
        } else {
            assert!(
                !locations.is_empty(),
                "case {case:?}: the catalog holds a location in this Region, got {locations:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_published_location_is_answered_with_its_own_code_name_partners_and_modes() {
    // Four `us-west-2` locations written out, spanning the class: locations published
    // for a whole building (an unsuffixed code, the building alone as the name, its own
    // partner roster, and a five-tier flat-rate ladder measured from the metro it
    // stands in) and two published for one partner's demarcation in a shared building
    // (a suffixed code, a two-part name, the usage-based mode alone), with and without
    // 400G, and with rosters from thirty names down to six.
    //
    // Source: the recorded `DescribeLocations` response for this Region for the Westin
    // Building, Las Vegas, TierPoint Seattle and Pittock Block elements; the rest is
    // the catalogued facility data in the service's `published_locations` module.
    let dx = Emulator::in_region("us-west-2");
    let (status, locations) = describe_locations(&dx).await;
    assert_eq!(status, 200, "expected 200, got {status} with {locations:?}");

    // The ORDER is published data too: the recorded response for this Region lists the
    // carrier hotel's two demarcations and then the Las Vegas building, which is not
    // the order their codes sort in.
    let answered_order: Vec<&str> = locations
        .iter()
        .map(|location| location["locationCode"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        answered_order.first().copied(),
        Some("EqSe2-EQ"),
        "expected the published order to open with the carrier hotel, got {answered_order:?}"
    );
    assert_eq!(
        answered_order.get(1).copied(),
        Some("EqSe2-WBE"),
        "expected its meet-me room second, got {answered_order:?}"
    );
    assert_eq!(
        answered_order.get(2).copied(),
        Some("SNAP"),
        "expected the Las Vegas building third, got {answered_order:?}"
    );
    assert_eq!(
        answered_order.get(3).copied(),
        Some("ECPO1"),
        "expected the Hillsboro building fourth, got {answered_order:?}"
    );
    assert_eq!(
        answered_order.get(4).copied(),
        Some("TPS19"),
        "expected the TierPoint Seattle metro site fifth, got {answered_order:?}"
    );
    assert_eq!(
        answered_order.get(5).copied(),
        Some("PEH51"),
        "expected the Portland building sixth, got {answered_order:?}"
    );

    let las_vegas = json!({
        "locationCode": "SNAP",
        "locationName": "Switch SUPERNAP 8, Las Vegas, NV",
        "region": "us-west-2",
        "availablePortSpeeds": ["100G", "1G", "10G"],
        "availableProviders": [
            "Verizon",
            "Megaport",
            "Zayo Group",
            "CenturyLink",
            "AT&T",
            "Crown Castle",
            "IX Reach",
            "Cox Business",
            "XO Communications",
        ],
        "availableMacSecPortSpeeds": ["100G", "10G"],
        "availableBillingModes": [
            {"billingMode": "PayAsYouGo", "availablePortSpeeds": ["100G", "1G", "10G"]},
            {
                "billingMode": "FlatRateTier1",
                "availablePortSpeeds": ["10G", "100G"],
                "includedRegions": ["us-west-1"],
            },
            {
                "billingMode": "FlatRateTier2",
                "availablePortSpeeds": ["10G", "100G"],
                "includedRegions": ["us-east-2", "eu-west-1", "us-east-1", "us-west-2"],
            },
            // Tiers 3, 4 and 5 are the farther BANDS, each naming the Regions its own
            // fee covers and none that a nearer tier's does.
            {
                "billingMode": "FlatRateTier3",
                "availablePortSpeeds": ["10G", "100G"],
                "includedRegions": [
                    "eu-north-1",
                    "eu-west-3",
                    "eu-central-1",
                    "sa-east-1",
                    "ap-northeast-3",
                    "eu-west-2",
                    "eu-south-1",
                    "ap-northeast-1",
                    "ap-southeast-1",
                    "ca-central-1",
                    "ca-west-1",
                    "eu-south-2",
                    "eu-central-2",
                ],
            },
            {
                "billingMode": "FlatRateTier4",
                "availablePortSpeeds": ["10G", "100G"],
                "includedRegions": [
                    "ap-south-1",
                    "af-south-1",
                    "ap-east-1",
                    "ap-south-2",
                    "ap-northeast-2",
                    "ap-southeast-4",
                    "mx-central-1",
                    "ap-southeast-2",
                    "il-central-1",
                ],
            },
            {
                "billingMode": "FlatRateTier5",
                "availablePortSpeeds": ["10G", "100G"],
                "includedRegions": [
                    "ap-southeast-6",
                    "me-south-1",
                    "ap-southeast-7",
                    "ap-southeast-3",
                    "me-central-1",
                    "ap-southeast-5",
                    "ap-east-2",
                ],
            },
        ],
    });

    let carrier_hotel_partner = json!({
        "locationCode": "EqSe2-EQ",
        "locationName": "Westin Building Exchange, Seattle, WA | Equinix, SE2, Seattle, WA",
        "region": "us-west-2",
        "availablePortSpeeds": ["100G", "1G", "10G"],
        "availableProviders": [
            "Pureport",
            "Beanfield Metroconnect",
            "ePLDT",
            "Datapipe",
            "Telstra",
            "Colt",
            "Verizon",
            "Console Connect",
            "Internet2",
            "Transtelco",
            "Megaport",
            "GTT",
            "Layer42",
            "Allstream",
            "Equinix, Inc.",
            "Zayo Group",
            "Masergy",
            "CenturyLink",
            "AT&T",
            "IX Reach",
            "Comcast",
            "Sprint",
            "XO Communications",
            "HopOne",
            "RCN",
            "PacketFabric",
            "Telus",
            "Arelion",
            "China Mobile International",
            "Epsilon",
        ],
        "availableMacSecPortSpeeds": ["100G", "10G"],
        "availableBillingModes": [
            {"billingMode": "PayAsYouGo", "availablePortSpeeds": ["100G", "1G", "10G"]},
        ],
    });

    let four_hundred_gig_meet_me_room = json!({
        "locationCode": "EqSe2-WBE",
        "locationName": "Westin Building Exchange, Seattle, WA | Westin Building Exchange - SEA10 - Main FMMR, Seattle, WA",
        "region": "us-west-2",
        "availablePortSpeeds": ["100G", "1G", "10G", "400G"],
        "availableMacSecPortSpeeds": ["100G", "10G", "400G"],
        "availableBillingModes": [
            {"billingMode": "PayAsYouGo", "availablePortSpeeds": ["100G", "1G", "10G", "400G"]},
        ],
    });

    // The recorded metro site: it lands nothing faster than 10G and still publishes the
    // whole five-tier ladder, each tier on the ports flat-rate transfer is sold on
    // rather than on the location's own — 100G among them, which this location does not
    // land — while its usage-based mode is published on its own two speeds.
    let metro_site = json!({
        "locationCode": "TPS19",
        "locationName": "TierPoint, Seattle, WA",
        "region": "us-west-2",
        "availablePortSpeeds": ["1G", "10G"],
        "availableProviders": [
            "Verizon",
            "Zayo Group",
            "TierPoint",
            "AT&T",
            "XO Communications",
            "Arelion",
        ],
        // MACsec on its one eligible port.
        "availableMacSecPortSpeeds": ["10G"],
        "availableBillingModes": [
            {"billingMode": "PayAsYouGo", "availablePortSpeeds": ["1G", "10G"]},
            {
                "billingMode": "FlatRateTier1",
                "availablePortSpeeds": ["10G", "100G"],
                "includedRegions": ["us-west-2"],
            },
            {
                "billingMode": "FlatRateTier2",
                "availablePortSpeeds": ["10G", "100G"],
                "includedRegions": [
                    "us-east-2",
                    "eu-west-1",
                    "us-east-1",
                    "eu-west-2",
                    "us-west-1",
                ],
            },
            {
                "billingMode": "FlatRateTier3",
                "availablePortSpeeds": ["10G", "100G"],
                "includedRegions": [
                    "eu-north-1",
                    "eu-west-3",
                    "eu-central-1",
                    "sa-east-1",
                    "ap-northeast-3",
                    "eu-south-1",
                    "ap-northeast-1",
                    "ca-central-1",
                    "ca-west-1",
                    "eu-south-2",
                    "eu-central-2",
                ],
            },
            {
                "billingMode": "FlatRateTier4",
                "availablePortSpeeds": ["10G", "100G"],
                "includedRegions": [
                    "ap-south-1",
                    "af-south-1",
                    "ap-east-1",
                    "ap-northeast-2",
                    "ap-southeast-4",
                    "mx-central-1",
                    "ap-southeast-1",
                    "ap-southeast-2",
                    "il-central-1",
                ],
            },
            {
                "billingMode": "FlatRateTier5",
                "availablePortSpeeds": ["10G", "100G"],
                "includedRegions": [
                    "ap-southeast-6",
                    "me-south-1",
                    "ap-southeast-7",
                    "ap-southeast-3",
                    "me-central-1",
                    "ap-south-2",
                    "ap-southeast-5",
                    "ap-east-2",
                ],
            },
        ],
    });

    // The recorded Portland building: a whole-building row — an unsuffixed code, the
    // building alone as its name, a roster of seven opening on the delivery partner
    // only the Hillsboro building shares, and the same five bands the other Pacific
    // Northwest locations publish.
    let portland_building = json!({
        "locationCode": "PEH51",
        "locationName": "Pittock Block, Portland, OR",
        "region": "us-west-2",
        "availablePortSpeeds": ["100G", "1G", "10G"],
        "availableProviders": [
            "Datapath.io GmbH",
            "Verizon",
            "Allstream",
            "Zayo Group",
            "AT&T",
            "XO Communications",
            "Arelion",
        ],
        "availableMacSecPortSpeeds": ["100G", "10G"],
        "availableBillingModes": [
            {"billingMode": "PayAsYouGo", "availablePortSpeeds": ["100G", "1G", "10G"]},
            {
                "billingMode": "FlatRateTier1",
                "availablePortSpeeds": ["10G", "100G"],
                "includedRegions": ["us-west-2"],
            },
            {
                "billingMode": "FlatRateTier2",
                "availablePortSpeeds": ["10G", "100G"],
                "includedRegions": [
                    "us-east-2",
                    "eu-west-1",
                    "us-east-1",
                    "eu-west-2",
                    "us-west-1",
                ],
            },
            {
                "billingMode": "FlatRateTier3",
                "availablePortSpeeds": ["10G", "100G"],
                "includedRegions": [
                    "eu-north-1",
                    "eu-west-3",
                    "eu-central-1",
                    "sa-east-1",
                    "ap-northeast-3",
                    "eu-south-1",
                    "ap-northeast-1",
                    "ca-central-1",
                    "ca-west-1",
                    "eu-south-2",
                    "eu-central-2",
                ],
            },
            {
                "billingMode": "FlatRateTier4",
                "availablePortSpeeds": ["10G", "100G"],
                "includedRegions": [
                    "ap-south-1",
                    "af-south-1",
                    "ap-east-1",
                    "ap-northeast-2",
                    "ap-southeast-4",
                    "mx-central-1",
                    "ap-southeast-1",
                    "ap-southeast-2",
                    "il-central-1",
                ],
            },
            {
                "billingMode": "FlatRateTier5",
                "availablePortSpeeds": ["10G", "100G"],
                "includedRegions": [
                    "ap-southeast-6",
                    "me-south-1",
                    "ap-southeast-7",
                    "ap-southeast-3",
                    "me-central-1",
                    "ap-south-2",
                    "ap-southeast-5",
                    "ap-east-2",
                ],
            },
        ],
    });

    for expected in [
        &las_vegas,
        &carrier_hotel_partner,
        &metro_site,
        &portland_building,
    ] {
        let case = expected["locationCode"].as_str().unwrap_or_default();
        let answered = location_of(&locations, case);
        assert_eq!(
            answered, *expected,
            "case {case:?}: expected the catalog's published location, got {answered:?}"
        );
    }

    // The 400G demarcation's own partner roster is the carrier hotel's, so only the
    // members this row is about are spelled out.
    let case = "EqSe2-WBE";
    let answered = location_of(&locations, case);
    for member in [
        "locationCode",
        "locationName",
        "region",
        "availablePortSpeeds",
        "availableMacSecPortSpeeds",
        "availableBillingModes",
    ] {
        assert_eq!(
            answered[member], four_hundred_gig_meet_me_room[member],
            "case {case:?}: expected {member} {:?}, got {:?}",
            four_hundred_gig_meet_me_room[member], answered[member]
        );
    }
    assert_eq!(
        answered["availableProviders"], carrier_hotel_partner["availableProviders"],
        "case {case:?}: both demarcations of one building publish its partners, got {:?}",
        answered["availableProviders"]
    );
}

#[tokio::test]
async fn a_location_publishes_the_flat_rate_modes_the_catalog_holds_for_it() {
    // One Region's locations, spanning the ladder: none, one tier, two, three, five,
    // and a port-pair tier in another Region — a location's modes are its own, not its
    // Region's.
    let dx = Emulator::in_region("us-west-2");
    let (status, locations) = describe_locations(&dx).await;
    assert_eq!(status, 200, "expected 200, got {status} with {locations:?}");

    // (locationCode, the billing modes published there, in order)
    let rows: &[(&str, &[&str])] = &[
        ("EqSe2-EQ", &["PayAsYouGo"]),
        ("EqSe3-EQ", &["PayAsYouGo"]),
        ("Pittock-OPX", &["PayAsYouGo", "FlatRateTier1"]),
        (
            "FlexHB1",
            &["PayAsYouGo", "FlatRateTier1", "FlatRateTier2"],
        ),
        (
            "T5PDX",
            &[
                "PayAsYouGo",
                "FlatRateTier1",
                "FlatRateTier2",
                "FlatRateTier3",
            ],
        ),
        (
            "SNAP",
            &[
                "PayAsYouGo",
                "FlatRateTier1",
                "FlatRateTier2",
                "FlatRateTier3",
                "FlatRateTier4",
                "FlatRateTier5",
            ],
        ),
        // A whole ladder at a location that lands nothing faster than 10G: how deep a
        // ladder is is the location's own data, not a function of its port speeds.
        (
            "TPS19",
            &[
                "PayAsYouGo",
                "FlatRateTier1",
                "FlatRateTier2",
                "FlatRateTier3",
                "FlatRateTier4",
                "FlatRateTier5",
            ],
        ),
    ];

    for (case, expected) in rows {
        let answered: Vec<String> = billing_modes_of(&locations, case)
            .iter()
            .map(|mode| mode["billingMode"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            answered, *expected,
            "case {case:?}: expected billing modes {expected:?}, got {answered:?}"
        );
    }

    // A tier's Regions are the LOCATION's band, measured from where it stands: two
    // locations of one Region standing in one metro publish that metro's band alike,
    // and two standing in different metros need not — the recorded five-tier ladders of
    // this Region's two whole-building locations differ on their nearest band.
    let tier_one_of = |code: &str| -> Value {
        billing_modes_of(&locations, code)
            .into_iter()
            .find(|mode| mode["billingMode"] == json!("FlatRateTier1"))
            .map(|mode| mode["includedRegions"].clone())
            .unwrap_or(Value::Null)
    };
    // (case, one location, another, whether the two publish one band)
    let band_rows: &[(&str, &str, &str, bool)] = &[
        ("two locations of one metro", "ECPO1", "T5PDX", true),
        (
            "another location of that metro",
            "ECPO1",
            "Pittock-OPX",
            true,
        ),
        (
            "two metros one band set reaches every Region from alike",
            "ECPO1",
            "TPS19",
            true,
        ),
        (
            "two locations of one Region in different metros",
            "ECPO1",
            "SNAP",
            false,
        ),
    ];
    for (case, one, other, alike) in band_rows {
        let (first, second) = (tier_one_of(one), tier_one_of(other));
        assert_ne!(
            first,
            Value::Null,
            "case {case:?}: {one} publishes a nearest band, got {first:?}"
        );
        assert_ne!(
            second,
            Value::Null,
            "case {case:?}: {other} publishes a nearest band, got {second:?}"
        );
        assert_eq!(
            first == second,
            *alike,
            "case {case:?}: expected the nearest bands of {one} and {other} to be alike={alike}, got {first:?} and {second:?}"
        );
    }

    // A port-pair tier is a `BillingMode` too, and a location that publishes one is
    // answered with it.
    let dx = Emulator::in_region("eu-west-2");
    let (status, locations) = describe_locations(&dx).await;
    assert_eq!(status, 200, "expected 200, got {status} with {locations:?}");
    let case = "EqLD5-EQ";
    let answered: Vec<String> = billing_modes_of(&locations, case)
        .iter()
        .map(|mode| mode["billingMode"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        answered,
        vec![
            "PayAsYouGo".to_string(),
            "FlatRateTier1".to_string(),
            "FlatRateTier2".to_string(),
            "PortPairFlatRateTier1".to_string(),
        ],
        "case {case:?}: a published port-pair tier is answered as published, got {answered:?}"
    );
}

/// One row of the round-trip table: the case, the record the catalog holds, and the
/// billing modes it must publish (`None` where only the usage-based mode is).
type RoundTripRow<'a> = (&'a str, LocationRecord, Vec<(&'a str, Vec<&'a str>)>);

/// A flat-rate mode a catalog record carries.
fn flat_rate(billing_mode: &str, included_regions: &[&str]) -> LocationFlatRateMode {
    LocationFlatRateMode {
        billing_mode: billing_mode.to_string(),
        included_regions: included_regions
            .iter()
            .map(|region| (*region).to_string())
            .collect(),
    }
}

/// A catalog record, written as the catalog holds one.
fn record(
    code: &str,
    name: &str,
    port_speeds: &[&str],
    offers_mac_sec: bool,
    providers: &[&str],
    flat_rate_modes: Vec<LocationFlatRateMode>,
) -> LocationRecord {
    LocationRecord {
        location_code: code.to_string(),
        location_name: name.to_string(),
        region: "us-west-2".to_string(),
        available_port_speeds: port_speeds
            .iter()
            .map(|speed| (*speed).to_string())
            .collect(),
        available_providers: providers
            .iter()
            .map(|provider| (*provider).to_string())
            .collect(),
        offers_mac_sec,
        flat_rate_modes,
    }
}

#[tokio::test]
async fn whatever_the_catalog_publishes_for_a_location_reaches_the_wire() {
    // The rule the catalog has to satisfy: a published value is ANSWERED, never
    // assembled. The rows below are the shapes a published location takes — an
    // unsuffixed code with the building alone as its name, a suffixed code with a
    // partner site, a one-partner roster, a tier whose Regions include the location's
    // own and span two continents in an order no geography walks, and a port-pair
    // tier — plus the three kinds of mode a client could not order and so is not shown.
    let rows: Vec<RoundTripRow<'_>> = vec![
        (
            "a building's own code and name, with no partner anywhere in them",
            record(
                "PROBE1",
                "Probe Exchange One, Nowhere, NV",
                &["1G", "10G", "100G"],
                true,
                &["Megaport"],
                vec![flat_rate("FlatRateTier4", &["us-west-2", "eu-west-1"])],
            ),
            vec![
                ("PayAsYouGo", vec!["1G", "10G", "100G"]),
                ("FlatRateTier4", vec!["10G", "100G"]),
            ],
        ),
        (
            "a partner demarcation: a suffixed code and a two-part name",
            record(
                "PROBE2-XYZ",
                "Probe Exchange Two, Nowhere, NV | XYZ Colo, Suite 400, Nowhere, NV",
                &["1G", "10G"],
                false,
                &["Megaport", "AT&T", "Crown Castle"],
                vec![flat_rate("FlatRateTier1", &["ap-south-1"])],
            ),
            vec![
                ("PayAsYouGo", vec!["1G", "10G"]),
                ("FlatRateTier1", vec!["10G", "100G"]),
            ],
        ),
        (
            "a port-pair tier beside a per-port tier",
            record(
                "PROBE3",
                "Probe Exchange Three, Nowhere, NV",
                &["10G", "100G"],
                true,
                &["Cox Business"],
                vec![
                    flat_rate("FlatRateTier2", &["sa-east-1", "us-west-2"]),
                    flat_rate("PortPairFlatRateTier5", &["eu-north-1"]),
                ],
            ),
            vec![
                ("PayAsYouGo", vec!["10G", "100G"]),
                ("FlatRateTier2", vec!["10G", "100G"]),
                ("PortPairFlatRateTier5", vec!["10G", "100G"]),
            ],
        ),
        (
            "a mode the modelled enum does not name, and one including no Region",
            record(
                "PROBE4",
                "Probe Exchange Four, Nowhere, NV",
                &["10G"],
                true,
                &["Telus"],
                vec![
                    flat_rate("FlatRateTier9", &["us-west-1"]),
                    flat_rate("FlatRateTier3", &[]),
                    flat_rate("FlatRateTier2", &["us-east-1"]),
                ],
            ),
            vec![
                ("PayAsYouGo", vec!["10G"]),
                ("FlatRateTier2", vec!["10G", "100G"]),
            ],
        ),
        (
            "a location landing no port a flat-rate mode is sold on",
            record(
                "PROBE5",
                "Probe Exchange Five, Nowhere, NV",
                &["1G"],
                false,
                &["GTT"],
                vec![flat_rate("FlatRateTier1", &["us-west-2"])],
            ),
            vec![("PayAsYouGo", vec!["1G"])],
        ),
    ];

    for (case, held, expected_modes) in rows {
        let dx = Emulator::in_region("us-west-2");
        // No operation creates a location, so the record is put in the store the
        // handler reads — the catalog's own seam.
        {
            let state = dx
                .engine()
                .state::<ComAmazonawsDirectconnectOvertureserviceState>();
            let mut store = state.lock();
            store.locations.clear();
            store.location_order.clear();
            store.location_order.push(held.location_code.clone());
            store
                .locations
                .insert(held.location_code.clone(), held.clone());
        }

        let (status, locations) = describe_locations(&dx).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} with {locations:?}"
        );
        let answered = location_of(&locations, &held.location_code);

        assert_eq!(
            answered["locationCode"],
            json!(held.location_code),
            "case {case:?}: expected the code the catalog holds, got {:?}",
            answered["locationCode"]
        );
        assert_eq!(
            answered["locationName"],
            json!(held.location_name),
            "case {case:?}: expected the name the catalog holds, got {:?}",
            answered["locationName"]
        );
        assert_eq!(
            answered["availableProviders"],
            json!(held.available_providers),
            "case {case:?}: expected the partners the catalog holds, got {:?}",
            answered["availableProviders"]
        );

        let modes = answered["availableBillingModes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let names: Vec<String> = modes
            .iter()
            .map(|mode| mode["billingMode"].as_str().unwrap_or_default().to_string())
            .collect();
        let expected_names: Vec<String> = expected_modes
            .iter()
            .map(|(name, _)| (*name).to_string())
            .collect();
        assert_eq!(
            names, expected_names,
            "case {case:?}: expected billing modes {expected_names:?}, got {modes:?}"
        );
        for (offset, (name, speeds)) in expected_modes.iter().enumerate() {
            assert_eq!(
                modes[offset]["availablePortSpeeds"],
                json!(speeds),
                "case {case:?}: expected {name} on {speeds:?}, got {:?}",
                modes[offset]["availablePortSpeeds"]
            );
        }
        // Every flat-rate mode's Regions are the ones the record holds, in that order —
        // and none at all where the location lands no port such a mode is sold on.
        let lands_a_flat_rate_port = held
            .available_port_speeds
            .iter()
            .any(|speed| FLAT_RATE_PORT_SPEEDS.contains(&speed.as_str()));
        let held_regions: Vec<Vec<String>> = held
            .flat_rate_modes
            .iter()
            .filter(|mode| {
                lands_a_flat_rate_port
                    && BILLING_MODE_VALUES.contains(&mode.billing_mode.as_str())
                    && !mode.included_regions.is_empty()
            })
            .map(|mode| mode.included_regions.clone())
            .collect();
        let answered_regions: Vec<Vec<String>> = modes
            .iter()
            .skip(1)
            .map(|mode| {
                mode["includedRegions"]
                    .as_array()
                    .map(|regions| {
                        regions
                            .iter()
                            .map(|region| region.as_str().unwrap_or_default().to_string())
                            .collect()
                    })
                    .unwrap_or_default()
            })
            .collect();
        assert_eq!(
            answered_regions, held_regions,
            "case {case:?}: expected the Regions the catalog holds {held_regions:?}, got {answered_regions:?}"
        );
        // The usage-based mode includes no Region's transfer in a fixed fee.
        assert!(
            modes[0].get("includedRegions").is_none(),
            "case {case:?}: the usage-based mode publishes no includedRegions, got {:?}",
            modes[0]
        );
    }
}

#[tokio::test]
async fn every_published_location_keeps_its_own_lists_consistent() {
    let catalog = built_in_location_catalog();
    let regions: BTreeSet<&str> = catalog
        .iter()
        .map(|location| location.region.as_str())
        .collect();

    let mut unsuffixed_building_only = 0_usize;
    let mut suffixed_with_partner_site = 0_usize;
    let mut locations_without_100g = 0_usize;
    let mut locations_landing_100g = 0_usize;
    let mut locations_landing_400g = 0_usize;
    let mut modes_per_location: BTreeMap<String, usize> = BTreeMap::new();

    for region in regions {
        let dx = Emulator::in_region(region);
        let (status, locations) = describe_locations(&dx).await;
        assert_eq!(
            status, 200,
            "case {region:?}: expected 200, got {status} with {locations:?}"
        );

        for location in &locations {
            let case = location["locationCode"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            assert!(
                !case.is_empty(),
                "case {region:?}: every location publishes a code, got {location:?}"
            );
            let name = location["locationName"].as_str().unwrap_or_default();
            assert!(
                !name.is_empty(),
                "case {case:?}: every location publishes a name, got {location:?}"
            );
            assert_eq!(
                location["region"],
                json!(region),
                "case {case:?}: a location is answered in its own Region, got {:?}",
                location["region"]
            );

            // A code either carries a partner suffix, in which case the name names that
            // partner's site after the building, or it does not, in which case the name
            // is the building alone.
            if case.contains('-') {
                assert!(
                    name.contains(" | "),
                    "case {case:?}: a partner demarcation names the building and the partner's site, got {name:?}"
                );
                suffixed_with_partner_site += 1;
            } else {
                assert!(
                    !name.contains(" | "),
                    "case {case:?}: a location published for a whole building names the building alone, got {name:?}"
                );
                unsuffixed_building_only += 1;
            }

            let speeds: Vec<&str> = location["availablePortSpeeds"]
                .as_array()
                .map(|speeds| {
                    speeds
                        .iter()
                        .map(|speed| speed.as_str().unwrap_or_default())
                        .collect()
                })
                .unwrap_or_default();
            assert!(
                !speeds.is_empty() && speeds.iter().all(|speed| DEDICATED_PORT_SPEEDS.contains(speed)),
                "case {case:?}: port speeds come from {DEDICATED_PORT_SPEEDS:?}, got {speeds:?}"
            );
            let mut known = DEDICATED_PORT_SPEEDS.iter();
            assert!(
                speeds.iter().all(|speed| known.any(|k| k == speed)),
                "case {case:?}: port speeds are published in {DEDICATED_PORT_SPEEDS:?} order without repeats, got {speeds:?}"
            );
            // The port-speed shapes the per-mode rule below has to hold over, each
            // proved present once the whole catalog has been walked.
            if speeds.contains(&"400G") {
                locations_landing_400g += 1;
            }
            if speeds.contains(&"100G") {
                locations_landing_100g += 1;
            } else {
                locations_without_100g += 1;
            }

            let mac_sec: Vec<&str> = location["availableMacSecPortSpeeds"]
                .as_array()
                .map(|speeds| {
                    speeds
                        .iter()
                        .map(|speed| speed.as_str().unwrap_or_default())
                        .collect()
                })
                .unwrap_or_default();
            let narrowed: Vec<&str> = speeds
                .iter()
                .copied()
                .filter(|speed| MAC_SEC_PORT_SPEEDS.contains(speed))
                .collect();
            assert!(
                mac_sec.is_empty() || mac_sec == narrowed,
                "case {case:?}: MACsec speeds are this location's own speeds narrowed to {MAC_SEC_PORT_SPEEDS:?} ({narrowed:?}) or none, got {mac_sec:?}"
            );

            let providers: Vec<&str> = location["availableProviders"]
                .as_array()
                .map(|providers| {
                    providers
                        .iter()
                        .map(|provider| provider.as_str().unwrap_or_default())
                        .collect()
                })
                .unwrap_or_default();
            assert!(
                !providers.is_empty() && in_published_order(&providers),
                "case {case:?}: a location publishes its own partners in the catalog's order ({DIRECT_CONNECT_PROVIDERS:?}), got {providers:?}"
            );

            let modes = location["availableBillingModes"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                modes.first(),
                Some(&json!({
                    "billingMode": USAGE_BILLING_MODE,
                    "availablePortSpeeds": speeds,
                })),
                "case {case:?}: a location publishes the usage-based mode first, on its own port speeds and with no includedRegions, got {modes:?}"
            );
            // A flat-rate mode's ports are the MODE's, the same wherever it is
            // published, rather than the location's own speeds or a narrowing of them.
            let flat_rate_speeds: Vec<&str> = FLAT_RATE_PORT_SPEEDS.to_vec();
            for mode in modes.iter().skip(1) {
                let name = mode["billingMode"].as_str().unwrap_or_default();
                assert!(
                    BILLING_MODE_VALUES.contains(&name) && name != USAGE_BILLING_MODE,
                    "case {case:?}: a flat-rate mode names a modelled BillingMode other than the usage-based one, got {mode:?}"
                );
                assert_eq!(
                    mode["availablePortSpeeds"],
                    json!(flat_rate_speeds),
                    "case {case:?}: a flat-rate mode is offered on the ports flat-rate transfer is sold on {flat_rate_speeds:?}, got {:?}",
                    mode["availablePortSpeeds"]
                );
                // Published at all means orderable here: a location landing no port a
                // flat-rate mode is sold on publishes no such mode.
                assert!(
                    speeds
                        .iter()
                        .any(|speed| FLAT_RATE_PORT_SPEEDS.contains(speed)),
                    "case {case:?}: a location publishing a flat-rate mode lands one of {FLAT_RATE_PORT_SPEEDS:?}, got {speeds:?}"
                );
                let included = mode["includedRegions"].as_array().cloned().unwrap_or_default();
                assert!(
                    !included.is_empty(),
                    "case {case:?}: a flat-rate mode includes the Regions its fee covers, got {mode:?}"
                );
            }
            modes_per_location.insert(case, modes.len());
        }
    }

    // The catalog has to hold BOTH published shapes, or the rule above is vacuous.
    assert!(
        unsuffixed_building_only > 0 && suffixed_with_partner_site > 0,
        "the catalog publishes locations for whole buildings and for partner demarcations, got {unsuffixed_building_only} and {suffixed_with_partner_site}"
    );
    // Likewise for the port-speed shapes the per-mode rule generalises over: a location
    // landing no flat-rate-capable 100G port, one landing 100G, and one landing 400G
    // (which no flat-rate mode is sold on).
    for (case, seen) in [
        ("a location landing no 100G port", locations_without_100g),
        ("a location landing 100G", locations_landing_100g),
        ("a location landing 400G", locations_landing_400g),
    ] {
        assert!(
            seen > 0,
            "case {case:?}: the catalog must hold one for the per-mode rule to be observable, got {seen}"
        );
    }
    // Per location, not per Region: some locations offer flat-rate modes and some
    // offer the usage-based mode alone.
    let counts: BTreeSet<usize> = modes_per_location.values().copied().collect();
    assert!(
        counts.len() > 2 && counts.contains(&1),
        "flat-rate modes are per-location data, so the catalog must publish locations without one and locations with several, got {modes_per_location:?}"
    );
}

#[tokio::test]
async fn a_delivery_partner_is_published_only_where_it_delivers() {
    // `availableProviders` is the location's own roster: one location's partner need
    // not be another's, even in the same Region, and the roster admits a partner only
    // one location names.
    let dx = Emulator::in_region("us-west-2");
    let (status, locations) = describe_locations(&dx).await;
    assert_eq!(status, 200, "expected 200, got {status} with {locations:?}");

    let providers_of = |code: &str| -> BTreeSet<String> {
        location_of(&locations, code)["availableProviders"]
            .as_array()
            .map(|providers| {
                providers
                    .iter()
                    .map(|provider| provider.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default()
    };

    // (case, the partner, the location publishing it, a location of the same Region
    // that does not)
    let rows: &[(&str, &str, &str, &str)] = &[
        (
            "a partner only the Las Vegas building names",
            "Crown Castle",
            "SNAP",
            "EqSe2-EQ",
        ),
        (
            "a second partner only that building names",
            "Cox Business",
            "SNAP",
            "TPS19",
        ),
        (
            "a carrier-hotel partner the metro site does not reach",
            "Telstra",
            "EqSe2-EQ",
            "SNAP",
        ),
        (
            "a partner the carrier hotel reaches and the metro site does not",
            "Megaport",
            "FlexHB1",
            "TPS19",
        ),
        (
            "the metro site's own operator, which only it names",
            "TierPoint",
            "TPS19",
            "EqSe2-EQ",
        ),
        (
            "a partner only the Hillsboro building names",
            "Datapath.io GmbH",
            "ECPO1",
            "EqSe2-EQ",
        ),
        (
            "the building operator delivering at its own site",
            "EdgeConneX",
            "ECPO1",
            "SNAP",
        ),
    ];

    for (case, partner, publishing, not_publishing) in rows {
        assert!(
            providers_of(publishing).contains(*partner),
            "case {case:?}: {publishing} publishes {partner}, got {:?}",
            providers_of(publishing)
        );
        assert!(
            !providers_of(not_publishing).contains(*partner),
            "case {case:?}: {not_publishing} does not, got {:?}",
            providers_of(not_publishing)
        );
        assert!(
            DIRECT_CONNECT_PROVIDERS.contains(partner),
            "case {case:?}: the roster admits {partner}, got {DIRECT_CONNECT_PROVIDERS:?}"
        );
    }
}

#[tokio::test]
async fn describing_locations_changes_nothing_a_later_caller_sees() {
    let dx = Emulator::in_region("us-west-2");
    let (status, first) = describe_locations(&dx).await;
    assert_eq!(status, 200, "expected 200, got {status} with {first:?}");

    // A create at one of those locations, then the same read again: the catalog is
    // location data, so neither the read nor the create touches it.
    let code = first[0]["locationCode"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let (create_status, created) = dx
        .call(
            "CreateConnection",
            json!({"connectionName": "catalog-read", "location": &code, "bandwidth": "1Gbps"}),
        )
        .await;
    assert_eq!(
        create_status, 200,
        "setup: expected CreateConnection at {code:?} to succeed, got {create_status} with {created}"
    );

    let (status, again) = describe_locations(&dx).await;
    assert_eq!(status, 200, "expected 200, got {status} with {again:?}");
    assert_eq!(
        again, first,
        "case {code:?}: a second read must answer the same catalog, got {again:?}"
    );
}

#[tokio::test]
async fn an_empty_catalog_answers_200_with_an_empty_list() {
    let dx = Emulator::in_region("us-east-1");
    // No operation empties the catalog, so the store is emptied directly through the
    // shared engine — the same store the handler reads.
    dx.engine()
        .state::<ComAmazonawsDirectconnectOvertureserviceState>()
        .lock()
        .locations
        .clear();

    let (status, locations) = describe_locations(&dx).await;
    assert_eq!(
        status, 200,
        "an empty catalog is still a 200, got {status} with {locations:?}"
    );
    assert!(
        locations.is_empty(),
        "an empty catalog answers an empty list, got {locations:?}"
    );
}

/// The ladder FAMILY and the tier number a `BillingMode` names: `FlatRateTier3` is
/// tier 3 of the per-port flat-rate ladder, `PortPairFlatRateTier1` tier 1 of the
/// port-pair one — `BillingMode` carries five of each beside the usage-based mode
/// (`smithy_query(query="shape",shape="BillingMode")`). `None` for a mode that is no
/// tier, which is the usage-based one.
fn tier_of(billing_mode: &str) -> Option<(&'static str, u64)> {
    for (family, prefix) in [
        ("port-pair flat-rate", "PortPairFlatRateTier"),
        ("flat-rate", "FlatRateTier"),
    ] {
        if let Some(number) = billing_mode.strip_prefix(prefix) {
            return number.parse().ok().map(|number| (family, number));
        }
    }
    None
}

/// The ladders one answered `Location` publishes: per family, each tier it publishes
/// in published order, with the Regions that tier's fee includes.
fn ladders_of(location: &Value) -> BTreeMap<&'static str, Vec<(u64, Vec<String>)>> {
    let mut ladders: BTreeMap<&'static str, Vec<(u64, Vec<String>)>> = BTreeMap::new();
    for mode in location["availableBillingModes"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        let Some((family, number)) = tier_of(mode["billingMode"].as_str().unwrap_or_default())
        else {
            continue;
        };
        let included: Vec<String> = mode["includedRegions"]
            .as_array()
            .map(|regions| {
                regions
                    .iter()
                    .map(|region| region.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        ladders.entry(family).or_default().push((number, included));
    }
    ladders
}

#[tokio::test]
async fn a_flat_rate_ladder_publishes_disjoint_bands_at_every_location() {
    // The rule under test, over EVERY location of EVERY Region the catalog holds: a
    // flat-rate tier is a distance band, so one ladder's tiers come in ascending order
    // and each names only the Regions its OWN fee covers — a Region a nearer tier
    // covers is never named again further up, which is what a tier built as "the tier
    // below plus these" would do.
    let catalog = built_in_location_catalog();
    let regions: BTreeSet<&str> = catalog
        .iter()
        .map(|location| location.region.as_str())
        .collect();

    let mut deepest_ladder = 0_usize;
    let mut ladder_families: BTreeSet<&'static str> = BTreeSet::new();

    for region in regions {
        let dx = Emulator::in_region(region);
        let (status, locations) = describe_locations(&dx).await;
        assert_eq!(
            status, 200,
            "case {region:?}: expected 200, got {status} with {locations:?}"
        );

        for location in &locations {
            let code = location["locationCode"].as_str().unwrap_or_default();
            for (family, tiers) in ladders_of(location) {
                let case = format!("{code} {family}");
                ladder_families.insert(family);
                deepest_ladder = deepest_ladder.max(tiers.len());

                let published: Vec<u64> = tiers.iter().map(|(number, _)| *number).collect();
                let mut ascending = published.clone();
                ascending.sort_unstable();
                ascending.dedup();
                assert_eq!(
                    published, ascending,
                    "case {case:?}: a ladder publishes each of its tiers once, in ascending order, got {published:?}"
                );

                // Every Region covered so far, with the tier whose fee covers it: a
                // second tier naming it is the nesting this rule forbids.
                let mut covered: BTreeMap<String, u64> = BTreeMap::new();
                for (number, included) in &tiers {
                    assert!(
                        !included.is_empty(),
                        "case {case:?}: tier {number} publishes the Regions its fee covers, got {included:?}"
                    );
                    for named in included {
                        let already = covered.insert(named.clone(), *number);
                        assert!(
                            already.is_none(),
                            "case {case:?}: tier {number} names {named:?}, which tier {already:?} already covers — each tier is its own band, not the tier below with more Regions added"
                        );
                    }
                }
            }
        }
    }

    // Both would be vacuous if the catalog published no ladder deep enough for a band
    // to be able to repeat a nearer one.
    assert!(
        deepest_ladder >= 3,
        "the catalog must publish a ladder of at least three tiers for disjointness to be observable, got {deepest_ladder}"
    );
    assert!(
        ladder_families.contains("flat-rate") && ladder_families.contains("port-pair flat-rate"),
        "the catalog must publish both ladder families, got {ladder_families:?}"
    );
}

#[tokio::test]
async fn each_region_a_published_fee_covers_is_named_by_one_tier() {
    // Source: the recorded `DescribeLocations` response for `us-west-2` — the
    // five-tier ladder the FIRST location publishing one in that Region publishes,
    // whose tiers are the distance bands written in the service's
    // `published_locations` module for that location's metro.
    //
    // The rows span the ladder: the nearest band, the trans-Atlantic band that also
    // covers the location's own Region, the band reaching the rest of Europe, Canada,
    // South America and the nearer Asia Pacific, the band reaching South Asia, Africa
    // and Oceania, and the farthest band — including the newer Regions a ladder built
    // by accumulation over a short roster leaves in no tier at all.
    let dx = Emulator::in_region("us-west-2");
    let (status, locations) = describe_locations(&dx).await;
    assert_eq!(status, 200, "expected 200, got {status} with {locations:?}");

    let five_tier = built_in_location_catalog()
        .into_iter()
        .find(|location| location.region == "us-west-2" && location.flat_rate_modes.len() == 5)
        .expect("the catalog publishes a five-tier ladder in this Region");
    let modes = billing_modes_of(&locations, &five_tier.location_code);

    let tiers_naming = |region: &str| -> Vec<String> {
        modes
            .iter()
            .filter(|mode| {
                mode["includedRegions"]
                    .as_array()
                    .is_some_and(|included| included.iter().any(|named| named == &json!(region)))
            })
            .map(|mode| mode["billingMode"].as_str().unwrap_or_default().to_string())
            .collect()
    };

    // (case, the Region, the one tier whose fee covers it)
    let rows: &[(&str, &str, &str)] = &[
        ("the nearest Region", "us-west-1", "FlatRateTier1"),
        ("the location's own Region", "us-west-2", "FlatRateTier2"),
        ("across the Atlantic", "eu-west-1", "FlatRateTier2"),
        ("the other side of this continent", "us-east-1", "FlatRateTier2"),
        ("the rest of Europe", "eu-west-3", "FlatRateTier3"),
        ("the nearer Asia Pacific", "ap-southeast-1", "FlatRateTier3"),
        ("a newer Canadian Region", "ca-west-1", "FlatRateTier3"),
        ("South America", "sa-east-1", "FlatRateTier3"),
        ("South Asia", "ap-south-1", "FlatRateTier4"),
        ("Africa", "af-south-1", "FlatRateTier4"),
        ("Oceania", "ap-southeast-2", "FlatRateTier4"),
        ("a newer Region in Israel", "il-central-1", "FlatRateTier4"),
        ("a newer Region in Mexico", "mx-central-1", "FlatRateTier4"),
        ("the Middle East", "me-central-1", "FlatRateTier5"),
        ("the farthest Asia Pacific", "ap-east-2", "FlatRateTier5"),
    ];

    for (case, region, expected) in rows {
        let answered = tiers_naming(region);
        assert_eq!(
            answered,
            vec![(*expected).to_string()],
            "case {case:?}: {region} is covered by {expected} and by no other tier, got {answered:?}"
        );
    }

    // A Region no published fee covers is named by no tier, rather than falling into
    // the widest one because that tier was written as "every Region the catalog knows".
    for case in ["us-gov-west-1", "cn-north-1"] {
        let answered = tiers_naming(case);
        assert!(
            answered.is_empty(),
            "case {case:?}: a Region no published fee covers is named by no tier, got {answered:?}"
        );
    }
}

#[tokio::test]
async fn a_shorter_ladder_publishes_the_nearer_bands_unchanged() {
    // A ladder is the LOCATION's, measured from where it stands, so a location
    // offering fewer tiers publishes the nearer bands of ITS OWN ladder exactly as the
    // five-tier location it shares that ladder with does, and publishes nothing past
    // its own last tier.
    let catalog = built_in_location_catalog();
    let nearest_band = |code: &str| -> Vec<String> {
        catalog
            .iter()
            .find(|location| location.location_code == code)
            .and_then(|location| location.flat_rate_modes.first())
            .map(|mode| mode.included_regions.clone())
            .unwrap_or_default()
    };
    let short = catalog
        .iter()
        .find(|location| location.region == "us-west-2" && location.flat_rate_modes.len() == 3)
        .map(|location| location.location_code.clone())
        .expect("the catalog publishes a three-tier ladder in this Region");
    // The five-tier location of the SAME ladder: the one whose nearest band is the
    // shorter location's. Another metro's five-tier ladder is a different ladder.
    let full = catalog
        .iter()
        .find(|location| {
            location.region == "us-west-2"
                && location.flat_rate_modes.len() == 5
                && nearest_band(&location.location_code) == nearest_band(&short)
        })
        .map(|location| location.location_code.clone())
        .expect("the catalog publishes a five-tier ladder on that same metro's bands");

    let dx = Emulator::in_region("us-west-2");
    let (status, locations) = describe_locations(&dx).await;
    assert_eq!(status, 200, "expected 200, got {status} with {locations:?}");

    let band = |code: &str, tier: &str| -> Value {
        billing_modes_of(&locations, code)
            .into_iter()
            .find(|mode| mode["billingMode"] == json!(tier))
            .map(|mode| mode["includedRegions"].clone())
            .unwrap_or(Value::Null)
    };

    for case in ["FlatRateTier1", "FlatRateTier2", "FlatRateTier3"] {
        assert_ne!(
            band(&short, case),
            Value::Null,
            "case {case:?}: the shorter ladder publishes this tier, got {:?}",
            band(&short, case)
        );
        assert_eq!(
            band(&short, case),
            band(&full, case),
            "case {case:?}: both locations publish one metro's band, got {:?} and {:?}",
            band(&short, case),
            band(&full, case)
        );
    }
    for case in ["FlatRateTier4", "FlatRateTier5"] {
        assert_eq!(
            band(&short, case),
            Value::Null,
            "case {case:?}: the shorter ladder stops at its own last tier, got {:?}",
            band(&short, case)
        );
        assert_ne!(
            band(&full, case),
            Value::Null,
            "case {case:?}: the five-tier ladder publishes this tier, got {:?}",
            band(&full, case)
        );
    }
}

/// The tiers of `code`'s ladder whose fee covers `region`, in published order.
fn tiers_covering(locations: &[Value], code: &str, region: &str) -> Vec<String> {
    billing_modes_of(locations, code)
        .iter()
        .filter(|mode| {
            mode["includedRegions"]
                .as_array()
                .is_some_and(|included| included.iter().any(|named| named == &json!(region)))
        })
        .map(|mode| mode["billingMode"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The strings one answered list member carries, in published order.
fn strings_of(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|speeds| {
            speeds
                .iter()
                .map(|speed| speed.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Every Region the catalog holds a location in, in sorted order.
fn catalog_regions() -> Vec<String> {
    let mut regions: Vec<String> = built_in_location_catalog()
        .into_iter()
        .map(|location| location.region)
        .collect();
    regions.sort();
    regions.dedup();
    regions
}

/// One location's ladder: each tier it publishes, in published order, with the
/// Regions that tier's fee includes.
type PublishedLadder = Vec<(String, Vec<String>)>;

/// The ladders published on one nearest band — one metro's — as (locationCode, ladder).
type LaddersOfOneMetro = Vec<(String, PublishedLadder)>;

#[tokio::test]
async fn each_metro_publishes_the_bands_measured_from_it() {
    // A flat-rate tier is a distance band measured from the LOCATION, not from the
    // Region that answers it, so two locations of one Region standing in different
    // metros publish different ladders.
    //
    // Source: the recorded `DescribeLocations` response for `us-west-2`, whose two
    // whole-building locations publish a five-tier ladder each, written per metro in
    // the service's `published_locations` module. The rows reach past the nearest
    // bands — the newer Asia Pacific, Middle Eastern, Canadian, European and Mexican
    // Regions among them — and include two Regions no published fee covers.
    let dx = Emulator::in_region("us-west-2");
    let (status, locations) = describe_locations(&dx).await;
    assert_eq!(status, 200, "expected 200, got {status} with {locations:?}");

    // (case, the location, the Region, the one tier of THAT location's ladder whose
    // fee covers it — "" where no tier of it does)
    let rows: &[(&str, &str, &str, &str)] = &[
        // The Oregon metro's ladder: its nearest band is the location's own Region.
        (
            "the location's own Region, from the metro it stands in",
            "ECPO1",
            "us-west-2",
            "FlatRateTier1",
        ),
        (
            "the Region next door, one band out from that metro",
            "ECPO1",
            "us-west-1",
            "FlatRateTier2",
        ),
        ("across the Atlantic", "ECPO1", "eu-west-2", "FlatRateTier2"),
        (
            "a Region in the farther Europe",
            "ECPO1",
            "eu-south-2",
            "FlatRateTier3",
        ),
        (
            "the third Japanese Region",
            "ECPO1",
            "ap-northeast-3",
            "FlatRateTier3",
        ),
        (
            "a newer Canadian Region",
            "ECPO1",
            "ca-west-1",
            "FlatRateTier3",
        ),
        (
            "South East Asia, which this metro bands farther out than the other does",
            "ECPO1",
            "ap-southeast-1",
            "FlatRateTier4",
        ),
        (
            "a newer Region in Mexico",
            "ECPO1",
            "mx-central-1",
            "FlatRateTier4",
        ),
        (
            "the second South Asian Region, in the farthest band from this metro",
            "ECPO1",
            "ap-south-2",
            "FlatRateTier5",
        ),
        (
            "a newer South East Asian Region in the farthest band",
            "ECPO1",
            "ap-southeast-5",
            "FlatRateTier5",
        ),
        ("the Middle East", "ECPO1", "me-south-1", "FlatRateTier5"),
        // The Las Vegas metro's ladder, measured from a metro the Region's own data
        // centres are NOT nearest to.
        (
            "the Region next door is the nearest band from this metro",
            "SNAP",
            "us-west-1",
            "FlatRateTier1",
        ),
        (
            "the location's own Region lies a band farther out",
            "SNAP",
            "us-west-2",
            "FlatRateTier2",
        ),
        (
            "South East Asia, nearer from this metro than from the other",
            "SNAP",
            "ap-southeast-1",
            "FlatRateTier3",
        ),
        (
            "the second South Asian Region, nearer from this metro",
            "SNAP",
            "ap-south-2",
            "FlatRateTier4",
        ),
        (
            "East Asia's special-administrative Region",
            "SNAP",
            "ap-east-1",
            "FlatRateTier4",
        ),
        (
            "the farthest band from this metro",
            "SNAP",
            "ap-southeast-6",
            "FlatRateTier5",
        ),
        // A Region no published fee covers is named by no tier of either ladder.
        ("a Region outside every fee", "ECPO1", "cn-north-1", ""),
        ("a partition no fee covers", "SNAP", "us-gov-west-1", ""),
        // A location publishing no flat-rate mode names no Region in any band.
        (
            "a location on the usage-based mode alone",
            "EqSe3-EQ",
            "us-west-2",
            "",
        ),
        // The Portland building, of that same band set: its own Region is its nearest
        // band, and South East Asia lands in the band this set puts it in.
        (
            "the location's own Region, from the Portland metro",
            "PEH51",
            "us-west-2",
            "FlatRateTier1",
        ),
        (
            "South East Asia, from the Portland metro",
            "PEH51",
            "ap-southeast-1",
            "FlatRateTier4",
        ),
        // The second Pacific Northwest metro: one band set reaches every Region from
        // both of them, so the bands this location publishes are the ones above.
        (
            "the location's own Region, from the other metro of that band set",
            "TPS19",
            "us-west-2",
            "FlatRateTier1",
        ),
        (
            "the Region next door, one band out",
            "TPS19",
            "us-west-1",
            "FlatRateTier2",
        ),
        (
            "South East Asia, which this band set bands farther out",
            "TPS19",
            "ap-southeast-1",
            "FlatRateTier4",
        ),
        (
            "the second South Asian Region, in the farthest band",
            "TPS19",
            "ap-south-2",
            "FlatRateTier5",
        ),
    ];

    for (case, code, region, expected) in rows {
        let answered = tiers_covering(&locations, code, region);
        let expected: Vec<String> = if expected.is_empty() {
            Vec::new()
        } else {
            vec![(*expected).to_string()]
        };
        assert_eq!(
            answered, expected,
            "case {case:?}: at {code} the fee covering {region} is {expected:?}, got {answered:?}"
        );
    }
}

#[tokio::test]
async fn locations_of_one_metro_publish_one_ladder_and_a_shorter_one_is_its_prefix() {
    // Over EVERY Region the catalog holds: the ladders answered there, grouped by the
    // nearest band each location publishes — one metro's ladder per group, the nearest
    // band standing in for the metro because a catalog row names its metro only inside
    // its published name. Within a group every tier two locations both publish names the
    // same Regions in the same order, so a shorter ladder is that group's nearer bands
    // unchanged; and a Region whose locations stand in two metros publishes two ladders.
    // A tier-1 band two metros disagreed on is caught by the named-row table above.
    let mut regions_with_two_ladders = 0_usize;
    let mut compared_tiers = 0_usize;

    for region in catalog_regions() {
        let dx = Emulator::in_region(&region);
        let (status, locations) = describe_locations(&dx).await;
        assert_eq!(
            status, 200,
            "case {region:?}: expected 200, got {status} with {locations:?}"
        );

        // nearest band -> the ladders published on it, as (code, tiers)
        let mut by_metro: BTreeMap<Vec<String>, LaddersOfOneMetro> = BTreeMap::new();
        for location in &locations {
            let code = location["locationCode"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let tiers: PublishedLadder = location["availableBillingModes"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter(|mode| mode["billingMode"] != json!(USAGE_BILLING_MODE))
                .map(|mode| {
                    (
                        mode["billingMode"].as_str().unwrap_or_default().to_string(),
                        strings_of(&mode["includedRegions"]),
                    )
                })
                .collect();
            let Some((_, nearest)) = tiers.first().cloned() else {
                continue;
            };
            by_metro.entry(nearest).or_default().push((code, tiers));
        }

        if by_metro.len() > 1 {
            regions_with_two_ladders += 1;
        }

        for (nearest, ladders) in &by_metro {
            let deepest = ladders
                .iter()
                .max_by_key(|(_, tiers)| tiers.len())
                .expect("a group holds at least one ladder");
            for (code, tiers) in ladders {
                let case = format!("{region} {code}");
                for (offset, (mode, included)) in tiers.iter().enumerate() {
                    let (deepest_mode, deepest_included) = &deepest.1[offset];
                    assert_eq!(
                        (mode, included),
                        (deepest_mode, deepest_included),
                        "case {case:?}: tier {} of this metro's ladder (nearest band {nearest:?}) is published unchanged, got {mode} {included:?}",
                        offset + 1
                    );
                    compared_tiers += 1;
                }
            }
        }
    }

    assert!(
        regions_with_two_ladders > 0,
        "a ladder is the location's, so the catalog must hold a Region publishing two of them, got {regions_with_two_ladders}"
    );
    assert!(
        compared_tiers > 0,
        "the catalog must publish flat-rate ladders for this rule to be observable, got {compared_tiers}"
    );
}

#[tokio::test]
async fn every_published_code_is_a_code_create_connection_takes() {
    // "These are the locations that can be selected when calling CreateConnection":
    // every code the Region publishes — the whole list, not one sampled row — is
    // accepted there and stored against that location, read back through
    // `DescribeConnections`.
    let dx = Emulator::in_region("us-west-2");
    let (status, locations) = describe_locations(&dx).await;
    assert_eq!(status, 200, "expected 200, got {status} with {locations:?}");

    let codes: Vec<String> = locations
        .iter()
        .map(|location| {
            location["locationCode"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    assert!(
        codes.len() > 1,
        "the Region publishes more than one location, got {codes:?}"
    );

    for case in &codes {
        let (status, created) = dx
            .call(
                "CreateConnection",
                json!({
                    "connectionName": format!("probe-at-{case}"),
                    "location": case,
                    "bandwidth": "1Gbps",
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the published code to be selectable, got {status} with {created}"
        );
        let connection_id = created["connectionId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            !connection_id.is_empty(),
            "case {case:?}: the created connection carries an id, got {created}"
        );

        let (status, described) = dx
            .call(
                "DescribeConnections",
                json!({"connectionId": &connection_id}),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the connection to be readable, got {status} with {described}"
        );
        let stored = described["connections"]
            .as_array()
            .and_then(|connections| connections.first().cloned())
            .unwrap_or(Value::Null);
        assert_eq!(
            stored["location"],
            json!(case),
            "case {case:?}: the connection is stored at the location it was ordered at, got {stored:?}"
        );
    }
}

#[tokio::test]
async fn a_flat_rate_mode_is_published_on_the_ports_that_mode_is_sold_on() {
    // `AvailableBillingMode$availablePortSpeeds` is "the port speeds available for the
    // billing mode" (`smithy_query(query="shape",shape="AvailableBillingMode")`) — a
    // property of the MODE, so a flat-rate mode is published on the ports flat-rate
    // transfer is sold on wherever it appears, while the usage-based mode is published
    // on the location's own speeds.
    //
    // The rows differ along what the rule generalises over, the location's own
    // port-speed set: one landing those ports and more, one landing them beside a
    // slower port, one landing LESS than them (nothing above 10G — the recorded metro
    // site, whose tiers name a port it does not land), the same shape in two other
    // Regions, a location publishing a port-pair tier too, and one publishing no
    // flat-rate mode at all.
    //
    // (case, Region, locationCode, the location's own speeds, how many flat-rate modes)
    let rows: &[(&str, &str, &str, &[&str], usize)] = &[
        (
            "a location landing the flat-rate ports and a faster one",
            "us-west-2",
            "FlexHB1",
            &["100G", "1G", "10G", "400G"],
            2,
        ),
        (
            "a location landing the flat-rate ports and a slower one",
            "us-west-2",
            "ECPO1",
            &["100G", "1G", "10G"],
            5,
        ),
        (
            "a location landing less than the flat-rate ports",
            "us-west-2",
            "TPS19",
            &["1G", "10G"],
            5,
        ),
        (
            "the same shape in another Region",
            "ap-southeast-1",
            "EqSG2",
            &["1G", "10G"],
            1,
        ),
        (
            "and in a third Region",
            "us-east-1",
            "CSDC1",
            &["1G", "10G"],
            1,
        ),
        (
            "a location publishing a port-pair tier beside per-port tiers",
            "eu-west-2",
            "EqLD5-EQ",
            &["100G", "1G", "10G", "400G"],
            3,
        ),
        (
            "a location publishing no flat-rate mode",
            "us-west-2",
            "EqSe3-EQ",
            &["100G", "1G", "10G"],
            0,
        ),
    ];

    for (case, region, code, own_speeds, flat_rate_count) in rows {
        let dx = Emulator::in_region(region);
        let (status, locations) = describe_locations(&dx).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} with {locations:?}"
        );

        let answered = location_of(&locations, code);
        assert_eq!(
            answered["availablePortSpeeds"],
            json!(own_speeds),
            "case {case:?}: expected the location's own speeds {own_speeds:?}, got {:?}",
            answered["availablePortSpeeds"]
        );

        let modes = billing_modes_of(&locations, code);
        // The usage-based mode, and only it, is published on the location's own speeds.
        assert_eq!(
            modes.first().cloned().unwrap_or(Value::Null),
            json!({
                "billingMode": USAGE_BILLING_MODE,
                "availablePortSpeeds": own_speeds,
            }),
            "case {case:?}: expected the usage-based mode first on {own_speeds:?}, got {:?}",
            modes.first()
        );

        let flat_rate: Vec<Value> = modes.iter().skip(1).cloned().collect();
        assert_eq!(
            flat_rate.len(),
            *flat_rate_count,
            "case {case:?}: expected {flat_rate_count} flat-rate modes, got {flat_rate:?}"
        );
        for mode in &flat_rate {
            let tier = mode["billingMode"].as_str().unwrap_or_default();
            assert_eq!(
                mode["availablePortSpeeds"],
                json!(FLAT_RATE_PORT_SPEEDS),
                "case {case:?}: expected {tier} on {FLAT_RATE_PORT_SPEEDS:?}, got {:?}",
                mode["availablePortSpeeds"]
            );
        }
    }
}

/// One row of the published-identity table: the position the catalog publishes the
/// location at, its code, its name, its own port speeds and its MACsec speeds.
type IdentityRow<'a> = (usize, &'a str, &'a str, &'a [&'a str], &'a [&'a str]);

#[tokio::test]
async fn each_published_location_is_answered_at_its_own_position_under_its_own_identity() {
    // Source: the recorded `DescribeLocations` response for `us-west-2`, whose first six
    // elements this emulator holds the published identity of. The rows span the two
    // shapes a published location takes — a demarcation in a shared building (a code
    // suffixed with the colocation partner's, a name carrying the building AND that
    // partner's site) and a whole building (an unsuffixed code, the building alone, no
    // partner anywhere in either) — and the port-speed sets those rows land, with and
    // without 400G and with and without a 100G port.
    let rows: &[IdentityRow<'_>] = &[
        (
            0,
            "EqSe2-EQ",
            "Westin Building Exchange, Seattle, WA | Equinix, SE2, Seattle, WA",
            &["100G", "1G", "10G"],
            &["100G", "10G"],
        ),
        (
            1,
            "EqSe2-WBE",
            "Westin Building Exchange, Seattle, WA | Westin Building Exchange - SEA10 - Main FMMR, Seattle, WA",
            &["100G", "1G", "10G", "400G"],
            &["100G", "10G", "400G"],
        ),
        (
            2,
            "SNAP",
            "Switch SUPERNAP 8, Las Vegas, NV",
            &["100G", "1G", "10G"],
            &["100G", "10G"],
        ),
        (
            3,
            "ECPO1",
            "EdgeConnex, Hillsboro, OR",
            &["100G", "1G", "10G"],
            &["100G", "10G"],
        ),
        (
            4,
            "TPS19",
            "TierPoint, Seattle, WA",
            &["1G", "10G"],
            &["10G"],
        ),
        (
            5,
            "PEH51",
            "Pittock Block, Portland, OR",
            &["100G", "1G", "10G"],
            &["100G", "10G"],
        ),
    ];

    let dx = Emulator::in_region("us-west-2");
    let (status, locations) = describe_locations(&dx).await;
    assert_eq!(status, 200, "expected 200, got {status} with {locations:?}");
    let published: Vec<&str> = locations
        .iter()
        .map(|location| location["locationCode"].as_str().unwrap_or_default())
        .collect();

    for (position, code, name, port_speeds, mac_sec_speeds) in rows {
        let case = format!("{code} at index {position}");
        let answered = locations.get(*position).cloned().unwrap_or(Value::Null);
        assert_eq!(
            answered["locationCode"],
            json!(code),
            "case {case:?}: expected this location at this position, got {published:?}"
        );
        assert_eq!(
            answered["locationName"],
            json!(name),
            "case {case:?}: expected the published name {name:?}, got {:?}",
            answered["locationName"]
        );
        assert_eq!(
            answered["availablePortSpeeds"],
            json!(port_speeds),
            "case {case:?}: expected the location's own speeds {port_speeds:?}, got {:?}",
            answered["availablePortSpeeds"]
        );
        assert_eq!(
            answered["availableMacSecPortSpeeds"],
            json!(mac_sec_speeds),
            "case {case:?}: expected the MACsec speeds {mac_sec_speeds:?}, got {:?}",
            answered["availableMacSecPortSpeeds"]
        );
        // One row per published identity: a building answered for the WHOLE building is
        // not answered a second time under another code carrying the same name.
        let under_this_name = locations
            .iter()
            .filter(|location| location["locationName"] == json!(name))
            .count();
        assert_eq!(
            under_this_name, 1,
            "case {case:?}: the Region publishes this name once, got {published:?}"
        );
    }
}

/// One row of the roster table: the location and the delivery partners it publishes,
/// in published order.
type RosterRow<'a> = (&'a str, &'a [&'a str]);

#[tokio::test]
async fn each_published_location_answers_its_own_roster_in_the_catalogs_order() {
    // Source: the recorded `DescribeLocations` response for `us-west-2`. The rows span
    // the roster sizes the recording fixes — a single building's nine names, a metro
    // site's six and a whole building's seven, beside the carrier hotel's thirty
    // asserted above — and, read together, they are what fixes the catalog's ONE order:
    // the Hillsboro row opens on the delivery partner the Portland row publishes ahead
    // of `Verizon`, while the carrier hotel publishes `Verizon` and not that partner.
    let rows: &[RosterRow<'_>] = &[
        (
            "SNAP",
            &[
                "Verizon",
                "Megaport",
                "Zayo Group",
                "CenturyLink",
                "AT&T",
                "Crown Castle",
                "IX Reach",
                "Cox Business",
                "XO Communications",
            ],
        ),
        (
            "ECPO1",
            &[
                "Datapath.io GmbH",
                "Megaport",
                "Zayo Group",
                "CenturyLink",
                "EdgeConneX",
                "Comcast",
                "Cox Business",
                "XO Communications",
                "Arelion",
            ],
        ),
        (
            "TPS19",
            &[
                "Verizon",
                "Zayo Group",
                "TierPoint",
                "AT&T",
                "XO Communications",
                "Arelion",
            ],
        ),
        (
            "PEH51",
            &[
                "Datapath.io GmbH",
                "Verizon",
                "Allstream",
                "Zayo Group",
                "AT&T",
                "XO Communications",
                "Arelion",
            ],
        ),
    ];

    let dx = Emulator::in_region("us-west-2");
    let (status, locations) = describe_locations(&dx).await;
    assert_eq!(status, 200, "expected 200, got {status} with {locations:?}");

    for (case, roster) in rows {
        let answered = location_of(&locations, case);
        assert_eq!(
            answered["availableProviders"],
            json!(roster),
            "case {case:?}: expected the location's own partners {roster:?}, got {:?}",
            answered["availableProviders"]
        );
    }
}

#[tokio::test]
async fn no_two_locations_publish_two_partners_in_opposite_orders() {
    // Over EVERY location of EVERY Region the catalog holds: `availableProviders` comes
    // back in the catalog's ONE published order, so of any two partners that two
    // locations both publish, both publish them the same way round, and a partner is
    // published once per location. A per-row ordering would show up here as one pair
    // answered both ways.
    let regions = catalog_regions();
    assert!(
        regions.len() > 1,
        "the catalog must span more than one Region for this rule to be observable, got {regions:?}"
    );

    // (the earlier partner, the later one) -> the location that published them that way
    let mut order: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut compared_pairs = 0_usize;

    for region in &regions {
        let dx = Emulator::in_region(region);
        let (status, locations) = describe_locations(&dx).await;
        assert_eq!(
            status, 200,
            "case {region:?}: expected 200, got {status} with {locations:?}"
        );

        for location in &locations {
            let code = location["locationCode"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let providers = strings_of(&location["availableProviders"]);
            assert!(
                !providers.is_empty(),
                "case {code:?}: a location publishes the partners that deliver there, got {location:?}"
            );
            for (offset, earlier) in providers.iter().enumerate() {
                for later in providers.iter().skip(offset + 1) {
                    assert_ne!(
                        earlier, later,
                        "case {code:?}: a partner delivers at a place or does not, so it is published once, got {providers:?}"
                    );
                    let contradiction = order.get(&(later.clone(), earlier.clone()));
                    assert!(
                        contradiction.is_none(),
                        "case {code:?}: it publishes {earlier:?} before {later:?} while {contradiction:?} publishes them the other way round, got {providers:?}"
                    );
                    order.insert((earlier.clone(), later.clone()), code.clone());
                    compared_pairs += 1;
                }
            }
        }
    }

    assert!(
        compared_pairs > 0,
        "the catalog must publish partner rosters for this rule to be observable, got {compared_pairs}"
    );
    // Non-vacuous on the pairs the recorded rows fix: one partner the carrier hotel does
    // not reach is published ahead of two names other rows of the catalog publish too.
    for case in [
        ("Datapath.io GmbH", "Verizon"),
        ("Datapath.io GmbH", "Megaport"),
    ] {
        let (earlier, later) = case;
        assert!(
            order.contains_key(&(earlier.to_string(), later.to_string())),
            "case {case:?}: a location of the catalog publishes this pair in this order, got {:?}",
            order.keys().collect::<Vec<_>>()
        );
    }
}
