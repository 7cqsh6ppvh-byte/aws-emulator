// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the PRICE dimension of the reserved DB instance offering catalogue
//! `DescribeReservedDBInstancesOfferings` publishes.
//!
//! RULE: an offering buys the capacity a DB instance of ONE engine runs on
//! (`ReservedDBInstancesOffering$ProductDescription` is "the database engine used by the
//! offering"), so its `FixedPrice`, `UsagePrice` and `RecurringCharges` are published per
//! every dimension the offering is published along — the DB instance class, the deployment
//! shape, the term, the payment option AND the engine — and two offerings differing only in
//! their product description carry that engine's own price rather than one price labelled
//! with different engines.
//!
//! The sibling suites own the neighbouring halves: `reserved_offering_product_catalog` pins
//! which engines the catalogue publishes and how each is spelled, and
//! `reserved_db_instances` pins the selection members, the pagination bounds, the modelled
//! faults and the purchase that charges an offering's price. What is pinned HERE is that each
//! published dimension moves the price, and in which direction.
//!
//! The tables below span what the rule generalises over: the community-licensed engines, both
//! Aurora engines, a Marketplace-licensed engine, two editions of a commercially licensed
//! engine, the same engine offered under a licence of each kind, an engine managed on a
//! customer-owned host, a Developer edition and an edition no issue cited — then, within one
//! engine, both published terms, all three payment options, both deployment shapes and two
//! DB instance classes.

use service_com_amazonaws_rds_amazonrdsv19::state::{
    reserved_product_descriptions, OFFERING_TYPE_ALL_UPFRONT, OFFERING_TYPE_NO_UPFRONT,
    OFFERING_TYPE_PARTIAL_UPFRONT, RESERVED_DB_INSTANCE_CLASSES, RESERVED_TERM_ONE_YEAR,
    RESERVED_TERM_THREE_YEARS,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_ok, optional_text, subtrees, text};

/// The memory-optimised class every priced read below is narrowed to, so one read answers one
/// cell of the catalogue's matrix. One of the published classes
/// (`state::RESERVED_DB_INSTANCE_CLASSES`).
const CLASS: &str = "db.r5.large";

/// A second published class, so a price is read for more than one piece of hardware.
const SMALLER_CLASS: &str = "db.t3.micro";

/// How many seconds make an hour, for reading a term's charges back as an hourly rate.
const SECONDS_PER_HOUR: f64 = 3600.0;

/// One offering's prices, as the report answers them.
#[derive(Debug, Clone, PartialEq)]
struct Priced {
    description: String,
    duration: i32,
    offering_type: String,
    multi_az: String,
    fixed_price: f64,
    usage_price: f64,
    recurring_charge: f64,
}

impl Priced {
    /// What one hour of the term costs: the upfront charge spread over the term's hours plus
    /// the hourly recurring charge. This is the figure the payment options of one term are
    /// comparable along, whichever way each splits the term's cost.
    fn hourly_cost(&self) -> f64 {
        let hours = f64::from(self.duration) / SECONDS_PER_HOUR;
        self.fixed_price / hours + self.recurring_charge
    }

    /// What the whole term costs.
    fn term_cost(&self) -> f64 {
        let hours = f64::from(self.duration) / SECONDS_PER_HOUR;
        self.fixed_price + self.recurring_charge * hours
    }
}

/// One numeric member of a reported entry.
fn number(case: &str, entry: &str, member: &str) -> f64 {
    let reported = text(entry, member);
    reported.parse().unwrap_or_else(|_| {
        panic!("case {case:?}: {member} must be a number, got {reported:?} in {entry}")
    })
}

/// Every `<ReservedDBInstancesOffering>` of a response body, in the order it was reported.
fn priced(case: &str, body: &str) -> Vec<Priced> {
    subtrees(body, "ReservedDBInstancesOffering")
        .into_iter()
        .map(|entry| Priced {
            description: text(&entry, "ProductDescription"),
            duration: text(&entry, "Duration").parse().unwrap_or_else(|_| {
                panic!("case {case:?}: Duration must be a count of seconds, got {entry}")
            }),
            offering_type: text(&entry, "OfferingType"),
            multi_az: text(&entry, "MultiAZ"),
            fixed_price: number(case, &entry, "FixedPrice"),
            usage_price: number(case, &entry, "UsagePrice"),
            recurring_charge: number(case, &entry, "RecurringChargeAmount"),
        })
        .collect()
}

