// SPDX-License-Identifier: CC0-1.0

//! The instants a `ListApiDestinations` page states when the listing is narrowed by something
//! other than a name prefix, end to end (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.ListApiDestinations`) through the real `MultiServiceRouter`.
//!
//! The RULE asserted here is the one `api_destination_listing_instant_wire_form` asserts over
//! the prefix-narrowed listing, and this suite carries it to the REST of the selections this
//! operation admits: `ApiDestination$CreationTime` and `ApiDestination$LastModifiedTime` are
//! written as epoch-seconds numbers whose fractional part states no more than a millisecond,
//! and the number written is a projection of the instant the stored record holds — the one
//! the minting call wrote — whichever member selected the record and whatever page it was
//! reported on. The harness is that suite's, so the number is read out of the response BYTES
//! and nothing re-renders it first.
//!
//! The rows span the selections rather than the one recorded case: the destinations invoking
//! through one connection (`ConnectionArn`), the same selection walked one entry to a page,
//! both narrowing members together, a connection holding a single destination, and the
//! account's whole set narrowed by nothing — over two connections and a destination whose
//! name sits outside the shared prefix, so the rows do not all select the same set.

use serde_json::{json, Value};

use crate::api_destination_listing_instant_wire_form::{
    name_of, walked_listing, INSTANT_MEMBERS,
};
use crate::api_destination_update::{emulator, given_connection, given_destination};

/// The prefix the destinations invoking through the first connection share, so one
/// `NamePrefix` selects exactly them.
const PREFIX: &str = "narrowed-instant";

/// One listing narrowed by one selection: what narrows it, the page size the walk asks for,
/// and the destinations the whole walk must report, in the name order a listing reports.
struct NarrowedListing {
    case: &'static str,
    filter: Value,
    limit: Option<usize>,
    expected: Vec<String>,
}

/// Every element of every page of a narrowed listing writes both of its instants to the
/// millisecond, and writes the number the call that minted the record wrote.
#[tokio::test]
async fn a_listing_narrowed_by_any_member_writes_its_instants_to_the_millisecond() {
    let router = emulator();
    let connection = given_connection(&router, "narrowed-instant-connection", false).await;
    let elsewhere = given_connection(&router, "narrowed-instant-connection-b", false).await;

    // Three destinations invoking through one connection, and one through another whose name
    // sits outside the shared prefix, so each row's selection reports a different set.
    let mut minted: Vec<(String, Value)> = Vec::new();
    for suffix in ["a", "b", "c"] {
        let name = format!("{PREFIX}-{suffix}");
        let created = given_destination(&router, &name, &connection).await;
        minted.push((name, created));
    }
    let on_connection: Vec<String> = minted.iter().map(|(name, _)| name.clone()).collect();
    let apart = "other-instant-destination".to_string();
    let created_apart = given_destination(&router, &apart, &elsewhere).await;
    minted.push((apart.clone(), created_apart));
    let every_destination: Vec<String> = minted.iter().map(|(name, _)| name.clone()).collect();

    let rows = [
        NarrowedListing {
            case: "every destination invoking through one connection",
            filter: json!({ "ConnectionArn": &connection }),
            limit: None,
            expected: on_connection.clone(),
        },
        NarrowedListing {
            case: "one connection's destinations, one entry a page",
            filter: json!({ "ConnectionArn": &connection }),
            limit: Some(1),
            expected: on_connection.clone(),
        },
        NarrowedListing {
            case: "the connection and the shared prefix together",
            filter: json!({ "ConnectionArn": &connection, "NamePrefix": PREFIX }),
            limit: Some(2),
            expected: on_connection.clone(),
        },
        NarrowedListing {
            case: "the other connection's single destination",
            filter: json!({ "ConnectionArn": &elsewhere }),
            limit: None,
            expected: vec![apart.clone()],
        },
        NarrowedListing {
            case: "the account's destinations, narrowed by nothing",
            filter: json!({}),
            limit: Some(1),
            expected: every_destination.clone(),
        },
    ];

    for row in &rows {
        let case = row.case;
        let entries = walked_listing(&router, case, &row.filter, row.limit).await;
        let listed: Vec<String> = entries.iter().map(|entry| name_of(case, entry)).collect();
        assert_eq!(
            listed, row.expected,
            "case {case:?}: expected {:?} in name order, got {listed:?}",
            row.expected
        );
        for entry in &entries {
            let name = name_of(case, entry);
            let (_, created) = minted
                .iter()
                .find(|(minted_name, _)| *minted_name == name)
                .unwrap_or_else(|| panic!("case {case:?}: {name} was never created"));
            for member in INSTANT_MEMBERS {
                assert_eq!(
                    entry[member], created[member],
                    "case {case:?}: expected {name}'s {member} to be the instant the create \
                     answered ({}), got {entry}",
                    created[member]
                );
            }
        }
    }
}
