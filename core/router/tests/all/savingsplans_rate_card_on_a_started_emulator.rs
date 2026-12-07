// SPDX-License-Identifier: CC0-1.0

//! A Savings Plan's rate card, driven against the emulator a customer STARTS: the built
//! binary, on its own port, with request authentication on, reached over TLS with
//! SigV4-signed calls.
//!
//! RULE: `DescribeSavingsPlanRates` answers with the service's own stored catalog rows
//! for the plan, filter set and page window asked for. So the card is CATALOG data: the
//! same rows in the same order on every read, a page window that lands on the same row at
//! the same position however the walk is cut into pages, one row per dimension tuple,
//! each row carrying the dimensions of the usage it prices once each (the model's
//! `SavingsPlanRatePropertyKey`: `tenancy`, `instanceType`, `region`,
//! `productDescription`) beside the product, service, unit and currency that bill it —
//! and each row priced for its OWN tuple: a platform licence never makes an
//! instance-hour cheaper than the unlicensed platform of the same instance type, the
//! usage types of one platform price one capacity-hour alike, and a commitment that pays
//! more up front or runs longer prices the same tuple lower (AWS publishes All Upfront
//! below Partial Upfront below No Upfront, and a three-year term below a one-year one).
//!
//! The service crate pins those rules in process on a router it assembles itself
//! (`all/plan_rate_card.rs`, `all/rate_card_quoted_prices.rs`,
//! `all/plan_rate_card_combination_pricing.rs`, `all/shared_catalog_paging.rs`). The
//! emulator a client RUNS is a different configuration of the same code — each call
//! arrives over its own TLS connection, carries a credential the process verifies, and is
//! served by one process on its own runtime — so this suite is the one that pins the card
//! THERE: a card that is stable in process and shuffled, re-priced or differently paged
//! on the started emulator is a failure a test reports rather than one only a client
//! pricing its own usage against it sees.
//!
//! The rows span what the rule generalises over: the COMMITMENT whose card is read (how
//! much is paid up front, how long the term runs) and the PAGE SIZE the card is walked
//! with (one row at a time up to the whole card in one page). One started emulator serves
//! every row, each commitment on a plan of its own, and the call helpers come from the
//! sibling suite [`crate::savingsplans_plan_tags_on_a_started_emulator`] rather than
//! being written a second time.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::savingsplans_plan_tags_on_a_started_emulator::{
    call, list, offering, purchase, text, MAX_RESULTS, ONE_YEAR,
};

/// The term a three-year commitment is sold for, in seconds.
const THREE_YEARS: i64 = 3 * ONE_YEAR;

/// The region and instance type the rows below are read for: one slice of the catalog,
/// named here so the rows a filter selects are a set the assertions can reason about
/// whole. Both are `SavingsPlanRateFilterName` values, so the service selects them.
const REGION: &str = "us-east-1";
const INSTANCE_TYPE: &str = "m5.large";

/// The unlicensed EC2 platform every other platform of an instance type is priced
/// against: the operating system an instance runs with no licence to pay for, named as
/// EC2's own platform-details table spells it.
const UNLICENSED_PLATFORM: &str = "Linux/UNIX";

/// One row of a rate card, reduced to what the rule talks about.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Row {
    usage_type: String,
    product_description: String,
    operation: String,
    rate: String,
}

/// A quoted `Amount` read back as a number, so an assertion compares the price rather
/// than one spelling of it. `Amount` targets a string, so the spelling is the wire value and
/// one that is no number at all is a defect this reports where it occurs rather than letting
/// it drop out of a comparison.
fn amount(row: &Row) -> f64 {
    row.rate
        .parse()
        .unwrap_or_else(|_| panic!("a rate is a quoted decimal amount, got {row:?}"))
}