/// Every page of the report `params` asks for, followed to the end through its `Marker`.
///
/// The catalogue is bounded reference data and a page carries a hundred rows, so the walk is
/// bounded; the cap makes a marker that never clears fail rather than hang.
async fn report(router: &MultiServiceRouter, case: &str, params: &[(&str, String)]) -> Vec<Priced> {
    let mut collected: Vec<Priced> = Vec::new();
    let mut marker: Option<String> = None;
    for _ in 0..64 {
        let mut asked: Vec<(&str, String)> = params.to_vec();
        if let Some(marker) = &marker {
            asked.push(("Marker", marker.clone()));
        }
        let body = expect_ok(
            case,
            call(router, "DescribeReservedDBInstancesOfferings", &asked).await,
        );
        collected.extend(priced(case, &body));
        marker = optional_text(&body, "Marker");
        if marker.is_none() {
            return collected;
        }
    }
    panic!("case {case:?}: the offering report never finished paging");
}

/// The one offering of `description` at the cell named, read over the wire.
///
/// `ProductDescription` is a CONTAINMENT filter ("the results show offerings that partially
/// match the filter value"), so the row whose description is exactly the one asked for is
/// selected out of the answer.
async fn offering_at(
    router: &MultiServiceRouter,
    case: &str,
    description: &str,
    class: &str,
    duration: i32,
    offering_type: &str,
    multi_az: bool,
) -> Priced {
    let reported = report(
        router,
        case,
        &[
            ("ProductDescription", description.to_string()),
            ("DBInstanceClass", class.to_string()),
            ("Duration", duration.to_string()),
            ("OfferingType", offering_type.to_string()),
            ("MultiAZ", multi_az.to_string()),
        ],
    )
    .await;
    let mut exact: Vec<Priced> = reported
        .iter()
        .filter(|row| row.description == description)
        .cloned()
        .collect();
    assert_eq!(
        exact.len(),
        1,
        "case {case:?}: expected exactly one offering of {description:?} for \
         ({class}, {duration}, {offering_type}, MultiAZ {multi_az}), got {reported:?}"
    );
    let one = exact.remove(0);
    assert_eq!(
        (one.duration, one.offering_type.as_str(), one.multi_az.as_str()),
        (duration, offering_type, if multi_az { "true" } else { "false" }),
        "case {case:?}: expected the cell asked for, got {one:?}"
    );
    one
}

/// How two engines' offerings of the SAME cell compare in price.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Compared {
    /// The first engine's offering costs strictly less than the second's.
    Cheaper,
    /// Both engines are offered at the same price.
    Same,
}

/// One pair of product descriptions and how their prices compare.
struct PriceRow {
    case: &'static str,
    cheaper: &'static str,
    dearer: &'static str,
    compared: Compared,
}

