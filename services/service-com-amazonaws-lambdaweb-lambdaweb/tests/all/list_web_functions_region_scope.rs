// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the Region a `ListWebFunctions` answer reports on.
//!
//! A web function is a REGIONAL resource — it belongs to the Region its own stored
//! ARN names, which is the Region the create was signed for — so an operation that
//! reports on the account's web functions as a SET reports only the functions of
//! the Region the call was signed for, and the Regions' answers partition the
//! stored set between them. `GetWebAccountSettings` reports the same set's size
//! for the same Region, so the listing and the count can never disagree.
//!
//! Every assertion goes over the wire through the same [`Emulator`] harness the
//! `web_function_lifecycle` suite uses — only the HTTP status and the JSON body are
//! inspected, so a listing that is not computed from persisted state cannot pass.
//!
//! The tests are tables: the rows differ along the axes the rule generalises over
//! (which Region signs the call, how many functions that Region holds — none, one,
//! several —, the form of their names, how the names of two Regions' functions
//! interleave in `functionName` order, the page size the listing is walked with,
//! and the `state` filter supplied alongside).

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::web_function_lifecycle::{expected_arn, Emulator, Reply};

/// Where the suite's functions are created: one row per signing Region, with the
/// `functionName`s created in it.
///
/// The names deliberately INTERLEAVE in `functionName` order across Regions (the
/// order the store is keyed in, and the order a page and its cursor are taken in),
/// and the Regions differ in how many functions they hold, including one that holds
/// none. The last row holds a Region no function was ever created in.
const PLACEMENTS: &[(&str, &[&str])] = &[
    ("us-east-1", &["a-one", "e-five", "demo-fn"]),
    ("eu-west-1", &["b-two", "f-six"]),
    ("ap-southeast-2", &["c-three", "UPPER_and_lower-123", "9"]),
    ("us-gov-west-10", &["d-four"]),
    ("us-west-2", &[]),
];

/// The page sizes every listing is walked with: one function per page, a page that
/// holds some but not all of a Region's functions, and the largest page the model
/// allows (`MaxResults` range 1..50).
const PAGE_SIZES: &[u32] = &[1, 2, 50];

/// `POST /web-functions` signed for `region` — `ListWebFunctions`' modelled URI
/// (`smithy_query(query="operation", operation="ListWebFunctions")`:
/// `POST /2025-03-07/web-functions`).
async fn list_in(emulator: &Emulator, region: &str, body: Value, case: &str) -> Reply {
    let reply = emulator
        .send("POST", "/web-functions", region, Some(body))
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case}: ListWebFunctions expected 200, got {} with {:?}",
        reply.status, reply.body
    );
    reply
}

/// `PUT /web-functions` signed for `region`: the create whose Region the stored ARN
/// records.
async fn create_in(emulator: &Emulator, region: &str, name: &str) {
    let reply = emulator
        .send(
            "PUT",
            "/web-functions",
            region,
            Some(json!({ "functionName": name })),
        )
        .await;
    assert_eq!(
        reply.status, 202,
        "case {name:?} in {region}: CreateWebFunction expected 202, got {} with {:?}",
        reply.status, reply.body
    );
}

/// Create every function the table places, in the Region its row names.
async fn seeded() -> Emulator {
    let emulator = Emulator::new();
    for (region, names) in PLACEMENTS {
        for name in *names {
            create_in(&emulator, region, name).await;
        }
    }
    emulator
}

/// The `functions` of one page, as `(functionName, functionArn)` pairs.
fn page_entries(reply: &Reply, case: &str) -> Vec<(String, String)> {
    let functions = reply
        .field("functions")
        .and_then(Value::as_array)
        .unwrap_or_else(|| {
            panic!(
                "case {case}: functions is required, got {:?}",
                reply.body
            )
        });
    functions
        .iter()
        .map(|summary| {
            let name = summary
                .get("functionName")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case}: a summary has no functionName: {summary:?}")
                });
            let arn = summary
                .get("functionArn")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case}: a summary has no functionArn: {summary:?}")
                });
            (name.to_string(), arn.to_string())
        })
        .collect()
}

/// Walk every page of `ListWebFunctions` signed for `region` with `page_size`,
/// following `nextToken`, and report the entries in the order they were reported.
async fn walk_pages(
    emulator: &Emulator,
    region: &str,
    page_size: u32,
    filters: Option<Value>,
) -> Vec<(String, String)> {
    let case = format!("{region} at page size {page_size}");
    let mut entries = Vec::new();
    let mut next_token: Option<String> = None;
    // One turn per stored function plus spare turns: a cursor that never terminates
    // is a bug, not a reason to loop forever.
    for _ in 0..64 {
        let mut body = json!({ "maxResults": page_size });
        if let Some(filters) = &filters {
            body["filters"] = filters.clone();
        }
        if let Some(token) = &next_token {
            body["nextToken"] = json!(token);
        }
        let reply = list_in(emulator, region, body, &case).await;
        entries.extend(page_entries(&reply, &case));
        next_token = reply.string("nextToken");
        if next_token.is_none() {
            return entries;
        }
    }
    panic!("case {case}: ListWebFunctions never stopped handing out nextToken");
}

