// SPDX-License-Identifier: CC0-1.0

//! What the catalog's review source holds for a listing: the ratings it reports, the reviews
//! page it keeps for that listing (when it keeps one), and the address this emulator serves
//! that page at.
//!
//! `ReviewSourceSummary$sourceUrl` is "The URL where the reviews can be accessed at the
//! source" and is OPTIONAL, while `sourceName`, `sourceId`, `averageRating` and
//! `totalReviews` are required (`smithy_query(query="shape",shape="ReviewSourceSummary")`).
//! Two things follow, and both are properties of the stored record rather than of the
//! projection:
//!
//! * the member is PRESENT wherever the source HAS reviews of that listing to be accessed —
//!   it reports how many it holds in `totalReviews`, and this emulator serves the page they
//!   are read at, so a summary reporting reviews states where they are read instead of
//!   leaving a client that renders a "read the reviews" link with nothing to link to. A
//!   source holding none for the listing (`totalReviews` zero) has no page of reviews at
//!   all, and the member is then absent, which is what tells that client to render no link;
//!   and
//! * where it is present it is the page of THAT listing's reviews, one address per listing,
//!   never one address shared by every listing in the catalog.
//!
//! `ReviewSourceId` declares three sources — `AWS_MARKETPLACE`, `G2` and `PEERSPOT`
//! (`smithy_query(query="shape",shape="ReviewSourceId")`) — and `sourceUrl` names where the
//! reviews are read AT THEIR SOURCE. Only one of those sources is a source this emulator
//! answers for: it stands in for the marketplace itself, so the reviews the marketplace holds
//! are read at a page of THIS emulator's, announced on the address this process answers
//! requests at ([`announced_page_base`]) and served by `crate::service` from the stored record,
//! exactly as the buyer-facing pages of a SaaS fulfillment option are
//! ([`super::saas_fulfillment`]). The reviews a THIRD-PARTY source holds are read at that
//! source's own site, a host this emulator neither owns nor answers on, so no address is
//! published for one at all ([`serves_the_reviews_of`]): an address a client can render but
//! never dereference is worse than the absent member that tells it to render no link.

use super::saas_fulfillment::{escaped, request_target_path};
use super::*;

/// The segment that names this service's listing-reviews plane, behind the reserved namespace
/// segment every plane this emulator serves at its own front door is addressed under:
/// `/_aws/marketplace-discovery-listing-reviews/reviews-list/{reviewsListId}`.
///
/// Shared by the URL a record announces and by the route that answers there, so the address
/// this service publishes is the address it serves.
pub const LISTING_REVIEWS_PLANE_SEGMENT: &str = "marketplace-discovery-listing-reviews";

/// The segment that names the collection a reviews page belongs to: the list of the reviews
/// the source holds for one listing.
const REVIEWS_LIST_SEGMENT: &str = "reviews-list";

/// The media type a reviews page is served as: a web page, from this emulator's own origin.
pub const REVIEWS_PAGE_MEDIA_TYPE: &str = "text/html; charset=utf-8";

/// The review source this emulator ANSWERS FOR, as `(sourceId, sourceName)`: the marketplace
/// it stands in for.
///
/// `sourceName` is "The name of the review source", one of `AWS Marketplace`, `G2` and
/// `PeerSpot` (`smithy_query(query="shape",shape="ReviewSourceSummary")`).
pub const REVIEW_SOURCE: (&str, &str) = ("AWS_MARKETPLACE", "AWS Marketplace");

/// Whether the reviews the source `source_id` holds are read at a page THIS process serves.
///
/// True for the marketplace's own source ([`REVIEW_SOURCE`]) and false for every third-party
/// source `ReviewSourceId` declares, whose reviews are read at that source's own site: this
/// emulator is not that site and cannot answer a fetch of it, so a record keeps no reviews
/// list for such a source ([`ReviewRecord::of_listing`]) and its summary announces no
/// `sourceUrl` however many reviews it reports.
#[must_use]
pub fn serves_the_reviews_of(source_id: &str) -> bool {
    source_id == REVIEW_SOURCE.0
}

/// The namespace the catalog mints its reviews-list identifiers in: one fixed identifier of
/// its own, so the id a listing's reviews list is issued is the same on every boot.
const REVIEWS_LIST_NAMESPACE: ::uuid::Uuid =
    ::uuid::Uuid::from_u128(0x7a2c_95d4_31fe_4b68_8c17_e0d9_45b2_36af);