/// The named pairs, written as LITERALS so a drift in the catalogue fails this test rather
/// than moving with it.
///
/// Source: this service's published engine rate table
/// (`state::ENGINE_HOURLY_RATE_FACTOR`, whose keys are the engine tokens of
/// `state::DB_INSTANCE_ENGINES` as the catalogue's product descriptions spell them) and the
/// licence models each engine is offered under
/// (`ops::describe_orderable_db_instance_options::license_models`, drawn from
/// `CreateDBInstanceMessage$LicenseModel`). Every row states a RELATION, which is what the
/// catalogue publishes: the absolute figures are the emulator's own.
const PRICE_ROWS: &[PriceRow] = &[
    PriceRow {
        case: "a community-licensed engine against the Aurora engine of the same family",
        cheaper: "mariadb",
        dearer: "aurora-mysql",
        compared: Compared::Cheaper,
    },
    PriceRow {
        case: "the two community-licensed MySQL-family engines",
        cheaper: "mysql",
        dearer: "mariadb",
        compared: Compared::Same,
    },
    PriceRow {
        case: "the MySQL-family rate against the PostgreSQL one",
        cheaper: "mysql",
        dearer: "postgresql",
        compared: Compared::Cheaper,
    },
    PriceRow {
        case: "a community-licensed engine against its Aurora form",
        cheaper: "postgresql",
        dearer: "aurora-postgresql",
        compared: Compared::Cheaper,
    },
    PriceRow {
        case: "a community-licensed engine against a Marketplace-licensed one",
        cheaper: "mysql",
        dearer: "db2-se",
        compared: Compared::Cheaper,
    },
    PriceRow {
        case: "two editions of a commercially licensed engine",
        cheaper: "oracle-se2",
        dearer: "oracle-ee",
        compared: Compared::Cheaper,
    },
    PriceRow {
        case: "the same engine and edition under a licence it brings and one the price covers",
        cheaper: "oracle-se2",
        dearer: "oracle-se2(li)",
        compared: Compared::Cheaper,
    },
    PriceRow {
        case: "an engine managed by the service against the same edition on a customer host",
        cheaper: "oracle-ee",
        dearer: "custom-oracle-ee(li)",
        compared: Compared::Cheaper,
    },
    PriceRow {
        case: "an edition no issue cited against the next edition up",
        cheaper: "sqlserver-ex(li)",
        dearer: "sqlserver-web(li)",
        compared: Compared::Cheaper,
    },
    PriceRow {
        case: "the two highest editions of a licence-included engine",
        cheaper: "sqlserver-se(li)",
        dearer: "sqlserver-ee(li)",
        compared: Compared::Cheaper,
    },
    PriceRow {
        case: "a Developer edition against the production edition it develops for",
        cheaper: "sqlserver-dev-ee(li)",
        dearer: "sqlserver-ee(li)",
        compared: Compared::Cheaper,
    },
];

// ---------------------------------------------------------------------------
// Rule 1: the engine is a price dimension, and the price it gives is the engine's own
// ---------------------------------------------------------------------------

/// Two offerings differing ONLY in their product description carry the engine's own price:
/// each named pair compares as the published rate table orders it, on the upfront charge, on
/// the recurring hourly charge and on the cost of the whole term, for both published terms.
#[tokio::test]
async fn an_offerings_price_is_its_own_engines() {
    let router = emulator();

    for row in PRICE_ROWS {
        for duration in [RESERVED_TERM_ONE_YEAR, RESERVED_TERM_THREE_YEARS] {
            let case = format!("{}: {} vs {} over {duration}s", row.case, row.cheaper, row.dearer);
            // `Partial Upfront` splits the term between an upfront charge and an hourly one,
            // so both charge members are observable in one read.
            let cheaper = offering_at(
                &router,
                &case,
                row.cheaper,
                CLASS,
                duration,
                OFFERING_TYPE_PARTIAL_UPFRONT,
                false,
            )
            .await;
            let dearer = offering_at(
                &router,
                &case,
                row.dearer,
                CLASS,
                duration,
                OFFERING_TYPE_PARTIAL_UPFRONT,
                false,
            )
            .await;
            match row.compared {
                Compared::Cheaper => {
                    assert!(
                        cheaper.fixed_price < dearer.fixed_price,
                        "case {case:?}: expected {:?} to carry the lower FixedPrice, got \
                         {} and {}",
                        row.cheaper,
                        cheaper.fixed_price,
                        dearer.fixed_price
                    );
                    assert!(
                        cheaper.recurring_charge < dearer.recurring_charge,
                        "case {case:?}: expected {:?} to carry the lower recurring charge, \
                         got {} and {}",
                        row.cheaper,
                        cheaper.recurring_charge,
                        dearer.recurring_charge
                    );
                    assert!(
                        cheaper.term_cost() < dearer.term_cost(),
                        "case {case:?}: expected {:?} to cost less over the term, got {} \
                         and {}",
                        row.cheaper,
                        cheaper.term_cost(),
                        dearer.term_cost()
                    );
                }
                Compared::Same => {
                    assert_eq!(
                        (cheaper.fixed_price, cheaper.recurring_charge),
                        (dearer.fixed_price, dearer.recurring_charge),
                        "case {case:?}: expected both engines at one price, got {cheaper:?} \
                         and {dearer:?}"
                    );
                }
            }
            // The reservation has already paid for the hours it holds, so the rate charged
            // for USING them is nothing, whichever engine it is for.
            for offering in [&cheaper, &dearer] {
                assert_eq!(
                    offering.usage_price, 0.0,
                    "case {case:?}: expected a zero UsagePrice, got {offering:?}"
                );
            }
        }
    }
}

