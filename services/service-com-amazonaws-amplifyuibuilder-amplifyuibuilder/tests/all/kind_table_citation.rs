// SPDX-License-Identifier: CC0-1.0

//! The kind table the wrong-scope/absent classification runs over: `Kind::ALL` of the
//! sibling `codegen_job_scope` suite.
//!
//! The RULE under test: a case table a suite ITERATES has to be complete over the kinds the
//! service serves the behaviour for and to name each of them exactly once, while the order
//! it lists them in decides nothing, because every case is run independently of the others.
//! A doc comment over such a table may therefore state its completeness, not an order
//! nothing reads — and the completeness is the half worth deriving.
//!
//! So this suite derives the kinds from this crate's `OPERATIONS.md`, the document that says
//! which collections a read is addressed under by the identifier triple, instead of
//! restating them in prose: every such collection the contract lists has to be in the
//! table and every entry of the table has to be one of them. Then it drives the whole
//! classification over the table in TWO different orders — the contract's document order
//! and the table's own order reversed — which has to answer the very same classes, which is
//! what makes the listing order no rule to hold the table to.
//!
//! `codegen_job_scope` owns the classification's own rules (which failure falls in which
//! class) and the request harness this suite drives; this suite is about the table those
//! rules are run over.

use std::collections::BTreeMap;

use crate::codegen_job_scope::{
    create, emulator, read, Kind, APP_ID, ENVIRONMENT, READ_NOT_FOUND_MESSAGE,
    WRONG_SCOPE_PHRASE,
};

/// The crate's operation contract, rendered from this service's Smithy model. Embedded at
/// compile time, so the collections the table is checked against are DERIVED from the
/// contract rather than copied out of it.
const OPERATION_CONTRACT: &str = include_str!("../../OPERATIONS.md");

/// The URI prefix every operation scoped by the identifier triple binds:
/// `/app/{appId}/environment/{environmentName}/<collection>/{id}` for a member, and the
/// same without `/{id}` for the collection itself.
const TRIPLE_SCOPED_PREFIX: &str = "/app/{appId}/environment/{environmentName}/";

/// The app environment a wrong-scope case addresses instead of the owning one.
const OTHER_APP_ID: &str = "d9999zzzz";
const OTHER_ENVIRONMENT: &str = "production";

/// An id nothing ever created, in the version 4 UUID form this service mints ids in.
const UNKNOWN_ID: &str = "11111111-1111-4111-8111-111111111111";

/// Every collection the contract binds a triple-addressed READ under, in the order the
/// contract lists those routes: the collection element of each `GET
/// /app/{appId}/environment/{environmentName}/<collection>/{id}` route, each reported once.
///
/// This is the set of kinds whose reads tell the two failure classes apart, so it is the
/// set the classification table has to cover.
fn read_collections_in_contract_order() -> Vec<&'static str> {
    let mut collections: Vec<&'static str> = Vec::new();
    for line in OPERATION_CONTRACT.lines() {
        let Some(route) = line.trim().strip_prefix("- **Route:** `") else {
            continue;
        };
        let Some(route) = route.strip_suffix('`') else {
            continue;
        };
        let Some(uri) = route.strip_prefix("GET ") else {
            continue;
        };
        let Some(member) = uri.strip_prefix(TRIPLE_SCOPED_PREFIX) else {
            continue;
        };
        let Some((collection, id_label)) = member.split_once('/') else {
            continue;
        };
        if id_label != "{id}" {
            continue;
        }
        if !collections.contains(&collection) {
            collections.push(collection);
        }
    }
    assert!(
        !collections.is_empty(),
        "the operation contract must bind at least one triple-addressed read, got none in \
         {} bytes",
        OPERATION_CONTRACT.len()
    );
    collections
}

/// The kind the table addresses one collection element through, or `None` when the table
/// carries no entry for it.
fn kind_addressed_by(collection: &str) -> Option<Kind> {
    Kind::ALL
        .into_iter()
        .find(|kind| kind.collection() == collection)
}

/// How many entries of the table are addressed by one collection element.
fn entries_addressed_by(collection: &str) -> usize {
    Kind::ALL
        .iter()
        .filter(|kind| kind.collection() == collection)
        .count()
}

