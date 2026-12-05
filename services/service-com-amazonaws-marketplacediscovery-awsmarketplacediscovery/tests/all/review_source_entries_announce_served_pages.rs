// SPDX-License-Identifier: CC0-1.0

//! Which ENTRY of a listing's review summary announces where its reviews are read.
//!
//! `ReviewSummary$reviewSourceSummaries` is "Review summaries from different sources, such as
//! AWS Marketplace, G2, and PeerSpot", `@required` and `@length(max 10)`, and each entry names
//! its source by `sourceId` (one of `AWS_MARKETPLACE`, `G2`, `PEERSPOT`) and `sourceName` (one
//! of `AWS Marketplace`, `G2`, `PeerSpot`), reports `averageRating` and `totalReviews`, and
//! carries the OPTIONAL `sourceUrl`, "The URL where you can read the reviews at their source"
//! (`smithy_query(query="shape",shape="ReviewSummary,ReviewSourceSummary,ReviewSourceId")`).
//!
//! The rule under test is the ENTRY's, not the listing's: `sourceUrl` is announced on an entry
//! exactly where the reviews that entry reports are read at a page THIS origin serves — the
//! marketplace's own source, holding at least one review of the listing — and is absent on
//! every other entry, whether because the source holds none of that listing's reviews or
//! because its reviews are read at that source's own site, which this emulator is not. Where
//! it is present it is that listing's own page on the address the answering request arrived on,
//! and a fetch of it is answered here; where it is absent nothing is served at the address it
//! would have had, so a client renders no "read the reviews" link for it.
//!
//! [`crate::announced_reviews_pages`] pins the same rule for the FIRST entry of a summary over
//! the queries and page shapes a client reads the catalog through,
//! [`crate::announced_address_authority`] pins the AUTHORITY a published address is announced on
//! (whose table of dialled authorities this suite walks), and
//! [`crate::search_page_published_addresses_over_a_socket`] pins that authority over a real
//! socket. This suite adds the part none of them covers: EVERY entry of a summary, across the
//! source mixes the catalog holds, so a response carrying both an announcing entry and a silent
//! one is asserted as one answer.
//!
//! Every request goes through the `MultiServiceRouter`, so the protocol, the routing table and
//! the handlers are exercised end to end, and each address is fetched the way a browser holding
//! it does: anonymously, over the path alone.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_marketplacediscovery_awsmarketplacediscovery::state::{
    review_source_name, reviews_page_url, REVIEW_SOURCES,
};

use crate::announced_address_authority::{dialled_from, DIALLED};
use crate::catalog_drilldown::{array, ok, text};
use crate::listing_media_addresses::{fetch, router_served_at, ENDPOINT_BASES};

/// The base this emulator is served at for the walks below, which is the address the pages it
/// serves are announced on for a request that reached it there.
const SERVED_BASE: &str = "https://127.0.0.1:9297";

/// `SearchListingsInput$maxResults` is `@range 1..100`: the largest page a client can ask for.
const MAX_PAGE: u64 = 100;

/// How many summaries of a page the round trips FETCH an address for. Presence is asserted on
/// every entry of every row; the fetches take a bounded prefix of them, which keeps the suite's
/// call count bounded while still covering several rows of each query.
const FETCHED_ROWS: usize = 12;

/// How many listings are read back through `GetListing`.
const SAMPLED_LISTINGS: usize = 8;

/// Whether the reviews of the source `source_id` are read at a page THIS origin serves.
///
/// A CATALOG, read off the model's `ReviewSourceId` values and their documentation
/// (`smithy_query(query="shape",shape="ReviewSourceId")`, and `ReviewSourceSummary$sourceId`:
/// "AWS_MARKETPLACE — The reviews come from AWS Marketplace. G2 — The reviews come from G2.
/// PEERSPOT — The reviews come from PeerSpot."): this emulator stands in for the marketplace
/// and serves its reviews pages itself, and it is not the site of either outside source.
fn served_here(source_id: &str) -> bool {
    match source_id {
        "AWS_MARKETPLACE" => true,
        "G2" | "PEERSPOT" => false,
        other => panic!("case {other:?}: the model declares no such review source"),
    }
}

/// One entry of a listing's review summary, as a response states it.
#[derive(Debug, Clone)]
struct Entry {
    /// `sourceId`, which names which source reports this entry.
    source_id: String,
    /// `sourceName`, the name the model states for that source.
    source_name: String,
    /// `totalReviews`: how many reviews of the listing the source holds.
    total_reviews: i64,
    /// `sourceUrl`, where it is announced at all.
    source_url: Option<String>,
}

