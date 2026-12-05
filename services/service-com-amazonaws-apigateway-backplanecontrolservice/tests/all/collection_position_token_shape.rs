// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SHAPE of the `position` continuation token a paginated
//! collection of this control plane hands back.
//!
//! The rule:
//!
//! > The `position` a paginated listing of this control plane reports is a short opaque word
//! > of the width and the lowercase-alphanumeric alphabet this service writes an identifier
//! > in, whatever the collection and whatever names its elements — not the width of the
//! > digest behind it — and the only values a listing resumes at are the tokens that same
//! > listing minted, so a word of that shape which the service did not mint is refused.
//!
//! `position` is a public, client-visible cursor: an SDK paginator, a CLI
//! `--starting-token` and a stored cursor carry it, and a client that persists,
//! length-bounds or format-checks it behaves differently against a token of another shape.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees. [`Gateway`], `create_api`, `page_items` and `string_member` are this crate's one
//! wire-test harness, reused from `rest_api_lifecycle`.
//!
//! The rows span what the rule generalises over: four collections of three kinds of element
//! identifier — an account record's ten-character id (`GetApiKeys`, the recorded case, and
//! `GetRestApis`, `GetUsagePlans`) and a sub-resource's six-character id (`GetResources`) —
//! each walked one element at a time, so every cursor the collection ever hands out is
//! checked rather than the first one.

use serde_json::{json, Value};
use service_com_amazonaws_apigateway_backplanecontrolservice::state::identifier::ACCOUNT_RECORD_ID_LEN;

use crate::rest_api_lifecycle::{create_api, page_items, string_member, Answer, Gateway};

/// The collections this suite walks, named by the operation that lists each.
const COLLECTIONS: &[&str] = &[
    "GetApiKeys",
    "GetRestApis",
    "GetUsagePlans",
    "GetResources",
];

/// How many elements each collection is stood up with: enough that a walk of one at a time
/// hands out several cursors rather than only the first.
const COUNT: usize = 4;

/// One collection stood up with [`COUNT`] elements: the listing's URI and the identifier of
/// each element, in the order the collection reports them.
struct Listing {
    uri: String,
    element_ids: Vec<String>,
}

