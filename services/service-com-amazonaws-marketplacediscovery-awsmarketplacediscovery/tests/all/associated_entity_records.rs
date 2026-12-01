// SPDX-License-Identifier: CC0-1.0

//! What a listing's `associatedEntities` resolve to: the product and the default offer the
//! catalog holds for that listing, each read back through the operation that owns it.
//!
//! The rule under test: `ListingAssociatedEntity` is "[a] product and offer associated with a
//! listing", its `offer` member is "[i]nformation about the DEFAULT offer associated with the
//! listing" and `OfferInformation$sellerOfRecord` is "[t]he entity responsible for selling the
//! product under this offer"
//! (`smithy_query(query="shape",shape="ListingAssociatedEntity,OfferInformation")`). So each
//! entity of a detail view names REAL records of this catalog: the product id resolves through
//! `GetProduct` to the product the entity reports, the offer id resolves through `GetOffer` to
//! the offer the entity reports with the same seller of record, and that offer is one that
//! covers that product — the pairing a client follows from a listing to an `offerId` it then
//! prices.
//!
//! [`crate::detail_view_own_record`] pins that a detail view restates the record the requested
//! id names and that the PRODUCT half of an entity reads back; this suite pins the OFFER half
//! and the pairing between the two, which is what a client drilling from a listing into its
//! purchase path depends on.
//!
//! Every request goes through the `MultiServiceRouter`, so the protocol, the routing table and
//! the handlers are all exercised end to end.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::catalog_drilldown::{array, ok, router, text};

/// The largest page `SearchListingsInput$maxResults` admits (`@range 1..100`).
const MAX_PAGE: u64 = 100;

/// How many listings the round trips below are run over: a sample spanning the catalog's tiers
/// (hand-written records first in listing-id order, derived ones after), which keeps the call
/// count bounded.
const SAMPLED_LISTINGS: usize = 8;

/// RULE: every `associatedEntities` entry of a detail view names records this catalog really
/// holds — the product reads back through `GetProduct`, the offer through `GetOffer` with the
/// same seller of record, and the offer covers the product it is paired with.
///
/// Rows: a sample of listings spanning the catalog's tiers; they differ along what the rule
/// generalises over — a listing associating one product and one associating several, an offer
/// belonging to an offer set and one that does not, and the seller each is published by.
#[tokio::test]
async fn an_associated_entity_names_the_product_and_offer_the_catalog_holds() {
    let router = router();
    let page = ok(&router, "searchListings", &json!({ "maxResults": MAX_PAGE })).await;
    let summaries = array(&page, "listingSummaries");
    assert!(
        summaries.len() > SAMPLED_LISTINGS,
        "case setup: the seeded catalog must hold more listings than the sample, got {}",
        summaries.len()
    );
    let sampled: Vec<Value> = summaries
        .iter()
        .step_by(summaries.len() / SAMPLED_LISTINGS)
        .cloned()
        .collect();

    let mut checked_offers = 0_usize;
    let mut sellers: BTreeSet<String> = BTreeSet::new();
    for summary in sampled {
        let listing_id = text(&summary, "listingId");
        let listing = ok(
            &router,
            "getListing",
            &json!({ "listingId": listing_id.clone() }),
        )
        .await;
        let entities = array(&listing, "associatedEntities");
        assert!(
            !entities.is_empty(),
            "case {listing_id}: a listing associates the product and offer it is sold through, \
             got {listing}"
        );
        for entity in entities {
            let product = entity.get("product");
            let Some(offer) = entity.get("offer") else {
                // An entity with no offer is one whose product has no default offer; its
                // product half is pinned by `detail_view_own_record`.
                continue;
            };
            let offer_id = text(offer, "offerId");
            let read = ok(&router, "getOffer", &json!({ "offerId": offer_id.clone() })).await;
            assert_eq!(
                text(&read, "offerId"),
                offer_id,
                "case {listing_id}/{offer_id}: the answer must name the offer that was asked \
                 for, got {read}"
            );
            assert_eq!(
                read.get("offerName"),
                offer.get("offerName"),
                "case {listing_id}/{offer_id}: the listing's association and the offer read must \
                 report one offer record, got {read}"
            );
            assert_eq!(
                read.get("sellerOfRecord"),
                offer.get("sellerOfRecord"),
                "case {listing_id}/{offer_id}: the entity's seller of record must be the offer's \
                 own, got {read}"
            );
            sellers.insert(text(
                offer.get("sellerOfRecord").unwrap_or(&Value::Null),
                "sellerProfileId",
            ));

            // The offer paired with a product is one that covers THAT product, which is the
            // pairing a client follows from a listing to the offer it prices.
            if let Some(product) = product {
                let product_id = text(product, "productId");
                let covered: Vec<String> = array(&read, "associatedEntities")
                    .iter()
                    .filter_map(|associated| associated.get("product").cloned())
                    .map(|associated| text(&associated, "productId"))
                    .collect();
                assert!(
                    covered.contains(&product_id),
                    "case {listing_id}/{offer_id}: the offer paired with {product_id} must cover \
                     it, got {covered:?}"
                );
                // And the product the offer names is the record that id resolves to.
                let detail = ok(
                    &router,
                    "getProduct",
                    &json!({ "productId": product_id.clone() }),
                )
                .await;
                assert_eq!(
                    text(&detail, "productName"),
                    text(product, "productName"),
                    "case {listing_id}/{product_id}: the entity and the product read must report \
                     one product record, got {detail}"
                );
                assert_eq!(
                    detail.get("manufacturer"),
                    product.get("manufacturer"),
                    "case {listing_id}/{product_id}: the entity's manufacturer must be the \
                     product's own, got {detail}"
                );
            }
            checked_offers += 1;
        }
    }
    assert!(
        checked_offers >= SAMPLED_LISTINGS,
        "case the sampled listings: every listing of this catalog is sold through an offer, so \
         each sampled one must have been checked, got {checked_offers}"
    );
    assert!(
        sellers.len() > 1,
        "case the sampled listings: the sample must span several sellers of record, so a seller \
         taken from the first row of the catalog would have collided, got {sellers:?}"
    );
}