/// The review-summary entries of `body` (a listing summary or a `GetListing` answer).
fn entries(body: &Value) -> Vec<Entry> {
    let Some(summary) = body.get("reviewSummary") else {
        return Vec::new();
    };
    array(summary, "reviewSourceSummaries")
        .iter()
        .map(|source| Entry {
            source_id: text(source, "sourceId"),
            source_name: text(source, "sourceName"),
            total_reviews: source
                .get("totalReviews")
                .and_then(Value::as_i64)
                .unwrap_or_default(),
            source_url: source
                .get("sourceUrl")
                .and_then(Value::as_str)
                .map(ToString::to_string),
        })
        .collect()
}

/// What the walks covered: how many entries of each kind the rule was asserted over.
#[derive(Debug, Default)]
struct Covered {
    /// Entries that announced where their reviews are read.
    announcing: usize,
    /// Entries of a source this origin is not the site of, holding reviews of the listing.
    silent_outside_source: usize,
    /// Entries holding no reviews of the listing at all.
    silent_without_reviews: usize,
    /// Summaries carrying an announcing entry and a silent one at once.
    mixed_summaries: usize,
    /// Addresses fetched: the announced pages, and the addresses silent entries would have had.
    fetched: usize,
}

impl Covered {
    /// Add what another walk covered.
    fn and(mut self, other: Self) -> Self {
        self.announcing += other.announcing;
        self.silent_outside_source += other.silent_outside_source;
        self.silent_without_reviews += other.silent_without_reviews;
        self.mixed_summaries += other.mixed_summaries;
        self.fetched += other.fetched;
        self
    }
}

/// RULE, over one entry: the entry names a source the model declares, by both of the names the
/// model states for it, and announces where its reviews are read exactly where this origin
/// serves that page — that listing's own page, on the base the answer was announced on.
fn assert_entry_announces_what_this_origin_serves(
    case: &str,
    base: &str,
    listing_id: &str,
    entry: &Entry,
    covered: &mut Covered,
) {
    let case = format!("{case} {listing_id} {}", entry.source_id);
    assert_eq!(
        review_source_name(&entry.source_id),
        Some(entry.source_name.as_str()),
        "case {case}: an entry names its source by the name the model states for it, got \
         {:?} for {:?}",
        entry.source_name,
        entry.source_id
    );
    assert!(
        entry.total_reviews >= 0,
        "case {case}: totalReviews is a non-negative count, got {}",
        entry.total_reviews
    );

    let announces = served_here(&entry.source_id) && entry.total_reviews > 0;
    let expected = announces.then(|| reviews_page_url(base, listing_id, &entry.source_id));
    assert_eq!(
        entry.source_url, expected,
        "case {case}: a source holding {} reviews of this listing announces where they are \
         read exactly where this origin serves that page, expected {expected:?}, got {:?}",
        entry.total_reviews, entry.source_url
    );
    if announces {
        covered.announcing += 1;
        let announced = entry.source_url.as_deref().unwrap_or_default();
        assert!(
            announced.starts_with("https://") && (1..=2048).contains(&announced.len()),
            "case {case}: a published address is a URL of 1..2048 characters matching \
             ^https?://.*$, got {announced:?} ({} characters)",
            announced.len()
        );
    } else if entry.total_reviews > 0 {
        covered.silent_outside_source += 1;
    } else {
        covered.silent_without_reviews += 1;
    }
}

/// RULE, over one entry, end to end: the page an announcing entry names is served HERE and
/// restates the record the entry came from, and nothing is served at the address a silent entry
/// would have had.
async fn assert_entry_round_trips(
    router: &MultiServiceRouter,
    case: &str,
    base: &str,
    listing_id: &str,
    entry: &Entry,
    covered: &mut Covered,
) {
    let case = format!("{case} {listing_id} {}", entry.source_id);
    // The address this entry's reviews would be read at, whether or not it announces one.
    let would_be = reviews_page_url(base, listing_id, &entry.source_id);
    let answered = fetch(router, "GET", &would_be).await;
    covered.fetched += 1;
    let Some(announced) = &entry.source_url else {
        assert_ne!(
            answered.status, 200,
            "case {case}: an entry announcing no sourceUrl must have no reviews page served at \
             {would_be:?}, got {} ({:?})",
            answered.status,
            answered.as_text()
        );
        assert!(
            !answered.as_text().contains(listing_id),
            "case {case}: an answer for {would_be:?} must restate no record, got {:?}",
            answered.as_text()
        );
        return;
    };
    assert_eq!(
        announced, &would_be,
        "case {case}: expected this listing's own reviews page at this source, got {announced:?}"
    );
    assert_eq!(
        answered.status, 200,
        "case {case}: expected the reviews announced at {announced:?} to be read here, got {} \
         ({:?})",
        answered.status,
        answered.as_text()
    );
    assert!(
        answered.content_type.starts_with("text/html"),
        "case {case}: expected a page a client can open, got content type {:?}",
        answered.content_type
    );
    for stated in [listing_id.to_string(), entry.total_reviews.to_string()] {
        assert!(
            answered.as_text().contains(&stated),
            "case {case}: expected the page to restate {stated:?} off the record, got {:?}",
            answered.as_text()
        );
    }
}

