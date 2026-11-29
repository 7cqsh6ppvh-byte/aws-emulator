// SPDX-License-Identifier: CC0-1.0

//! The rate card a purchased plan answers with is the STORED catalog's rows.
//!
//! `DescribeSavingsPlanRates` is the price lookup for a commitment, so a client
//! walks it, pages it, and joins row N of it to a line item on its bill. The
//! rules asserted here are the ones that make that join land:
//!
//! * every row's values — its `usageType`, `operation`, `rate` and the
//!   dimensions it is priced along — are one stored catalog entry's, and the
//!   row's POSITION is that entry's position in the catalog, so the row at index
//!   N is the Nth entry the catalog holds for the commitment's scope. No row's
//!   place is computed from what the row costs: the licence a platform carries
//!   orders nothing;
//! * the card prices EVERY usage type the catalog bills an instance type's hours
//!   under ([`state::EC2_USAGE_TYPES`]), not one of them, so a bill's
//!   unused-capacity line item finds a rate as its running-capacity line item
//!   does — and both are selectable by the `usageType` filter;
//! * paging the card is a walk over that one stored order: the pages concatenate
//!   to the whole card, in the same order, whatever page size the caller asks
//!   for;
//! * and the offering rate search serves the same stored catalog, so a rate is
//!   not a second table that can drift from the plan's.
//!
//! Everything goes through the same `MultiServiceRouter` the emulator boots,
//! reusing the harness in [`crate::savings_plans_lifecycle`].

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use service_com_amazonaws_savingsplans_awssavingsplan::state;

use crate::savings_plans_lifecycle::{text, Emulator, ONE_YEAR, THREE_YEARS};

/// The operation under test.
const OPERATION: &str = "DescribeSavingsPlanRates";

/// The dimensions a rate is priced along, as `name -> value`.
fn dimensions(rate: &Value) -> BTreeMap<String, String> {
    rate.get("properties")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|property| (text(property, "name"), text(property, "value")))
                .collect()
        })
        .unwrap_or_default()
}

/// The identity of one row, as a client reading the card sees it:
/// `(usageType, operation, productDescription, rate)`.
fn row_identity(rate: &Value) -> (String, String, String, String) {
    (
        text(rate, "usageType"),
        text(rate, "operation"),
        dimensions(rate)
            .get(state::RATE_PROPERTY_PRODUCT_DESCRIPTION)
            .cloned()
            .unwrap_or_default(),
        text(rate, "rate"),
    )
}

/// The value of an offering property, or `""` when the offering is not scoped to
/// it.
fn offering_property(offering: &Value, name: &str) -> String {
    offering
        .get("properties")
        .and_then(Value::as_array)
        .and_then(|list| list.iter().find(|entry| text(entry, "name") == name))
        .map(|entry| text(entry, "value"))
        .unwrap_or_default()
}

/// One page of a plan's card, and the cursor it carries.
async fn page(
    emulator: &Emulator,
    case: &str,
    request: &Value,
    page_size: i64,
    token: Option<&str>,
) -> (Vec<Value>, Option<String>) {
    let mut asked = request.clone();
    asked["maxResults"] = json!(page_size);
    if let Some(token) = token {
        asked["nextToken"] = json!(token);
    }
    let answer = emulator.call(OPERATION, asked.clone()).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected 200 for {asked}, got {} {:?}",
        answer.status, answer.body
    );
    (answer.list("searchResults").to_vec(), answer.cursor())
}

/// Every row of a plan's card a request admits, walked through the search's own
/// cursor at `page_size`.
async fn walk(emulator: &Emulator, case: &str, request: &Value, page_size: i64) -> Vec<Value> {
    let mut rows: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let (found, next) = page(emulator, case, request, page_size, token.as_deref()).await;
        rows.extend(found);
        assert!(
            rows.len() <= 10_000,
            "case {case:?}: a walk must terminate, got {} rows",
            rows.len()
        );
        match next {
            Some(next) => token = Some(next),
            None => return rows,
        }
    }
}

/// Buy one offering of this plan type, payment option and term.
async fn buy(emulator: &Emulator, plan_type: &str, payment_option: &str, duration: i64) -> String {
    let offering = emulator.offering(plan_type, payment_option, duration).await;
    emulator
        .purchase(json!({
            "savingsPlanOfferingId": text(&offering, "offeringId"),
            "commitment": "0.5",
        }))
        .await
}