/// The rows of one page of a plan's card, each checked against the row rule as it is
/// read: the dimensions a plan rate reports, once each, for the usage it prices.
fn rows(case: &str, answer: &Value) -> Vec<Row> {
    list(answer, "searchResults")
        .iter()
        .map(|row| {
            let properties: BTreeMap<String, String> = list(row, "properties")
                .iter()
                .map(|property| (text(property, "name"), text(property, "value")))
                .collect();
            let names: BTreeSet<&str> = properties.keys().map(String::as_str).collect();
            assert_eq!(
                names,
                BTreeSet::from(["tenancy", "instanceType", "region", "productDescription"]),
                "case {case:?}: a plan rate reports the dimensions of the usage it prices, \
                 once each, got {row}"
            );
            assert_eq!(
                properties.get("instanceType").map(String::as_str),
                Some(INSTANCE_TYPE),
                "case {case:?}: the filtered card carries only {INSTANCE_TYPE} rows, got {row}"
            );
            assert_eq!(
                properties.get("region").map(String::as_str),
                Some(REGION),
                "case {case:?}: the filtered card carries only {REGION} rows, got {row}"
            );
            for (member, expected) in [
                ("productType", "EC2"),
                ("serviceCode", "AmazonEC2"),
                ("unit", "Hrs"),
                ("currency", "USD"),
            ] {
                assert_eq!(
                    text(row, member),
                    expected,
                    "case {case:?}: an EC2 instance-hour row is billed as {member} \
                     {expected:?}, got {row}"
                );
            }
            Row {
                usage_type: text(row, "usageType"),
                product_description: properties
                    .get("productDescription")
                    .cloned()
                    .unwrap_or_default(),
                operation: text(row, "operation"),
                rate: text(row, "rate"),
            }
        })
        .collect()
}

/// Every row of a plan's card for one instance type in one region, walked through the
/// card's own cursor in pages of `page_size`.
fn card(emulator: &Started, case: &str, savings_plan_id: &str, page_size: i64) -> Vec<Row> {
    let mut found: Vec<Row> = Vec::new();
    let mut next: Option<String> = None;
    // The walk is BOUNDED: a cursor that never ran out would otherwise hang this suite
    // instead of failing it, so a page beyond this many is an assertion rather than a
    // timeout. One page per row of the widest slice the filters can select, and then some.
    for _ in 0..=1_000 {
        let mut request = json!({
            "savingsPlanId": savings_plan_id,
            "maxResults": page_size,
            "filters": [
                { "name": "productType", "values": ["EC2"] },
                { "name": "region", "values": [REGION] },
                { "name": "instanceType", "values": [INSTANCE_TYPE] },
            ],
        });
        if let Some(token) = &next {
            request["nextToken"] = json!(token);
        }
        let answer = call(emulator, case, "DescribeSavingsPlanRates", &request);
        assert_eq!(
            text(&answer, "savingsPlanId"),
            savings_plan_id,
            "case {case:?}: a card answers for the plan it was asked for, got {answer}"
        );
        found.extend(rows(case, &answer));
        next = answer
            .get("nextToken")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .map(ToString::to_string);
        if next.is_none() {
            return found;
        }
    }
    panic!(
        "case {case:?}: the card's cursor never ran out; got {} rows and a further token",
        found.len()
    )
}