/// The identifier of the reviews list a source keeps for one listing, minted name-based over
/// the listing and the source it is kept by: opaque, stable across restarts, and one id per
/// listing per source, so no two listings' reviews pages are the same page.
#[must_use]
pub fn reviews_list_id(listing_id: &str, source_id: &str) -> String {
    ::uuid::Uuid::new_v5(
        &REVIEWS_LIST_NAMESPACE,
        format!("{source_id}/{listing_id}").as_bytes(),
    )
    .to_string()
}

/// What a listing's review sources hold for it, as the catalog stores it.
///
/// The stored summary carries NO `sourceUrl`: where a source's reviews are read is an address
/// this emulator serves, which only the response being composed knows the authority of, so it
/// is composed when the record is announced ([`Self::announced`]) and never stored. Which
/// sources keep a reviews page for the listing is the record's own
/// ([`Self::reviews_lists`]), so a listing announces a reviews page exactly where the catalog
/// holds one for it.
#[derive(Debug, Clone, Default)]
pub struct ReviewRecord {
    /// One entry per review source, with the ratings that source reports.
    summary: ReviewSummary,
    /// The reviews list each source keeps for this listing, keyed by `sourceId`. A source
    /// holding no reviews of it has no entry, and then its summary carries no `sourceUrl`.
    reviews_lists: BTreeMap<String, String>,
}

impl ReviewRecord {
    /// Store `summary` as what the review sources of the listing `listing_id` report about
    /// it, with the reviews list each of them whose page THIS PROCESS SERVES and that HOLDS
    /// reviews of it keeps.
    ///
    /// Which sources those are is read off the summary itself: a source states in
    /// `totalReviews` how many reviews of this listing it holds, and the reviews the
    /// marketplace holds are read at a page this emulator serves ([`reviews_page_url`]), so
    /// the record keeps a reviews list for every such source reporting at least one — one list
    /// per listing per source — and none for a source reporting zero, which has no page of
    /// reviews to be read at, nor for a source whose reviews are read at that source's own
    /// site ([`serves_the_reviews_of`]), which this emulator cannot answer a fetch of.
    #[must_use]
    pub fn of_listing(listing_id: &str, summary: ReviewSummary) -> Self {
        let reviews_lists = summary
            .review_source_summaries
            .iter()
            .filter(|source| source.total_reviews > 0)
            .filter(|source| serves_the_reviews_of(&source.source_id))
            .map(|source| {
                (
                    source.source_id.clone(),
                    reviews_list_id(listing_id, &source.source_id),
                )
            })
            .collect();
        Self {
            summary,
            reviews_lists,
        }
    }

    /// The summary as the catalog holds it, which is what the rating a listing is filtered and
    /// sorted by is read from ([`average_customer_rating`]).
    #[must_use]
    pub fn stored(&self) -> &ReviewSummary {
        &self.summary
    }

    /// This summary as it is ANNOUNCED on `endpoint_base`: each source's stored entry,
    /// carrying the address this emulator serves
    /// that source's reviews page for this listing at — and no such member at all for a
    /// source holding no reviews of it, nor for one whose reviews are read at that source's
    /// own site ([`serves_the_reviews_of`]), which this process does not answer a fetch of.
    #[must_use]
    pub fn announced(&self, endpoint_base: &str) -> ReviewSummary {
        let mut summary = self.summary.clone();
        for source in &mut summary.review_source_summaries {
            source.source_url = self
                .reviews_lists
                .get(&source.source_id)
                .map(|list_id| reviews_page_url(endpoint_base, list_id));
        }
        summary
    }

    /// The reviews list the source `source_id` keeps for this listing, or `None` when it
    /// holds no reviews of it or its reviews are read at that source's own site.
    #[must_use]
    pub fn reviews_list(&self, source_id: &str) -> Option<&str> {
        self.reviews_lists.get(source_id).map(String::as_str)
    }
}

/// The request path the reviews list `reviews_list_id` is served at.
///
/// The address carries the authenticator this process minted for that list
/// ([`super::media_address`]), because a fetch of it presents no credential of its own: an
/// address assembled from the list id alone is one this service never handed out.
#[must_use]
pub fn reviews_page_path(reviews_list_id: &str) -> String {
    format!(
        "/{}/{LISTING_REVIEWS_PLANE_SEGMENT}/{REVIEWS_LIST_SEGMENT}/{reviews_list_id}/{}",
        ::service_common::data_plane_addressing::EMULATOR_PATH_NAMESPACE,
        super::media_address::authenticator(reviews_list_id)
    )
}

