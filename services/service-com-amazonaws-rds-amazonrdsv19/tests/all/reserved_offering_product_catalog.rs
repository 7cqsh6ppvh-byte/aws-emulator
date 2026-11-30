// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the PRODUCT dimension of the reserved DB instance offering
//! catalogue `DescribeReservedDBInstancesOfferings` publishes.
//!
//! RULE: `ReservedDBInstancesOffering$ProductDescription` is "the database engine used by the
//! offering", so one description is one ENGINE a DB instance can be ordered for, spelled as
//! this service's engine catalogue spells the engine — the custom-engine tokens included — and
//! carrying the licence-included suffix exactly when the engine's licence is part of the
//! offering's price. Every published description is offered for every DB instance class,
//! every term, every payment option and both deployment shapes, each row under an identifier
//! that is the same on every call, so a client can read an offering and then purchase it by
//! the id it read.
//!
//! The sibling suite `reserved_db_instances` owns the neighbouring halves — the selection
//! members, the pagination bounds, the modelled faults and the purchase that persists a
//! reservation. What is pinned HERE is the product dimension of the catalogue: which engines
//! it publishes, how each is spelled, and that each one's rows span the whole term and
//! payment matrix in the published order.
//!
//! The table below spans what the rule generalises over: the community-licensed engines, the
//! two Aurora engines, the engine whose token names the server program rather than the
//! database it runs, a licence-included edition, the CUSTOM-engine form of that edition, an
//! engine offered only under a licence the account brings, an engine offered under a licence
//! of each kind (so the catalogue publishes both of its descriptions), a Marketplace-licensed
//! engine, and an edition no issue cited.

use service_com_amazonaws_rds_amazonrdsv19::ops::describe_orderable_db_instance_options::license_models;
use service_com_amazonaws_rds_amazonrdsv19::state::{
    reserved_product_descriptions, DB_INSTANCE_ENGINES, POSTGRES_COMPATIBLE_ENGINE_SUFFIX,
    POSTGRES_ENGINE, RESERVED_DB_INSTANCE_CLASSES, RESERVED_OFFERING_TYPES, RESERVED_TERMS,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_ok, optional_text, subtrees, text};

/// The licence model whose cost an offering's price covers, as
/// `CreateDBInstanceMessage$LicenseModel` publishes it.
const LICENSE_INCLUDED: &str = "license-included";

/// What the product description of a licence-included engine ends with.
const LICENSE_INCLUDED_SUFFIX: &str = "(li)";

/// The class every filtered read below is narrowed to, so one read answers exactly the term
/// and payment matrix of one engine: the first class the catalogue publishes.
const CLASS: &str = RESERVED_DB_INSTANCE_CLASSES[0];

/// One offering, as the report answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    id: String,
    class: String,
    description: String,
    duration: String,
    offering_type: String,
    multi_az: String,
}

/// Every `<ReservedDBInstancesOffering>` of a response body, in the order it was reported.
fn rows(body: &str) -> Vec<Row> {
    subtrees(body, "ReservedDBInstancesOffering")
        .into_iter()
        .map(|entry| Row {
            id: text(&entry, "ReservedDBInstancesOfferingId"),
            class: text(&entry, "DBInstanceClass"),
            description: text(&entry, "ProductDescription"),
            duration: text(&entry, "Duration"),
            offering_type: text(&entry, "OfferingType"),
            multi_az: text(&entry, "MultiAZ"),
        })
        .collect()
}

/// Every page of the report `params` asks for, followed to the end through its `Marker`.
///
/// The catalogue is bounded reference data and a page carries a hundred rows, so the walk is
/// bounded; the cap makes a marker that never clears fail rather than hang.
async fn report(router: &MultiServiceRouter, case: &str, params: &[(&str, String)]) -> Vec<Row> {
    let mut collected: Vec<Row> = Vec::new();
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
        collected.extend(rows(&body));
        marker = optional_text(&body, "Marker");
        if marker.is_none() {
            return collected;
        }
    }
    panic!("case {case:?}: the offering report never finished paging");
}

/// The rows of `reported` whose `ProductDescription` is exactly `description`.
fn exactly(reported: &[Row], description: &str) -> Vec<Row> {
    reported
        .iter()
        .filter(|row| row.description == description)
        .cloned()
        .collect()
}

/// One named product description of the catalogue.
struct ProductRow {
    case: &'static str,
    /// The description, spelled as the catalogue publishes it.
    description: &'static str,
    /// Another description the SAME filter value must also report, because
    /// `ProductDescription` "show[s] offerings that partially match the filter value" and the
    /// catalogue publishes a longer description containing this one.
    also: Option<&'static str>,
}

