// SPDX-License-Identifier: CC0-1.0

//! The two things the refreshed model added to `GetNetworkRoutes`: the
//! `CoreNetworkNetworkFunctionGroup` identifier its answer reports for a route table
//! addressed by a network function group, and the `MaxResults`/`NextToken` paging of the
//! routes that table holds.
//!
//! The rule under test: an answer identifies the table it reports through the member that
//! names what the table belongs to — `CoreNetworkSegmentEdge` for a segment's table and
//! `CoreNetworkNetworkFunctionGroup` for a group's, never both, and neither for a route table
//! of a peered transit gateway — and the routes it holds are one PAGE of that table, walked by
//! the tokens the listing mints and by nothing else.
//!
//! The fixture is the one the parent suite builds (`super::subject`), so these rows are read
//! off the same stored policy, attachments and peerings as every other row of it.

use serde_json::{json, Value};

use super::{
    get_routes, group_edge, poll_until, prefixes_of, read, segment_edge, subject, west_shared,
    CENTRAL, INSPECTION, SHARED, WEST,
};
use crate::global_network_lifecycle::{error_code, Emulator};

/// One row of the identifier table: a route table the request addresses, and the two
/// identifying members the answer must report for it (`Value::Null` for a member that must be
/// absent).
struct IdentifierCase {
    /// Names the case in every assertion message.
    name: &'static str,
    identifier: Value,
    segment_edge: Value,
    network_function_group: Value,
}

/// The table: one row per way a route table can be addressed, so every form the rule
/// generalises over is covered — a segment at an edge it is present at and one it is not, a
/// network function group at both, and a route table of a peered transit gateway.
fn identifier_cases(subject: &super::Subject) -> Vec<IdentifierCase> {
    let core_network = subject.core_network.as_str();
    vec![
        IdentifierCase {
            name: "a segment at the western edge",
            identifier: segment_edge(core_network, SHARED, WEST),
            segment_edge: json!({
                "CoreNetworkId": core_network,
                "SegmentName": SHARED,
                "EdgeLocation": WEST,
            }),
            network_function_group: Value::Null,
        },
        IdentifierCase {
            name: "a segment at an edge it is not present at",
            identifier: segment_edge(core_network, super::PROD, CENTRAL),
            segment_edge: json!({
                "CoreNetworkId": core_network,
                "SegmentName": super::PROD,
                "EdgeLocation": CENTRAL,
            }),
            network_function_group: Value::Null,
        },
        IdentifierCase {
            name: "a network function group at the edge it holds an attachment at",
            identifier: group_edge(core_network, INSPECTION, WEST),
            segment_edge: Value::Null,
            network_function_group: json!({
                "CoreNetworkId": core_network,
                "NetworkFunctionGroupName": INSPECTION,
                "EdgeLocation": WEST,
            }),
        },
        IdentifierCase {
            name: "the same group at the edge it holds none at",
            identifier: group_edge(core_network, INSPECTION, CENTRAL),
            segment_edge: Value::Null,
            network_function_group: json!({
                "CoreNetworkId": core_network,
                "NetworkFunctionGroupName": INSPECTION,
                "EdgeLocation": CENTRAL,
            }),
        },
        IdentifierCase {
            name: "the route table of the peered transit gateway",
            identifier: json!({
                "TransitGatewayRouteTableArn": subject.transit_gateway_route_table_arn,
            }),
            // A route table of a transit gateway belongs to neither a segment nor a group of
            // the core network, so neither identifier names it.
            segment_edge: Value::Null,
            network_function_group: Value::Null,
        },
    ]
}

#[tokio::test]
async fn an_answer_identifies_its_route_table_by_the_member_that_names_what_it_belongs_to() {
    let emulator = Emulator::new();
    let subject = subject(&emulator).await;

    for case in identifier_cases(&subject) {
        let IdentifierCase {
            name,
            identifier,
            segment_edge,
            network_function_group,
        } = case;
        let body = read(
            &emulator,
            name,
            &subject.global_network,
            &identifier,
            &json!({}),
        )
        .await;
        assert_eq!(
            body["CoreNetworkSegmentEdge"], segment_edge,
            "case {name:?}: the segment-edge identifier must be reported only for a segment's table, got {body}"
        );
        assert_eq!(
            body["CoreNetworkNetworkFunctionGroup"], network_function_group,
            "case {name:?}: the group identifier must be reported only for a group's table, got {body}"
        );
    }
}