/// Where a client reads the reviews of the list `reviews_list_id`: the endpoint THIS emulator
/// is served at (`endpoint_base`) followed by that page's own path.
#[must_use]
pub fn reviews_page_url(endpoint_base: &str, reviews_list_id: &str) -> String {
    format!(
        "{}{}",
        endpoint_base.trim_end_matches('/'),
        reviews_page_path(reviews_list_id)
    )
}

/// The reviews list a request `uri` addresses, for a path of the form [`reviews_page_path`]
/// mints, and `None` for every other path.
///
/// The inverse of the minting above, so a URL this service published resolves back to the
/// record behind it. The authenticator the address carries is checked here, before any store
/// is reached, so a path a caller assembled addresses nothing. Nothing below the page's own
/// segment is this route: a page is one document, not a path space.
#[must_use]
pub fn reviews_page_route(uri: &str) -> Option<&str> {
    use ::service_common::data_plane_addressing::{first_segment, EMULATOR_PATH_NAMESPACE};
    let (namespace, rest) = first_segment(request_target_path(uri))?;
    if namespace != EMULATOR_PATH_NAMESPACE {
        return None;
    }
    let (plane, rest) = first_segment(rest)?;
    if plane != LISTING_REVIEWS_PLANE_SEGMENT {
        return None;
    }
    let (collection, rest) = first_segment(rest)?;
    if collection != REVIEWS_LIST_SEGMENT {
        return None;
    }
    let (reviews_list_id, rest) = first_segment(rest)?;
    let (authenticator, below) = first_segment(rest)?;
    if reviews_list_id.is_empty() || below != "/" {
        return None;
    }
    super::media_address::authenticates(reviews_list_id, authenticator).then_some(reviews_list_id)
}

impl ComAmazonawsMarketplacediscoveryAwsmarketplacediscoveryState {
    /// The page this emulator serves at the address a reviews list is published at.
    ///
    /// `None` when no listing of this catalog keeps that reviews list — so only an address
    /// this service actually published answers with a page.
    ///
    /// A READ of the catalog: the page restates the stored record, so opening it changes
    /// nothing a later caller sees.
    #[must_use]
    pub fn listing_reviews_page(&self, reviews_list_id: &str) -> Option<String> {
        let (listing, source) = self.listings.values().find_map(|listing| {
            let record = listing.reviews.as_ref()?;
            let source = record.summary.review_source_summaries.iter().find(|source| {
                record.reviews_list(&source.source_id) == Some(reviews_list_id)
            })?;
            Some((listing, source))
        })?;
        Some(reviews_page(listing, source))
    }
}

/// The page a fetch of a published reviews address renders: the listing whose reviews they
/// are and what the source reports about it, as the catalog holds them right now.
///
/// Every value comes from the stored record, so the page a client opens cannot disagree with
/// what `SearchListings` and `GetListing` report about the same listing. Each value is written
/// through the escaping of the `html-escape` crate, so no stored string can open or close an
/// element of the document it is written into.
fn reviews_page(listing: &Listing, source: &ReviewSourceSummary) -> String {
    let name = &listing.text.text(DEFAULT_LOCALE).name;
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <title>{title}</title>\n</head>\n<body>\n<h1>Customer reviews</h1>\n<h2>{name}</h2>\n\
         <dl>\n<dt>Listing</dt><dd>{listing_id}</dd>\n\
         <dt>Review source</dt><dd>{source_name}</dd>\n\
         <dt>Average rating</dt><dd>{average_rating}</dd>\n\
         <dt>Total reviews</dt><dd>{total_reviews}</dd>\n</dl>\n</body>\n</html>\n",
        title = escaped(&format!("{name} — {}", source.source_name)),
        name = escaped(name),
        listing_id = escaped(&listing.listing_id),
        source_name = escaped(&source.source_name),
        average_rating = escaped(&source.average_rating),
        total_reviews = source.total_reviews,
    )
}