/// The named descriptions, written as LITERALS so a drift in the catalogue fails this test
/// rather than moving with it.
///
/// Source: this service's engine catalogue (`state::DB_INSTANCE_ENGINES`, the union of the
/// `Engine` value lists the model publishes) and the licence models each engine is offered
/// under (`ops::describe_orderable_db_instance_options::license_models`, drawn from
/// `CreateDBInstanceMessage$LicenseModel`). `sqlserver-ex(li)` is an edition no issue cited.
const PRODUCTS: &[ProductRow] = &[
    ProductRow {
        case: "the Aurora MySQL engine, hyphenated as the engine catalogue spells it",
        description: "aurora-mysql",
        also: None,
    },
    ProductRow {
        case: "the Aurora PostgreSQL engine",
        description: "aurora-postgresql",
        also: None,
    },
    ProductRow {
        case: "a community-licensed engine",
        description: "mariadb",
        also: None,
    },
    ProductRow {
        case: "another community-licensed engine",
        description: "mysql",
        also: None,
    },
    ProductRow {
        // The engine's own token names the server program (`postgres`); the offering is
        // described by the name of the database it runs.
        case: "the PostgreSQL engine, described by the database it runs",
        description: "postgresql",
        also: None,
    },
    ProductRow {
        // A licence-included edition, and the custom-engine form of the same edition, which
        // the containment filter reports beside it.
        case: "a licence-included SQL Server edition",
        description: "sqlserver-se(li)",
        also: Some("custom-sqlserver-se(li)"),
    },
    ProductRow {
        case: "the custom-engine form of that edition",
        description: "custom-sqlserver-se(li)",
        also: None,
    },
    ProductRow {
        case: "an engine offered only under a licence the account brings",
        description: "oracle-ee",
        also: None,
    },
    ProductRow {
        // Offered both ways, so the catalogue publishes the suffixed description and the bare
        // token; the bare token is contained in the suffixed one, so a filter on it reports
        // both.
        case: "an engine offered under a licence of each kind",
        description: "oracle-se2",
        also: Some("oracle-se2(li)"),
    },
    ProductRow {
        case: "a Marketplace-licensed engine",
        description: "db2-se",
        also: None,
    },
    ProductRow {
        case: "an edition no issue cited",
        description: "sqlserver-ex(li)",
        also: None,
    },
];

/// The (deployment shape, term, payment option) triples one engine's offerings of one class
/// span, in the order the catalogue publishes them: one deployment shape's terms together, and
/// each term followed by the payment options it is offered under.
fn published_matrix() -> Vec<(String, String, String)> {
    let mut matrix = Vec::new();
    for multi_az in [false, true] {
        for duration in RESERVED_TERMS {
            for offering_type in RESERVED_OFFERING_TYPES {
                matrix.push((
                    multi_az.to_string(),
                    duration.to_string(),
                    offering_type.to_string(),
                ));
            }
        }
    }
    matrix
}

// ---------------------------------------------------------------------------
// Rule 1: each published engine is offered, spelled as the engine catalogue spells it
// ---------------------------------------------------------------------------