/// The rows the stored catalog holds for one instance type, in the order it holds
/// them: each platform in the platform catalog's order, and within a platform each
/// usage type in the catalog's order.
fn stored_rows(instance_type: &str) -> Vec<(String, String, String)> {
    state::EC2_PLATFORMS
        .iter()
        .flat_map(|(description, operation, _)| {
            state::EC2_USAGE_TYPES.iter().map(move |(usage_token, _)| {
                (
                    format!("{usage_token}:{instance_type}"),
                    (*operation).to_string(),
                    (*description).to_string(),
                )
            })
        })
        .collect()
}

/// The card's rows and their positions are the stored catalog's, and it prices
/// every usage type the catalog bills an instance type's hours under.
///
/// The rows differ in the commitment's scope and discount (so the RATES differ
/// between them) and in the instance type (so the usage types differ): the one
/// thing that may not differ is the catalog order the card reports them in.
#[tokio::test]
async fn a_card_serves_the_stored_catalogs_rows_in_the_catalogs_own_order() {
    let emulator = Emulator::new();
    let scoped = emulator
        .offering("EC2Instance", state::PAYMENT_NO_UPFRONT, ONE_YEAR)
        .await;
    let region = offering_property(&scoped, state::PROPERTY_REGION);
    let family = offering_property(&scoped, state::PROPERTY_INSTANCE_FAMILY);
    assert!(
        !region.is_empty() && !family.is_empty(),
        "an EC2 Instance offering names the scope it is sold for, got {scoped:?}"
    );

    for (case, plan_type, payment_option, duration) in [
        (
            "a commitment scoped to one instance family",
            "EC2Instance",
            state::PAYMENT_NO_UPFRONT,
            ONE_YEAR,
        ),
        (
            "a commitment scoped to nothing at all",
            "Compute",
            state::PAYMENT_ALL_UPFRONT,
            THREE_YEARS,
        ),
    ] {
        let savings_plan_id = buy(&emulator, plan_type, payment_option, duration).await;
        for (size, _) in state::EC2_SIZES {
            let instance_type = format!("{family}.{size}");
            let case = format!("{case} / {instance_type}");
            let rows = walk(
                &emulator,
                &case,
                &json!({
                    "savingsPlanId": savings_plan_id,
                    "filters": [
                        { "name": "region", "values": [region] },
                        { "name": "instanceType", "values": [instance_type] },
                    ],
                }),
                1000,
            )
            .await;

            let served: Vec<(String, String, String)> = rows
                .iter()
                .map(|rate| {
                    let (usage_type, operation, description, _) = row_identity(rate);
                    (usage_type, operation, description)
                })
                .collect();
            assert_eq!(
                served,
                stored_rows(&instance_type),
                "case {case:?}: expected the stored catalog's rows at the stored catalog's \
                 positions, got {served:?}"
            );
        }
    }
}

/// Every usage type the catalog prices an instance type's hours under is on the
/// card, is selectable by the `usageType` filter, and prices the same capacity at
/// the same rate.
///
/// Exercised on a family, size, platform and region no fixture of this suite's
/// writing names.
#[tokio::test]
async fn every_usage_type_an_instance_types_hours_are_billed_under_is_priced() {
    let emulator = Emulator::new();
    let savings_plan_id = buy(&emulator, "Compute", state::PAYMENT_NO_UPFRONT, ONE_YEAR).await;
    let instance_type = "r6a.2xlarge";
    let platform = "SUSE Linux";
    let region = "eu-west-2";

    let mut rates: BTreeMap<String, String> = BTreeMap::new();
    for (usage_token, billed) in state::EC2_USAGE_TYPES {
        let usage_type = format!("{usage_token}:{instance_type}");
        let case = format!("{usage_type} ({billed})");
        let rows = walk(
            &emulator,
            &case,
            &json!({
                "savingsPlanId": savings_plan_id,
                "filters": [
                    { "name": "region", "values": [region] },
                    { "name": "instanceType", "values": [instance_type] },
                    { "name": "productDescription", "values": [platform] },
                    { "name": "usageType", "values": [usage_type] },
                ],
            }),
            1000,
        )
        .await;
        assert_eq!(
            rows.len(),
            1,
            "case {case:?}: the catalog prices this combination once, so the usageType filter \
             must answer with that one row, got {rows:?}"
        );
        assert_eq!(
            text(&rows[0], "usageType"),
            usage_type,
            "case {case:?}: every admitted row carries the usage type named, got {:?}",
            text(&rows[0], "usageType")
        );
        rates.insert(usage_type, text(&rows[0], "rate"));
    }

    assert_eq!(
        rates.len(),
        state::EC2_USAGE_TYPES.len(),
        "every usage type the catalog carries is priced, got {rates:?}"
    );
    let distinct: BTreeSet<&String> = rates.values().collect();
    assert_eq!(
        distinct.len(),
        1,
        "the usage types of one capacity price that capacity alike, got {rates:?}"
    );
}

