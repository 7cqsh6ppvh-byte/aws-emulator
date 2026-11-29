// SPDX-License-Identifier: CC0-1.0

//! The four CIDR matches the refreshed model added to `ListCoreNetworkRoutingInformation`:
//! `ExactPrefixMatches`, `LongestPrefixMatches`, `SubnetOfMatches` and `SupernetOfMatches`.
//!
//! The rule under test: a CIDR match NARROWS the listing to the routes whose own prefix it
//! selects — the exact block itself, the most specific route matching an address, a prefix
//! that is a subnet of one given, or one that encompasses it — the matches combine, one match
//! selects a route where any of its values does, and a value that names no CIDR block at all
//! is refused on the member that carried it rather than silently dropped. It is the same
//! reading `GetNetworkRoutes` gives its own CIDR matches
//! (`crate::state::CidrMatches`), which is why the rows below span the same forms: an IPv4 and
//! an IPv6 block, an address, each match alone and two combined.
//!
//! The fixture is the one the parent suite builds (`super::subject`), so these rows are read
//! off the same stored policy, attachments and peerings as every other row of it.

use serde_json::{json, Value};

use service_com_amazonaws_networkmanager_networkmanager::state::{
    FIELD_EXACT_PREFIX_MATCHES, FIELD_LONGEST_PREFIX_MATCHES, FIELD_SUBNET_OF_MATCHES,
    FIELD_SUPERNET_OF_MATCHES, MAX_FILTER_IDS,
};

use super::{entries, list, page, subject, SHARED, WEST, WEST_INSIDE_CIDR_BLOCKS};
use crate::global_network_lifecycle::{error_code, Emulator};