/// `accountUsage.functionCount` as `GetWebAccountSettings` reports it for `region`.
async fn function_count(emulator: &Emulator, region: &str) -> i64 {
    let reply = emulator
        .send("GET", "/web-account-settings", region, None)
        .await;
    assert_eq!(
        reply.status, 200,
        "case {region}: GetWebAccountSettings expected 200, got {} with {:?}",
        reply.status, reply.body
    );
    reply
        .field("accountUsage")
        .and_then(|usage| usage.get("functionCount"))
        .and_then(Value::as_i64)
        .unwrap_or_else(|| {
            panic!(
                "case {region}: accountUsage.functionCount is required, got {:?}",
                reply.body
            )
        })
}

#[tokio::test]
async fn a_listing_reports_only_the_functions_of_the_region_it_was_signed_for() {
    let emulator = seeded().await;

    for (region, names) in PLACEMENTS {
        let expected: Vec<String> = {
            let mut sorted: Vec<String> = names.iter().map(|name| name.to_string()).collect();
            // The store is keyed by `functionName`, so a Region's view is reported in
            // that order.
            sorted.sort();
            sorted
        };
        for page_size in PAGE_SIZES {
            let case = format!("{region} at page size {page_size}");
            let entries = walk_pages(&emulator, region, *page_size, None).await;
            let listed: Vec<String> = entries.iter().map(|(name, _)| name.clone()).collect();
            assert_eq!(
                listed, expected,
                "case {case}: expected only this Region's functions in name order, got {listed:?}"
            );
            for (name, arn) in &entries {
                assert_eq!(
                    arn,
                    &expected_arn(region, name),
                    "case {case}: {name:?} was listed with {arn:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn the_regions_listings_partition_the_stored_set() {
    let emulator = seeded().await;

    let every_name: BTreeSet<String> = PLACEMENTS
        .iter()
        .flat_map(|(_, names)| names.iter().map(|name| name.to_string()))
        .collect();

    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut total = 0usize;
    for (region, _) in PLACEMENTS {
        let listed: BTreeSet<String> = walk_pages(&emulator, region, 50, None)
            .await
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        for name in &listed {
            assert!(
                seen.insert(name.clone()),
                "case {region}: {name:?} was already listed by another Region"
            );
        }
        total += listed.len();
    }
    assert_eq!(
        seen, every_name,
        "every stored function belongs to exactly one Region's listing, got {seen:?}"
    );
    assert_eq!(
        total,
        every_name.len(),
        "the Regions' listings add up to the whole stored set, got {total}"
    );
}

#[tokio::test]
async fn a_listing_and_the_account_count_report_the_same_region() {
    let emulator = seeded().await;

    for (region, names) in PLACEMENTS {
        let listed = walk_pages(&emulator, region, 50, None).await.len();
        let counted = function_count(&emulator, region).await;
        assert_eq!(
            listed,
            names.len(),
            "case {region}: expected {} functions listed, got {listed}",
            names.len()
        );
        assert_eq!(
            counted,
            i64::try_from(listed).expect("a stored count fits an i64"),
            "case {region}: the account count and the listing disagree, counted {counted} \
             against {listed} listed"
        );
    }
}

#[tokio::test]
async fn the_state_filter_narrows_within_the_region_view() {
    let emulator = seeded().await;

    // The documented filter name is `state` and its values name `FunctionState`s
    // (source: `smithy_query(query="doc", shape="ListWebFunctionsRequest",
    // member="filters")`). A fresh function is `Pending` and the clock owes it
    // `Active`, so the row that names BOTH matches every stored function whenever it
    // runs; the row that names a state no function of this suite ever reaches matches
    // none. Either way the answer stays inside the Region's view.
    let rows: &[(&str, Value, bool)] = &[
        (
            "both settling states",
            json!([{ "name": "state", "values": ["Pending", "Active"] }]),
            true,
        ),
        (
            "a state no stored function is in",
            json!([{ "name": "state", "values": ["Failed"] }]),
            false,
        ),
    ];

    for (row, filters, matches_all) in rows {
        for (region, names) in PLACEMENTS {
            let case = format!("{row} in {region}");
            let listed: Vec<String> = walk_pages(&emulator, region, 2, Some(filters.clone()))
                .await
                .into_iter()
                .map(|(name, _)| name)
                .collect();
            let expected: Vec<String> = if *matches_all {
                let mut sorted: Vec<String> = names.iter().map(|name| name.to_string()).collect();
                sorted.sort();
                sorted
            } else {
                Vec::new()
            };
            assert_eq!(
                listed, expected,
                "case {case}: expected {expected:?} from this Region's view, got {listed:?}"
            );
        }
    }
}