/// RULE over one summary: every entry of it follows the rule, and a summary carries no more
/// entries than the model admits.
async fn assert_summary_entries(
    router: &MultiServiceRouter,
    case: &str,
    base: &str,
    summary: &Value,
    fetching: bool,
) -> Covered {
    let listing_id = text(summary, "listingId");
    let entries = entries(summary);
    let mut covered = Covered::default();
    assert!(
        entries.len() <= REVIEW_SOURCES.len(),
        "case {case} {listing_id}: a review summary carries at most one entry per source the \
         model declares ({} of them, `@length(max 10)`), got {}",
        REVIEW_SOURCES.len(),
        entries.len()
    );
    for entry in &entries {
        assert_entry_announces_what_this_origin_serves(case, base, &listing_id, entry, &mut covered);
        if fetching {
            assert_entry_round_trips(router, case, base, &listing_id, entry, &mut covered).await;
        }
    }
    if entries.iter().any(|entry| entry.source_url.is_some())
        && entries.iter().any(|entry| entry.source_url.is_none())
    {
        covered.mixed_summaries += 1;
    }
    covered
}

/// The queries a discovery client reads the catalog through, as the rows the walks below take:
/// the whole catalog, a keyword search, a rating-filtered search and a fulfillment-filtered
/// one, so the rule is asserted over every match set a client selects rather than over one.
fn queries() -> Vec<(&'static str, Value)> {
    vec![
        ("the whole catalog", json!({})),
        ("a keyword search", json!({ "searchText": "analytics" })),
        (
            "a rating-filtered search",
            json!({
                "filters": [{
                    "filterType": "MIN_AVERAGE_CUSTOMER_RATING",
                    "filterValues": ["3.0"],
                }],
            }),
        ),
        (
            "a fulfillment-filtered search",
            json!({
                "filters": [{
                    "filterType": "FULFILLMENT_OPTION_TYPE",
                    "filterValues": ["SAAS"],
                }],
            }),
        ),
    ]
}

/// RULE: on every row of every search page, an entry of the row's review summary announces
/// where its reviews are read exactly where this origin serves that page, that page is served
/// here, and nothing is served at the address a silent entry would have had.
///
/// Rows: the four queries of [`queries`] at the largest page the model allows, over every entry
/// of every summary each one is answered with — so the table spans what the rule generalises
/// over: the source an entry names (the marketplace's own and each outside source the model
/// declares), how many reviews it reports (many, few, none) and how many sources one listing's
/// reviews are aggregated from (one, two, three).
#[tokio::test]
async fn every_review_summary_entry_announces_a_page_this_origin_serves() {
    let router = router_served_at(SERVED_BASE);
    let mut covered = Covered::default();
    for (case, query) in queries() {
        let mut input = query.clone();
        input["maxResults"] = json!(MAX_PAGE);
        let body = ok(&router, "searchListings", &input).await;
        let summaries = array(&body, "listingSummaries");
        assert!(
            !summaries.is_empty(),
            "case {case}: the query must match listings of the seeded catalog, got {body}"
        );
        for (index, summary) in summaries.iter().enumerate() {
            let walked = assert_summary_entries(
                &router,
                case,
                SERVED_BASE,
                summary,
                index < FETCHED_ROWS,
            )
            .await;
            covered = covered.and(walked);
        }
    }

    assert!(
        covered.announcing > 0
            && covered.silent_outside_source > 0
            && covered.silent_without_reviews > 0
            && covered.mixed_summaries > 0
            && covered.fetched > 0,
        "case the table: the catalog must answer entries of every kind the rule covers — one \
         announcing its page, one of a source this origin is not the site of, one holding no \
         reviews at all, and a summary carrying both kinds at once — got {covered:?}"
    );
}