/// A create request, asserting the modelled 201 and answering the created record.
async fn created(gateway: &Gateway, uri: &str, request: Value, case: &str) -> Value {
    let answer = gateway.call("POST", uri, Some(request)).await;
    assert_eq!(
        answer.status, 201,
        "case {case}: expected 201, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body
}

/// Create [`COUNT`] elements of `collection` on a fresh emulator and answer the listing they
/// are read back through.
async fn stand_up(gateway: &Gateway, collection: &str) -> Listing {
    match collection {
        "GetApiKeys" => {
            let mut element_ids = Vec::new();
            for index in 0..COUNT {
                let case = format!("CreateApiKey(#{index})");
                let body = created(
                    gateway,
                    "/apikeys",
                    json!({ "name": format!("position-key-{index}") }),
                    &case,
                )
                .await;
                element_ids.push(string_member(&body, "id", &case));
            }
            Listing {
                uri: "/apikeys".to_string(),
                element_ids,
            }
        }
        "GetRestApis" => {
            let mut element_ids = Vec::new();
            for index in 0..COUNT {
                let (api, _root) = create_api(gateway, &format!("position-api-{index}")).await;
                element_ids.push(api);
            }
            Listing {
                uri: "/restapis".to_string(),
                element_ids,
            }
        }
        "GetUsagePlans" => {
            let mut element_ids = Vec::new();
            for index in 0..COUNT {
                let case = format!("CreateUsagePlan(#{index})");
                let body = created(
                    gateway,
                    "/usageplans",
                    json!({ "name": format!("position-plan-{index}") }),
                    &case,
                )
                .await;
                element_ids.push(string_member(&body, "id", &case));
            }
            Listing {
                uri: "/usageplans".to_string(),
                element_ids,
            }
        }
        "GetResources" => {
            let (api, root) = create_api(gateway, "position-resources").await;
            // The collection reports the tree deepest first, so the children lead in
            // creation order and the root resource — which they all hang off — is its last
            // element (`crate::resource_collection_order`).
            let mut element_ids = Vec::new();
            for index in 1..COUNT {
                let case = format!("CreateResource(#{index})");
                let body = created(
                    gateway,
                    &format!("/restapis/{api}/resources/{root}"),
                    json!({ "pathPart": format!("part{index}") }),
                    &case,
                )
                .await;
                element_ids.push(string_member(&body, "id", &case));
            }
            element_ids.push(root.clone());
            Listing {
                uri: format!("/restapis/{api}/resources"),
                element_ids,
            }
        }
        other => panic!("case {other}: this suite drives no such collection"),
    }
}

/// One page of `listing`, asserting the 200 every page of a resolvable cursor answers.
async fn page(gateway: &Gateway, listing: &Listing, query: &str, case: &str) -> Answer {
    let answer = gateway
        .call("GET", &format!("{}?{query}", listing.uri), None)
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    answer
}

/// Every `position` a one-at-a-time walk of `listing` hands out, in the order it hands them
/// out — which is every cursor the collection can ever report.
async fn cursors_of(gateway: &Gateway, listing: &Listing, case: &str) -> Vec<String> {
    let mut cursors = Vec::new();
    let mut walked = 0usize;
    let mut cursor: Option<String> = None;
    for _round in 0..=COUNT {
        let query = match &cursor {
            None => "limit=1".to_string(),
            Some(position) => format!("limit=1&position={position}"),
        };
        let answer = page(gateway, listing, &query, case).await;
        walked += page_items(&answer.body, case).len();
        match answer.body["position"].as_str().map(str::to_owned) {
            None => break,
            Some(next) => {
                cursors.push(next.clone());
                cursor = Some(next);
            }
        }
    }
    assert_eq!(
        walked,
        listing.element_ids.len(),
        "case {case}: the walk must report every element exactly once, got {walked} of {}",
        listing.element_ids.len()
    );
    assert_eq!(
        cursors.len(),
        listing.element_ids.len() - 1,
        "case {case}: a walk of one at a time hands out a cursor for every element but the \
         first, got {cursors:?}"
    );
    cursors
}

#[tokio::test]
async fn a_reported_position_is_a_short_opaque_identifier_shaped_word() {
    for collection in COLLECTIONS {
        let gateway = Gateway::new();
        let listing = stand_up(&gateway, collection).await;
        let case = format!("{collection}(a walk of one at a time)");
        for (index, cursor) in cursors_of(&gateway, &listing, &case).await.iter().enumerate() {
            // The width and the alphabet an identifier of a record of this control plane is
            // written at: a short lowercase-alphanumeric word a client carries back in a
            // query string, not a digest's worth of characters.
            assert_eq!(
                cursor.chars().count(),
                ACCOUNT_RECORD_ID_LEN,
                "case {case}: cursor {index} must be {ACCOUNT_RECORD_ID_LEN} characters wide, \
                 got {cursor:?}"
            );
            assert!(
                cursor
                    .chars()
                    .all(|digit| digit.is_ascii_lowercase() || digit.is_ascii_digit()),
                "case {case}: cursor {index} must be lowercase alphanumeric, got {cursor:?}"
            );
            // Opaque: a caller reads no element of the collection out of it.
            assert!(
                listing
                    .element_ids
                    .iter()
                    .all(|element| !cursor.contains(element.as_str())),
                "case {case}: cursor {index} must spell no element of the collection, got \
                 {cursor:?} among {:?}",
                listing.element_ids
            );
        }
    }
}

#[tokio::test]
async fn a_reported_position_resumes_the_walk_it_was_handed_out_by() {
    for collection in COLLECTIONS {
        let gateway = Gateway::new();
        let listing = stand_up(&gateway, collection).await;
        let case = format!("{collection}(resuming at each cursor)");
        let cursors = cursors_of(&gateway, &listing, &case).await;
        // Each cursor names the element the page it came from did not report, so a listing
        // resumed at it begins AT that element: the token is a usable cursor and not only a
        // value of the right shape.
        for (index, cursor) in cursors.iter().enumerate() {
            let answer = page(&gateway, &listing, &format!("position={cursor}"), &case).await;
            let items = page_items(&answer.body, &case);
            let reported: Vec<String> = items
                .iter()
                .map(|item| string_member(item, "id", &case))
                .collect();
            assert_eq!(
                reported,
                listing.element_ids[index + 1..].to_vec(),
                "case {case}: resuming at cursor {index} must report the elements from \
                 {index} + 1 on, got {reported:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_word_of_a_positions_shape_this_service_did_not_mint_names_no_position() {
    // Values of exactly the shape a minted position has, and values of other shapes a client
    // might send: none was minted by the listing being resumed, so each is a bad request
    // rather than an arbitrary page.
    for collection in COLLECTIONS {
        let gateway = Gateway::new();
        let listing = stand_up(&gateway, collection).await;
        let minted = cursors_of(&gateway, &listing, collection).await;
        let first = minted.first().cloned().unwrap_or_default();
        let shuffled: String = first.chars().rev().collect();
        let forged: Vec<(String, String)> = vec![
            (
                "a word of a position's own shape".to_string(),
                "a1b2c3d4e5".to_string(),
            ),
            ("a minted position reversed".to_string(), shuffled),
            (
                "a minted position with its last character dropped".to_string(),
                first.chars().take(first.len() - 1).collect(),
            ),
            (
                "the identifier of an element".to_string(),
                listing.element_ids[1].clone(),
            ),
            (
                "a 64-character hexadecimal digest".to_string(),
                "a".repeat(64),
            ),
            ("not a position's spelling".to_string(), "!!!".to_string()),
        ];
        for (what, cursor) in forged {
            let case = format!("{collection}(position={cursor:?}: {what})");
            let answer = gateway
                .call("GET", &format!("{}?position={cursor}", listing.uri), None)
                .await;
            assert_eq!(
                answer.status, 400,
                "case {case}: expected 400 for a position this service did not mint, got {} \
                 with {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error.as_deref(),
                Some("BadRequestException"),
                "case {case}: expected BadRequestException, got {:?}",
                answer.error
            );
        }
    }
}