/// Every named description is published, is reported for the engine's own spelling, and spans
/// the whole term and payment matrix of a class in the published order; a filter value another
/// description contains reports that one too.
#[tokio::test]
async fn every_published_engine_is_offered_under_its_own_spelling() {
    let router = emulator();
    let matrix = published_matrix();

    for product in PRODUCTS {
        let case = format!("{}: {}", product.case, product.description);
        let reported = report(
            &router,
            &case,
            &[
                ("ProductDescription", product.description.to_string()),
                ("DBInstanceClass", CLASS.to_string()),
            ],
        )
        .await;
        assert!(
            !reported.is_empty(),
            "case {case:?}: the catalogue must publish offerings for {:?}",
            product.description
        );
        for row in &reported {
            assert!(
                row.description.contains(product.description),
                "case {case:?}: a filtered report carries only descriptions containing the \
                 filter value, got {row:?}"
            );
            assert_eq!(
                row.class, CLASS,
                "case {case:?}: expected the class asked for, got {row:?}"
            );
        }

        let own = exactly(&reported, product.description);
        assert_eq!(
            own.iter()
                .map(|row| (
                    row.multi_az.clone(),
                    row.duration.clone(),
                    row.offering_type.clone()
                ))
                .collect::<Vec<(String, String, String)>>(),
            matrix,
            "case {case:?}: expected the published term and payment matrix in its published \
             order, got {own:?}"
        );

        if let Some(also) = product.also {
            assert!(
                !exactly(&reported, also).is_empty(),
                "case {case:?}: a description containing the filter value must be reported \
                 too, expected {also:?} in {reported:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Rule 2: an offering's identifier is the same on every call and describes that offering
// ---------------------------------------------------------------------------

/// Two identical reads report the same offering identifiers, each identifier is the
/// catalogue's own and no two entries share one, and the identifier read from one report
/// describes the same offering when it is asked for on its own — which is what lets a client
/// select an offering from the catalogue and then purchase it by the id it read.
#[tokio::test]
async fn an_offering_identifier_is_stable_and_describes_its_own_offering() {
    let router = emulator();

    for product in PRODUCTS {
        let case = format!("{}: {}", product.case, product.description);
        let params = [
            ("ProductDescription", product.description.to_string()),
            ("DBInstanceClass", CLASS.to_string()),
        ];
        let first = report(&router, &case, &params).await;
        let again = report(&router, &case, &params).await;
        assert_eq!(
            first, again,
            "case {case:?}: an identical read must report the same offerings"
        );

        let mut seen: Vec<&str> = Vec::new();
        for row in &first {
            assert!(
                !seen.contains(&row.id.as_str()),
                "case {case:?}: two entries must not share an identifier, got {:?} twice",
                row.id
            );
            seen.push(row.id.as_str());
        }

        let one = first
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: the catalogue publishes offerings"));
        let body = expect_ok(
            &case,
            call(
                &router,
                "DescribeReservedDBInstancesOfferings",
                &[("ReservedDBInstancesOfferingId", one.id.clone())],
            )
            .await,
        );
        assert_eq!(
            rows(&body),
            vec![one.clone()],
            "case {case:?}: the identifier must describe the offering it was read from"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 3: the product dimension is the engine catalogue, read from the catalogue's own side
// ---------------------------------------------------------------------------

/// Every description the catalogue publishes is an engine token of this service's engine
/// catalogue, suffixed exactly for the licence the offering's price covers — and every engine of
/// that catalogue is published under each licence it is offered under, so a reservation can be
/// bought for any engine a DB instance can run, under the licence it runs.
#[test]
fn every_product_description_is_an_engine_of_the_engine_catalogue() {
    let descriptions = reserved_product_descriptions();

    for description in descriptions {
        assert!(
            !description.contains(' '),
            "{description:?}: an engine token carries no spaces"
        );
        let suffixed = description.ends_with(LICENSE_INCLUDED_SUFFIX);
        let token = description
            .strip_suffix(LICENSE_INCLUDED_SUFFIX)
            .unwrap_or(description.as_str());
        let engine = if token == POSTGRES_COMPATIBLE_ENGINE_SUFFIX {
            POSTGRES_ENGINE
        } else {
            token
        };
        assert!(
            DB_INSTANCE_ENGINES.contains(&engine),
            "{description:?}: expected an engine of the engine catalogue, read {engine:?}"
        );
        let licences = license_models(engine);
        if suffixed {
            assert!(
                licences.contains(&LICENSE_INCLUDED),
                "{description:?}: a suffixed description is published for the licence the \
                 price covers, and {engine:?} is offered under {licences:?}"
            );
        } else {
            assert!(
                licences.iter().any(|licence| *licence != LICENSE_INCLUDED),
                "{description:?}: a bare description is published for a licence the price \
                 does not cover, and {engine:?} is offered under {licences:?}"
            );
        }
    }

    for engine in DB_INSTANCE_ENGINES {
        let token = if engine == POSTGRES_ENGINE {
            POSTGRES_COMPATIBLE_ENGINE_SUFFIX
        } else {
            engine
        };
        let published = |wanted: String| {
            descriptions
                .iter()
                .any(|description| description.as_str() == wanted)
        };
        let licences = license_models(engine);
        // One description per licence the engine is offered under: the suffixed one for the
        // licence the price covers, the bare token for every other licence.
        assert_eq!(
            published(format!("{token}{LICENSE_INCLUDED_SUFFIX}")),
            licences.contains(&LICENSE_INCLUDED),
            "{engine:?}: the licence-included description is published exactly when the \
             engine is offered under {LICENSE_INCLUDED:?}, whose licences are {licences:?}"
        );
        assert_eq!(
            published(token.to_string()),
            licences.iter().any(|licence| *licence != LICENSE_INCLUDED),
            "{engine:?}: the bare description is published exactly when the engine is \
             offered under a licence the price does not cover, whose licences are {licences:?}"
        );
    }
}