/// RULE: the review summary is the RECORD's, so the read that reports one listing states the
/// same entries the search row did, each announcing the same address.
///
/// Rows: a sample of the catalog's listings, read back through `GetListing`.
#[tokio::test]
async fn get_listing_states_the_entries_the_search_row_did() {
    let router = router_served_at(SERVED_BASE);
    let page = ok(&router, "searchListings", &json!({ "maxResults": MAX_PAGE })).await;
    let summaries = array(&page, "listingSummaries");
    assert!(
        summaries.len() >= SAMPLED_LISTINGS,
        "case setup: the seeded catalog must report at least {SAMPLED_LISTINGS} listings, got {}",
        summaries.len()
    );
    let mut covered = Covered::default();
    for summary in summaries.iter().take(SAMPLED_LISTINGS) {
        let listing_id = text(summary, "listingId");
        let listing = ok(
            &router,
            "getListing",
            &json!({ "listingId": listing_id.clone() }),
        )
        .await;
        let case = format!("GetListing {listing_id}");
        let walked = assert_summary_entries(&router, &case, SERVED_BASE, &listing, true).await;
        covered = covered.and(walked);

        let (read, searched) = (entries(&listing), entries(summary));
        assert_eq!(
            read.len(),
            searched.len(),
            "case {case}: the two reads report one review record, got {read:?} and {searched:?}"
        );
        for (read, searched) in read.iter().zip(searched.iter()) {
            assert_eq!(
                (&read.source_id, read.total_reviews, &read.source_url),
                (
                    &searched.source_id,
                    searched.total_reviews,
                    &searched.source_url
                ),
                "case {case}: the two reads state one entry per source, got {read:?} and \
                 {searched:?}"
            );
        }
    }
    assert!(
        covered.announcing > 0 && covered.silent_outside_source + covered.silent_without_reviews > 0,
        "case the sample: the sampled listings must cover an announcing entry and a silent one, \
         got {covered:?}"
    );
}

/// RULE: an announcing entry names the base the ANSWERING request was announced on, so the same
/// record published on another endpoint of this emulator announces that endpoint instead — and a
/// silent entry stays silent whichever endpoint answered.
///
/// Rows: every endpoint base this emulator can report as its own ([`ENDPOINT_BASES`]: a loopback
/// literal, a loopback name on another port, a bracketed IPv6 literal and the base of an
/// emulator served on no port at all), over a page of the catalog.
#[tokio::test]
async fn an_announced_page_follows_the_endpoint_that_answered() {
    let mut covered = Covered::default();
    for base in ENDPOINT_BASES {
        let router = router_served_at(base);
        let body = ok(&router, "searchListings", &json!({ "maxResults": MAX_PAGE })).await;
        let summaries = array(&body, "listingSummaries");
        assert!(
            !summaries.is_empty(),
            "case {base:?}: the seeded catalog must report listings, got {body}"
        );
        for (index, summary) in summaries.iter().enumerate() {
            let walked =
                assert_summary_entries(&router, base, base, summary, index < FETCHED_ROWS).await;
            covered = covered.and(walked);
        }
    }
    assert!(
        covered.announcing >= ENDPOINT_BASES.len()
            && covered.silent_outside_source >= ENDPOINT_BASES.len(),
        "case the table: every endpoint base must have answered an announcing entry and a \
         silent one, got {covered:?} over {} bases",
        ENDPOINT_BASES.len()
    );
}

/// RULE: an announcing entry names the authority the ANSWERING REQUEST ARRIVED ON — the
/// authority that demonstrably reaches this process — and the page it names is read there; a
/// request stating an authority that cannot lead a fetch back here is answered with the address
/// this process IS served at. A silent entry is silent whatever the request stated.
///
/// Rows: the crate's one table of the authorities a client can state
/// ([`crate::announced_address_authority::DIALLED`]: the served socket, another spelling of it, a
/// port this process is not served on, a loopback name on such a port, an authority naming no
/// port, an endpoint host AWS publishes its own services at with and without the served port, an
/// authority stated only in the request target, and a request stating none) crossed with every
/// entry of every summary of a page.
#[tokio::test]
async fn an_entry_announces_its_page_on_the_authority_the_request_arrived_on() {
    let router = router_served_at(SERVED_BASE);
    let mut covered = Covered::default();
    for row in DIALLED {
        let body = dialled_from(
            &router,
            row.host_header,
            row.target_authority,
            "searchListings",
            &json!({ "maxResults": MAX_PAGE }),
        )
        .await;
        let summaries = array(&body, "listingSummaries");
        assert!(
            !summaries.is_empty(),
            "case {}: the seeded catalog must report listings, got {body}",
            row.case
        );
        for (index, summary) in summaries.iter().enumerate() {
            let walked = assert_summary_entries(
                &router,
                row.case,
                row.expected_base,
                summary,
                index < FETCHED_ROWS,
            )
            .await;
            covered = covered.and(walked);
        }
    }
    assert!(
        covered.announcing >= DIALLED.len() && covered.silent_outside_source >= DIALLED.len(),
        "case the table: every authority a client can state must have been answered with an \
         announcing entry and a silent one, got {covered:?} over {} rows",
        DIALLED.len()
    );
}