/// The table covers every collection the contract binds a triple-addressed read under, and
/// names each of them exactly once — whichever order either list spells them in.
#[test]
fn the_kind_table_covers_every_triple_addressed_read_the_contract_binds() {
    let collections = read_collections_in_contract_order();
    assert_eq!(
        Kind::ALL.len(),
        collections.len(),
        "the table must hold one kind per triple-addressed read the contract binds \
         ({collections:?}), got {} entries: {:?}",
        Kind::ALL.len(),
        Kind::ALL
    );

    for collection in &collections {
        let kind = kind_addressed_by(collection).unwrap_or_else(|| {
            panic!(
                "case {collection:?}: the table must hold the kind this collection is \
                 addressed by, got None in {:?}",
                Kind::ALL
            )
        });
        let listed = entries_addressed_by(collection);
        assert_eq!(
            listed, 1,
            "case {collection:?}: the table must name {kind:?} exactly once, got {listed} \
             entries in {:?}",
            Kind::ALL
        );
    }

    // And nothing else: an entry naming a collection the contract binds no triple-addressed
    // read under would run cases against a resource this suite's rule says nothing about.
    for kind in Kind::ALL {
        assert!(
            collections.contains(&kind.collection()),
            "case {kind:?}: the table may name only a collection the contract binds a \
             triple-addressed read under ({collections:?}), got {:?}",
            kind.collection()
        );
    }
}

/// What one kind's two reads answered: the wrong-scope read's class and the absent id's,
/// as the status and the message each carried.
#[derive(Debug, PartialEq, Eq)]
struct Classes {
    wrong_scope: (u16, String),
    absent: (u16, String),
}

/// Drive both halves of the classification for one kind, on a fresh emulator's store that
/// already holds a resource of that kind in the owning scope.
async fn classes_of(kind: Kind, order: &str) -> Classes {
    let router = emulator();
    let id = create(&router, kind, APP_ID, ENVIRONMENT, "Owned").await;

    let wrong_scope = read(&router, kind, OTHER_APP_ID, OTHER_ENVIRONMENT, &id).await;
    let case = format!("{order}: a {kind:?} owned by another app environment");
    assert_eq!(
        wrong_scope.status, 400,
        "case {case:?}: a wrong-scope id must answer HTTP 400, got {} with {:?}",
        wrong_scope.status, wrong_scope.body
    );
    assert!(
        wrong_scope.message().contains(WRONG_SCOPE_PHRASE),
        "case {case:?}: the message must contain {WRONG_SCOPE_PHRASE:?}, got {:?}",
        wrong_scope.message()
    );

    let absent = read(&router, kind, APP_ID, ENVIRONMENT, UNKNOWN_ID).await;
    let case = format!("{order}: a {kind:?} id nothing owns");
    assert_eq!(
        absent.status, 404,
        "case {case:?}: an id resolving nowhere must answer HTTP 404, got {} with {:?}",
        absent.status, absent.body
    );
    assert_eq!(
        absent.message(),
        READ_NOT_FOUND_MESSAGE,
        "case {case:?}: expected the message {READ_NOT_FOUND_MESSAGE:?}, got {:?}",
        absent.message()
    );

    Classes {
        wrong_scope: (wrong_scope.status, wrong_scope.message().to_string()),
        absent: (absent.status, absent.message().to_string()),
    }
}

/// Every kind the table names, in the order given, each answering the class its own read
/// falls in — keyed by the collection element, which the test above pins as unique.
async fn classes_in_order(order: &str, kinds: &[Kind]) -> BTreeMap<&'static str, Classes> {
    let mut answered: BTreeMap<&'static str, Classes> = BTreeMap::new();
    for kind in kinds {
        let previous = answered.insert(kind.collection(), classes_of(*kind, order).await);
        assert!(
            previous.is_none(),
            "case {order:?}: {kind:?} must be driven once per order, got a second run of \
             {:?}",
            kind.collection()
        );
    }
    answered
}

/// The classification is the same whatever order the table lists its kinds in: driven in the
/// contract's document order and in the table's own order reversed, both answer exactly the
/// same class per kind. That is what makes the listing order no rule — and the completeness
/// above the one that is.
#[tokio::test]
async fn the_classification_is_the_same_in_any_order_the_table_is_listed_in() {
    let in_contract_order: Vec<Kind> = read_collections_in_contract_order()
        .into_iter()
        .map(|collection| {
            kind_addressed_by(collection).unwrap_or_else(|| {
                panic!("case {collection:?}: the table must hold this kind, got None")
            })
        })
        .collect();
    let mut reversed: Vec<Kind> = Kind::ALL.to_vec();
    reversed.reverse();

    assert_ne!(
        in_contract_order
            .iter()
            .map(|kind| kind.collection())
            .collect::<Vec<&str>>(),
        reversed
            .iter()
            .map(|kind| kind.collection())
            .collect::<Vec<&str>>(),
        "the two orders driven must differ, or the case proves nothing"
    );

    let contract_order =
        classes_in_order("the contract's document order", &in_contract_order).await;
    let table_reversed = classes_in_order("the table's order reversed", &reversed).await;

    assert_eq!(
        contract_order, table_reversed,
        "the classification must not depend on the order the kinds are driven in: the \
         contract's document order answered {contract_order:?}, the table's order reversed \
         answered {table_reversed:?}"
    );
    assert_eq!(
        contract_order.len(),
        Kind::ALL.len(),
        "every kind the table names must have been driven, got {} of {}: {contract_order:?}",
        contract_order.len(),
        Kind::ALL.len()
    );
}