/// The page a fetch of an address of this shape that names no published reviews list renders.
#[must_use]
pub fn reviews_page_not_found_page() -> String {
    "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
     <title>AWS Marketplace reviews</title>\n</head>\n<body>\n\
     <h1>No such reviews page</h1>\n</body>\n</html>\n"
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One source summary as a catalog row states it: how many reviews of the listing that
    /// source holds, and the rating it reports over them.
    fn source(total_reviews: i64, average_rating: &str) -> ReviewSourceSummary {
        let (source_id, source_name) = REVIEW_SOURCE;
        ReviewSourceSummary {
            source_name: source_name.to_string(),
            source_id: source_id.to_string(),
            source_url: None,
            average_rating: average_rating.to_string(),
            total_reviews,
        }
    }

    /// RULE: a source summary announces the page its reviews are read at exactly where it
    /// HOLDS reviews of that listing, and the page it announces is that listing's own.
    ///
    /// The rows differ along what the rule generalises over: how many reviews the source
    /// holds (many, one, none), and a record carrying no source summary at all.
    #[test]
    fn a_source_announces_its_page_exactly_where_it_holds_reviews() {
        const BASE: &str = "https://127.0.0.1:9297";
        let rows: &[(&str, &str, Vec<ReviewSourceSummary>, bool)] = &[
            (
                "a source holding many reviews",
                "l-0001-analytics",
                vec![source(120, "4.6")],
                true,
            ),
            (
                "a source holding one review",
                "l-0002-firewall",
                vec![source(1, "5.0")],
                true,
            ),
            (
                "a source holding none",
                "l-0003-datafeed",
                vec![source(0, "0.0")],
                false,
            ),
            (
                "a record carrying no source at all",
                "l-0004-mlkit",
                Vec::new(),
                false,
            ),
        ];
        for (case, listing_id, sources, announces) in rows {
            let record = ReviewRecord::of_listing(
                listing_id,
                ReviewSummary {
                    review_source_summaries: sources.clone(),
                },
            );
            let announced = record.announced(BASE);
            for source in &announced.review_source_summaries {
                let expected = announces.then(|| {
                    reviews_page_url(BASE, &reviews_list_id(listing_id, &source.source_id))
                });
                assert_eq!(
                    source.source_url, expected,
                    "case {case:?}: expected the announced page {expected:?}, got {:?}",
                    source.source_url
                );
            }
            assert_eq!(
                announced.review_source_summaries.len(),
                sources.len(),
                "case {case:?}: announcing a page changes no source the record holds"
            );
            assert_eq!(
                record.reviews_list(REVIEW_SOURCE.0).is_some(),
                *announces,
                "case {case:?}: the record keeps a reviews list exactly where the source holds \
                 reviews"
            );
        }
    }

    /// Every source `ReviewSourceId` declares
    /// (`smithy_query(query="shape",shape="ReviewSourceId")`), with the name the model states
    /// for it (`smithy_query(query="shape",shape="ReviewSourceSummary")`) and whether this
    /// emulator is the site that source's reviews are read at.
    const SOURCES: &[(&str, &str, bool)] = &[
        ("AWS_MARKETPLACE", "AWS Marketplace", true),
        ("G2", "G2", false),
        ("PEERSPOT", "PeerSpot", false),
    ];

    /// RULE: a published address is one THIS process serves, so a source whose reviews are
    /// read at that source's own site announces no address at all — however many reviews it
    /// reports — while the source this emulator answers for announces the page it serves.
    ///
    /// The rows span every source of [`SOURCES`], each holding many reviews, one, and none.
    #[test]
    fn only_the_source_whose_page_this_process_serves_announces_one() {
        const BASE: &str = "https://127.0.0.1:9297";
        for (source_id, source_name, served_here) in SOURCES {
            for total_reviews in [240_i64, 1, 0] {
                let case = format!("{source_id} holding {total_reviews} reviews");
                let listing_id = format!("l-0007-{}", source_id.to_lowercase());
                let record = ReviewRecord::of_listing(
                    &listing_id,
                    ReviewSummary {
                        review_source_summaries: vec![ReviewSourceSummary {
                            source_name: (*source_name).to_string(),
                            source_id: (*source_id).to_string(),
                            source_url: None,
                            average_rating: "4.2".to_string(),
                            total_reviews,
                        }],
                    },
                );
                let expected = (*served_here && total_reviews > 0)
                    .then(|| reviews_page_url(BASE, &reviews_list_id(&listing_id, source_id)));
                let got = record
                    .announced(BASE)
                    .review_source_summaries
                    .first()
                    .and_then(|source| source.source_url.clone());
                assert_eq!(
                    got, expected,
                    "case {case}: expected the announced address {expected:?}, got {got:?}"
                );
                assert_eq!(
                    record.reviews_list(source_id).is_some(),
                    expected.is_some(),
                    "case {case}: the record keeps a reviews list exactly where this process \
                     serves the page of a source holding reviews"
                );
            }
        }
    }
}