/// The prefixes one page reports, in the order returned.
fn prefixes(case: &str, body: &Value) -> Vec<String> {
    entries(case, body)
        .iter()
        .map(|entry| {
            entry["Prefix"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: an entry carries no prefix: {entry}"))
                .to_string()
        })
        .collect()
}

/// One row of the match table: the CIDR matches one request carries, and the prefixes the
/// listing must then report.
struct MatchCase {
    /// Names the case in every assertion message.
    name: &'static str,
    /// The members the request carries beside the segment and the edge.
    matches: Value,
    /// The prefixes the listing must report, in order.
    expected: Vec<&'static str>,
}

/// The table, over the routes [`SHARED`] holds at [`WEST`] — `10.0.0.0/16`, `10.1.0.0/16`,
/// `10.2.0.0/16` (blackholed), and the two inside CIDR blocks the peering carries, one IPv4
/// and one IPv6.
fn match_cases() -> Vec<MatchCase> {
    let v4_block = WEST_INSIDE_CIDR_BLOCKS[0];
    let v6_block = WEST_INSIDE_CIDR_BLOCKS[1];
    vec![
        MatchCase {
            name: "no match at all",
            matches: json!({}),
            expected: vec![
                "10.0.0.0/16",
                "10.1.0.0/16",
                "10.2.0.0/16",
                v4_block,
                v6_block,
            ],
        },
        MatchCase {
            name: "an exact prefix",
            matches: json!({ "ExactPrefixMatches": ["10.1.0.0/16"] }),
            expected: vec!["10.1.0.0/16"],
        },
        MatchCase {
            name: "two exact prefixes are joined by either matching",
            matches: json!({ "ExactPrefixMatches": ["10.1.0.0/16", "10.2.0.0/16"] }),
            expected: vec!["10.1.0.0/16", "10.2.0.0/16"],
        },
        MatchCase {
            name: "an exact prefix no route holds",
            matches: json!({ "ExactPrefixMatches": ["192.0.2.0/24"] }),
            expected: Vec::new(),
        },
        MatchCase {
            name: "an exact IPv6 prefix",
            matches: json!({ "ExactPrefixMatches": [v6_block] }),
            expected: vec![v6_block],
        },
        MatchCase {
            name: "an exact prefix spelled with host bits",
            matches: json!({ "ExactPrefixMatches": ["10.1.2.3/16"] }),
            expected: vec!["10.1.0.0/16"],
        },
        MatchCase {
            name: "the longest prefix matching one address",
            matches: json!({ "LongestPrefixMatches": ["10.1.2.3"] }),
            expected: vec!["10.1.0.0/16"],
        },
        MatchCase {
            name: "the longest prefix matching two addresses",
            matches: json!({ "LongestPrefixMatches": ["10.1.2.3", "10.2.0.9"] }),
            expected: vec!["10.1.0.0/16", "10.2.0.0/16"],
        },
        MatchCase {
            name: "the longest prefix matching an address no route reaches",
            matches: json!({ "LongestPrefixMatches": ["203.0.113.4"] }),
            expected: Vec::new(),
        },
        MatchCase {
            name: "the routes whose prefix is a subnet of a wider block",
            matches: json!({ "SubnetOfMatches": ["10.0.0.0/8"] }),
            expected: vec!["10.0.0.0/16", "10.1.0.0/16", "10.2.0.0/16"],
        },
        MatchCase {
            name: "the routes whose prefix is a subnet of a narrower block",
            matches: json!({ "SubnetOfMatches": ["10.1.0.0/16"] }),
            expected: vec!["10.1.0.0/16"],
        },
        MatchCase {
            name: "the routes whose prefix encompasses a narrower block",
            matches: json!({ "SupernetOfMatches": ["10.1.2.0/24"] }),
            expected: vec!["10.1.0.0/16"],
        },
        MatchCase {
            name: "the routes whose prefix encompasses an IPv6 block",
            matches: json!({ "SupernetOfMatches": ["fd00::/126"] }),
            expected: vec![v6_block],
        },
        MatchCase {
            name: "two matches narrow the listing together",
            matches: json!({
                "SubnetOfMatches": ["10.0.0.0/8"],
                "SupernetOfMatches": ["10.1.2.0/24"],
            }),
            expected: vec!["10.1.0.0/16"],
        },
        MatchCase {
            name: "two matches that select no route together",
            matches: json!({
                "ExactPrefixMatches": ["10.0.0.0/16"],
                "SupernetOfMatches": ["10.1.2.0/24"],
            }),
            expected: Vec::new(),
        },
        MatchCase {
            name: "a CIDR match beside a next-hop filter",
            matches: json!({
                "SubnetOfMatches": ["10.0.0.0/8"],
                "NextHopFilters": { "ip-address": [super::WEST_PEER_ADDRESS] },
            }),
            // The three ten-dot routes are reached through the attachment, not over the
            // peering, so the next-hop filter leaves none of them.
            expected: Vec::new(),
        },
    ]
}

#[tokio::test]
async fn every_cidr_match_narrows_the_listing_to_the_routes_whose_prefix_it_selects() {
    let emulator = Emulator::new();
    let subject = subject(&emulator).await;

    for case in match_cases() {
        let MatchCase {
            name,
            matches,
            expected,
        } = case;
        let body = page(
            &emulator,
            name,
            &subject.core_network,
            SHARED,
            WEST,
            &matches,
            "",
        )
        .await;
        assert_eq!(
            prefixes(name, &body),
            expected,
            "case {name:?}: the matches must select the routes whose prefix they name, got {body}"
        );
    }
}

#[tokio::test]
async fn a_cidr_match_value_that_names_no_block_is_refused_on_the_member_that_carried_it() {
    let emulator = Emulator::new();
    let subject = subject(&emulator).await;

    // Every member that carries a CIDR match, against every form of value that names no
    // block: a word, an empty string, a prefix length no block has, and a half-written one.
    for (member, field) in [
        ("ExactPrefixMatches", FIELD_EXACT_PREFIX_MATCHES),
        ("LongestPrefixMatches", FIELD_LONGEST_PREFIX_MATCHES),
        ("SubnetOfMatches", FIELD_SUBNET_OF_MATCHES),
        ("SupernetOfMatches", FIELD_SUPERNET_OF_MATCHES),
    ] {
        for value in ["not-a-block", "", "10.0.0.0/33", "10.0.0.0/", "10.0.0./16"] {
            let case = format!("{member} carrying {value:?}");
            let (status, refused) = list(
                &emulator,
                &subject.core_network,
                SHARED,
                WEST,
                &json!({ member: [value] }),
                "",
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400, got {status} with {refused}"
            );
            assert_eq!(
                (
                    error_code(&refused),
                    refused["Fields"][0]["Name"].as_str()
                ),
                ("ValidationException", Some(field)),
                "case {case:?}: the refusal must name the member that carried the value, got {refused}"
            );
        }

        // One value past the bound every value-match filter of this service carries is
        // refused on the member too, before any route is selected.
        let values: Vec<String> = (0..=MAX_FILTER_IDS)
            .map(|index| format!("10.{index}.0.0/16"))
            .collect();
        let case = format!("{member} carrying one value too many");
        let (status, refused) = list(
            &emulator,
            &subject.core_network,
            SHARED,
            WEST,
            &json!({ member: values }),
            "",
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {refused}"
        );
        assert_eq!(
            (
                error_code(&refused),
                refused["Fields"][0]["Name"].as_str()
            ),
            ("ValidationException", Some(field)),
            "case {case:?}: the refusal must name the member that carried the values, got {refused}"
        );
    }
}