/// Every product description the catalogue publishes carries a price of its own kind: no row
/// is free, the price of one description is the same on every call, and the engines the rate
/// table prices differently are priced differently in the answer — so an engine-by-engine
/// comparison of one cell of the catalogue never returns one price for several engines.
#[tokio::test]
async fn each_published_engine_is_priced_and_the_rate_classes_differ() {
    let router = emulator();
    let case = "one cell of the catalogue, across every published engine";

    // One read of one cell: one class, one term, one payment option, one deployment shape —
    // so the only dimension left is the engine.
    let params = [
        ("DBInstanceClass", CLASS.to_string()),
        ("Duration", RESERVED_TERM_ONE_YEAR.to_string()),
        ("OfferingType", OFFERING_TYPE_PARTIAL_UPFRONT.to_string()),
        ("MultiAZ", "false".to_string()),
    ];
    let reported = report(&router, case, &params).await;
    let again = report(&router, case, &params).await;
    assert_eq!(
        reported, again,
        "case {case:?}: an identical read must answer the same prices"
    );

    for description in reserved_product_descriptions() {
        let row = reported
            .iter()
            .find(|row| row.description == *description)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected an offering of {description:?} in {reported:?}")
            });
        assert!(
            row.fixed_price > 0.0 && row.recurring_charge > 0.0,
            "case {case:?}: a partly prepaid offering of {description:?} carries both an \
             upfront and an hourly charge, got {row:?}"
        );
    }

    // One description per rate class of the published table (`state::ENGINE_HOURLY_RATE_FACTOR`,
    // plus the licence the price covers): each must price differently from every other.
    const RATE_CLASSES: &[&str] = &[
        "mysql",
        "postgresql",
        "aurora-mysql",
        "aurora-postgresql",
        "db2-se",
        "oracle-se2",
        "oracle-se2(li)",
        "oracle-ee",
        "custom-oracle-ee(li)",
        "sqlserver-ex(li)",
        "sqlserver-dev-se(li)",
        "sqlserver-web(li)",
        "sqlserver-se(li)",
        "sqlserver-ee(li)",
        "custom-sqlserver-ee(li)",
    ];
    let mut seen: Vec<(&str, f64)> = Vec::new();
    for description in RATE_CLASSES {
        let row = reported
            .iter()
            .find(|row| row.description == *description)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected an offering of {description:?} in {reported:?}")
            });
        if let Some((other, price)) = seen
            .iter()
            .find(|(_, price)| (*price - row.fixed_price).abs() < 0.005)
        {
            panic!(
                "case {case:?}: expected {description:?} and {other:?} to be priced \
                 differently, got {price} for both"
            );
        }
        seen.push((*description, row.fixed_price));
    }
}

// ---------------------------------------------------------------------------
// Rule 2: every other dimension of the catalogue moves the price too
// ---------------------------------------------------------------------------