#[tokio::test]
async fn the_routes_of_a_table_are_walked_one_page_at_a_time_by_the_tokens_the_listing_mints() {
    let emulator = Emulator::new();
    let subject = subject(&emulator).await;
    let table = segment_edge(&subject.core_network, SHARED, WEST);

    // Every prefix the table holds, read in one page: the order the whole walk below must
    // reproduce.
    let whole = read(
        &emulator,
        "the whole table",
        &subject.global_network,
        &table,
        &json!({}),
    )
    .await;
    let every_prefix = prefixes_of("the whole table", &whole);
    assert_eq!(
        every_prefix.len(),
        west_shared(&subject).len(),
        "the table holds every route the stored policy and attachments decide, got {whole}"
    );
    assert!(
        whole["NextToken"].is_null(),
        "a single page carries no token, got {whole}"
    );

    // One route per page, and two per page: following the tokens walks the table exactly once
    // whatever the page size, and the last page carries no token.
    for size in [1, 2] {
        let case = format!("pages of {size}");
        let mut walked: Vec<String> = Vec::new();
        let mut matches = json!({ "MaxResults": size });
        let mut pages = 0;
        loop {
            let page = read(&emulator, &case, &subject.global_network, &table, &matches).await;
            let prefixes = prefixes_of(&case, &page);
            assert!(
                prefixes.len() <= size,
                "case {case:?}: a page must hold at most the size asked for, got {page}"
            );
            walked.extend(prefixes);
            pages += 1;
            match page["NextToken"].as_str() {
                Some(token) => {
                    matches = json!({ "MaxResults": size, "NextToken": token });
                }
                None => break,
            }
        }
        assert_eq!(
            walked, every_prefix,
            "case {case:?}: following the tokens must walk the table exactly once, in its own order"
        );
        assert_eq!(
            pages,
            every_prefix.len().div_ceil(size),
            "case {case:?}: the walk must take one page per {size} route(s)"
        );
    }

    // An EMPTY token names no position, so it is the first page — the reading this service
    // gives every optional member whose modelled length admits the empty string.
    let first = read(
        &emulator,
        "an empty token",
        &subject.global_network,
        &table,
        &json!({ "MaxResults": 1, "NextToken": "" }),
    )
    .await;
    assert_eq!(
        prefixes_of("an empty token", &first),
        every_prefix[..1].to_vec(),
        "an empty token must answer the first page, got {first}"
    );

    // A token this listing did not mint names no position in it, so it is refused on the
    // member rather than answered with a page — whether nothing minted it, another listing
    // did, or it is a re-cased copy of one this listing minted.
    let minted = read(
        &emulator,
        "the first page",
        &subject.global_network,
        &table,
        &json!({ "MaxResults": 1 }),
    )
    .await["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("the first page of a paged walk must carry a token"))
        .to_string();
    let other_listing = {
        let (status, body) = emulator.get("/attachments?maxResults=1").await;
        assert_eq!(
            status, 200,
            "ListAttachments expected 200, got {status} with {body}"
        );
        body["NextToken"].as_str().map(str::to_string)
    };
    let mut forged: Vec<String> = vec!["not-a-token".to_string(), minted.to_uppercase()];
    forged.extend(other_listing);
    for token in forged {
        let (status, refused) = get_routes(
            &emulator,
            &subject.global_network,
            &table,
            &json!({ "NextToken": token }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {token:?}: an unminted token: expected 400, got {status} with {refused}"
        );
        assert_eq!(
            (
                error_code(&refused),
                refused["Fields"][0]["Name"].as_str()
            ),
            ("ValidationException", Some("NextToken")),
            "case {token:?}: the refusal must name the token member, got {refused}"
        );
    }

    // The walk is a READ: the table answers the same page to the next caller.
    poll_until("the table is unchanged by the walk", || async {
        let again = read(
            &emulator,
            "the whole table again",
            &subject.global_network,
            &table,
            &json!({}),
        )
        .await;
        prefixes_of("the whole table again", &again) == every_prefix
    })
    .await;
}