/// Paging the card is a walk over the stored order: however the caller sizes the
/// pages, the pages concatenate to the one card, row for row.
///
/// The rows are page sizes from the smallest to one past the whole result set,
/// including sizes that do not divide it.
#[tokio::test]
async fn paging_the_card_walks_the_stored_order() {
    let emulator = Emulator::new();
    let savings_plan_id = buy(&emulator, "Compute", state::PAYMENT_ALL_UPFRONT, ONE_YEAR).await;
    let request = json!({
        "savingsPlanId": savings_plan_id,
        "filters": [
            { "name": "region", "values": ["ap-southeast-2"] },
            { "name": "instanceType", "values": ["c7g.xlarge"] },
        ],
    });

    let whole: Vec<(String, String, String, String)> =
        walk(&emulator, "the whole card", &request, 1000)
            .await
            .iter()
            .map(row_identity)
            .collect();
    assert_eq!(
        whole.len(),
        state::EC2_PLATFORMS.len() * state::EC2_USAGE_TYPES.len(),
        "the card prices every combination the catalog holds for the instance type, got {}",
        whole.len()
    );

    let last = i64::try_from(whole.len()).unwrap_or(i64::MAX);
    for page_size in [1, 2, 7, last - 1, last, last + 1] {
        let case = format!("pages of {page_size}");
        let paged: Vec<(String, String, String, String)> =
            walk(&emulator, &case, &request, page_size)
                .await
                .iter()
                .map(row_identity)
                .collect();
        assert_eq!(
            paged, whole,
            "case {case:?}: the pages must concatenate to the one card in the stored order, got \
             {paged:?}"
        );
    }
}

/// A rate the offering search reports for a combination is the rate the plan
/// bought from that offering reports for it: one stored catalog, served by both.
#[tokio::test]
async fn the_offering_search_serves_the_same_stored_catalog() {
    let emulator = Emulator::new();
    let offering = emulator
        .offering("Compute", state::PAYMENT_NO_UPFRONT, THREE_YEARS)
        .await;
    let offering_id = text(&offering, "offeringId");
    let savings_plan_id = emulator
        .purchase(json!({
            "savingsPlanOfferingId": offering_id,
            "commitment": "0.5",
        }))
        .await;
    let filters = json!([
        { "name": "region", "values": ["us-west-1"] },
        { "name": "instanceType", "values": ["t4g.large"] },
    ]);

    let plan_rows: Vec<(String, String, String, String)> = walk(
        &emulator,
        "the plan's card",
        &json!({ "savingsPlanId": savings_plan_id, "filters": filters }),
        1000,
    )
    .await
    .iter()
    .map(row_identity)
    .collect();

    let answer = emulator
        .call(
            "DescribeSavingsPlansOfferingRates",
            json!({
                "savingsPlanOfferingIds": [offering_id],
                "products": ["EC2"],
                "filters": filters,
                "maxResults": 1000,
            }),
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "the offering search answers 200, got {} {:?}",
        answer.status, answer.body
    );
    let offering_rows: Vec<(String, String, String, String)> = answer
        .list("searchResults")
        .iter()
        .map(row_identity)
        .collect();
    assert_eq!(
        offering_rows, plan_rows,
        "the offering search and the plan's card serve one stored catalog, got {offering_rows:?} \
         and {plan_rows:?}"
    );
}