/// Within ONE engine, each remaining dimension prices as it is published: a term is a price
/// of its own and the longer one costs less per hour and more in total, the payment option
/// splits the term's cost as its name says, a Multi-AZ deployment is priced as the two DB
/// instances it runs, and a larger class costs more than a smaller one.
#[tokio::test]
async fn every_published_dimension_prices_on_its_own() {
    let router = emulator();
    // Two engines, so the dimensions are read for more than one rate: a community-licensed
    // engine and a licence-included edition.
    for description in ["mysql", "sqlserver-se(li)"] {
        let case = format!("the dimensions of {description}");

        // The TERM: both published terms are offered, each at its own price, and the longer
        // commitment costs less per hour and more over the whole term.
        let one_year = offering_at(
            &router,
            &case,
            description,
            CLASS,
            RESERVED_TERM_ONE_YEAR,
            OFFERING_TYPE_PARTIAL_UPFRONT,
            false,
        )
        .await;
        let three_years = offering_at(
            &router,
            &case,
            description,
            CLASS,
            RESERVED_TERM_THREE_YEARS,
            OFFERING_TYPE_PARTIAL_UPFRONT,
            false,
        )
        .await;
        assert!(
            three_years.hourly_cost() < one_year.hourly_cost(),
            "case {case:?}: expected the three-year term to cost less per hour, got {} \
             against {}",
            three_years.hourly_cost(),
            one_year.hourly_cost()
        );
        assert!(
            three_years.term_cost() > one_year.term_cost(),
            "case {case:?}: expected the three-year term to cost more in total, got {} \
             against {}",
            three_years.term_cost(),
            one_year.term_cost()
        );

        // The PAYMENT OPTION: the whole term upfront and nothing hourly, nothing upfront and
        // the whole term hourly, or half each way — and prepaying costs less per hour.
        let all_upfront = offering_at(
            &router,
            &case,
            description,
            CLASS,
            RESERVED_TERM_ONE_YEAR,
            OFFERING_TYPE_ALL_UPFRONT,
            false,
        )
        .await;
        let no_upfront = offering_at(
            &router,
            &case,
            description,
            CLASS,
            RESERVED_TERM_ONE_YEAR,
            OFFERING_TYPE_NO_UPFRONT,
            false,
        )
        .await;
        assert_eq!(
            all_upfront.recurring_charge, 0.0,
            "case {case:?}: a prepaid term carries no hourly amount, got {all_upfront:?}"
        );
        assert_eq!(
            no_upfront.fixed_price, 0.0,
            "case {case:?}: a term paid hourly carries no upfront charge, got {no_upfront:?}"
        );
        assert!(
            all_upfront.hourly_cost() < one_year.hourly_cost()
                && one_year.hourly_cost() < no_upfront.hourly_cost(),
            "case {case:?}: expected prepaying to cost less per hour, got {} < {} < {}",
            all_upfront.hourly_cost(),
            one_year.hourly_cost(),
            no_upfront.hourly_cost()
        );

        // The DEPLOYMENT SHAPE: a Multi-AZ deployment runs a standby too, so its offering is
        // priced as two DB instances of the class.
        let multi_az = offering_at(
            &router,
            &case,
            description,
            CLASS,
            RESERVED_TERM_ONE_YEAR,
            OFFERING_TYPE_PARTIAL_UPFRONT,
            true,
        )
        .await;
        let doubled = one_year.fixed_price * 2.0;
        assert!(
            (multi_az.fixed_price - doubled).abs() < 0.02,
            "case {case:?}: expected a Multi-AZ offering at twice the Single-AZ upfront \
             charge ({doubled}), got {}",
            multi_az.fixed_price
        );

        // The CLASS: a smaller class reserves less capacity, so it costs less.
        let smaller = offering_at(
            &router,
            &case,
            description,
            SMALLER_CLASS,
            RESERVED_TERM_ONE_YEAR,
            OFFERING_TYPE_PARTIAL_UPFRONT,
            false,
        )
        .await;
        assert!(
            smaller.fixed_price < one_year.fixed_price,
            "case {case:?}: expected {SMALLER_CLASS} to cost less than {CLASS}, got {} \
             against {}",
            smaller.fixed_price,
            one_year.fixed_price
        );
    }
}

/// The two classes the suite reads prices for are classes the catalogue publishes, so a drift
/// in the published class list fails here rather than leaving the reads above asserting over
/// an empty answer.
#[test]
fn the_classes_read_above_are_published_classes() {
    for class in [CLASS, SMALLER_CLASS] {
        assert!(
            RESERVED_DB_INSTANCE_CLASSES.contains(&class),
            "{class:?}: expected a published DB instance class, whose list is \
             {RESERVED_DB_INSTANCE_CLASSES:?}"
        );
    }
}