#[test]
fn a_plans_rate_card_is_the_stored_catalog_page_on_a_started_emulator() {
    let emulator = Started::start();

    // (case, plan type, payment option, term) — the commitments whose cards are read, in
    // order of the discount they earn: each one earns a deeper discount than the row
    // above it, which is what the last assertion walks.
    let commitments: [(&str, &str, &str, i64); 3] = [
        (
            "a one-year No Upfront Compute plan",
            "Compute",
            "No Upfront",
            ONE_YEAR,
        ),
        (
            "a one-year All Upfront Compute plan",
            "Compute",
            "All Upfront",
            ONE_YEAR,
        ),
        (
            "a three-year All Upfront Compute plan",
            "Compute",
            "All Upfront",
            THREE_YEARS,
        ),
    ];

    let mut cards: Vec<(&str, Vec<Row>)> = Vec::new();
    for (case, plan_type, payment_option, duration) in commitments {
        let offering_id = offering(&emulator, plan_type, payment_option, duration);
        let savings_plan_id = purchase(
            &emulator,
            case,
            &json!({
                "savingsPlanOfferingId": offering_id,
                "commitment": "0.1",
            }),
        );

        // The whole filtered card, in one page.
        let whole = card(&emulator, case, &savings_plan_id, MAX_RESULTS);
        assert!(
            !whole.is_empty(),
            "case {case:?}: a Compute commitment prices EC2 instance-hours, so its card \
             carries {INSTANCE_TYPE} rows, got none"
        );

        // CATALOG DATA: reading the card again answers the same rows in the same order.
        let again = card(&emulator, case, &savings_plan_id, MAX_RESULTS);
        assert_eq!(
            again, whole,
            "case {case:?}: a second read of the card answers the same rows in the same \
             order, got {again:?} after {whole:?}"
        );

        // POSITION-FIXED: the same walk cut into pages lands on the same row at the same
        // position, so a client that joins row N positionally reads the catalog's row N.
        for page_size in [1_i64, 2, 5, 7] {
            let paged = card(&emulator, case, &savings_plan_id, page_size);
            assert_eq!(
                paged, whole,
                "case {case:?}: walking the card in pages of {page_size} answers the same \
                 rows in the same order as one page of {MAX_RESULTS}, got {paged:?}"
            );
        }

        // One row per (usage type, platform) tuple: a row is identified by the dimension
        // tuple it prices, so the card holds no second row for one tuple.
        let tuples: BTreeSet<(String, String)> = whole
            .iter()
            .map(|row| (row.usage_type.clone(), row.product_description.clone()))
            .collect();
        assert_eq!(
            tuples.len(),
            whole.len(),
            "case {case:?}: each (usageType, productDescription) tuple is priced by exactly \
             one row, got {} rows for {} tuples",
            whole.len(),
            tuples.len()
        );

        // The unlicensed platform's price is the floor: a licence is an addition to the
        // price of an instance-hour, never a reduction.
        let floor = whole
            .iter()
            .filter(|row| row.product_description == UNLICENSED_PLATFORM)
            .map(amount)
            .fold(f64::INFINITY, f64::min);
        assert!(
            floor.is_finite(),
            "case {case:?}: the card prices the unlicensed platform \
             {UNLICENSED_PLATFORM:?}, got {whole:?}"
        );
        let mut by_platform: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for row in &whole {
            assert!(
                amount(row) >= floor,
                "case {case:?}: no platform is priced below the unlicensed \
                 {UNLICENSED_PLATFORM:?} rate {floor}, got {row:?}"
            );
            assert!(
                row.usage_type.ends_with(INSTANCE_TYPE) && !row.operation.is_empty(),
                "case {case:?}: a row names the usage it prices and the operation that \
                 bills it, got {row:?}"
            );
            by_platform
                .entry(row.product_description.clone())
                .or_default()
                .insert(row.rate.clone());
        }
        for (platform, quoted) in &by_platform {
            assert_eq!(
                quoted.len(),
                1,
                "case {case:?}: the usage types of platform {platform:?} price one \
                 capacity-hour, so they are quoted alike, got {quoted:?}"
            );
        }
        // A platform licence is really priced: at least one platform costs more than the
        // unlicensed one, so the card is not one rate repeated.
        assert!(
            whole.iter().any(|row| amount(row) > floor),
            "case {case:?}: a licensed platform costs more than the unlicensed one, got \
             {whole:?}"
        );

        cards.push((case, whole));
    }

    // The COMMITMENT decides the price of the same dimension tuple: paying more up front,
    // and committing for longer, each price it lower.
    for window in cards.windows(2) {
        let (shallower, deeper) = (&window[0], &window[1]);
        let prices: BTreeMap<(String, String), f64> = shallower
            .1
            .iter()
            .map(|row| {
                (
                    (row.usage_type.clone(), row.product_description.clone()),
                    amount(row),
                )
            })
            .collect();
        for row in &deeper.1 {
            let tuple = (row.usage_type.clone(), row.product_description.clone());
            let shallower_rate = prices.get(&tuple).copied().unwrap_or_else(|| {
                panic!(
                    "case {:?}: two commitments price the same catalog tuples, but {tuple:?} \
                     is missing from the card of {:?}",
                    deeper.0, shallower.0
                )
            });
            assert!(
                amount(row) < shallower_rate,
                "case {:?}: it earns a deeper discount than {:?}, so it prices {tuple:?} \
                 below {shallower_rate}, got {row:?}",
                deeper.0,
                shallower.0
            );
        }
    }
}
