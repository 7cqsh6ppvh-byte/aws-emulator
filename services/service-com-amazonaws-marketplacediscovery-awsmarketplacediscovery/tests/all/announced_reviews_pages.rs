// SPDX-License-Identifier: CC0-1.0

//! Where a client READS the reviews a listing's review source reports.
//!
//! The rule under test is the RECORD's, not one operation's: a review source states in
//! `ReviewSourceSummary$totalReviews` how many reviews of the listing it holds, and this
//! emulator serves the page they are read at
//! (`/_aws/marketplace-discovery-listing-reviews/...`, `crate::listing_media_addresses`), so
//! * a source holding reviews of the listing announces, in the OPTIONAL
//!   `ReviewSourceSummary$sourceUrl` ("The URL where you can read the reviews at their
//!   source"), that listing's own page on the address this process answers requests at, and a
//!   fetch of it is answered HERE with those reviews; and
//! * a source holding none of them has no page of reviews to be read at, so the member is
//!   absent — which is what tells a client to render no "read the reviews" link — and nothing
//!   is served at the address it would have had.
//!
//! A summary that reports reviews and says nowhere they can be read leaves a client holding a
//! count it cannot act on, and one that announces a page for a source holding none of that
//! listing's reviews gives a client a link to nothing: both are what this suite pins. The
//! catalog holds listings nobody has reviewed yet as well as reviewed ones, so a walk over it
//! meets both kinds and neither side of the rule is unreachable.
//!
//! [`crate::listing_media_addresses`] and [`crate::search_page_media_addresses`] pin the
//! ADDRESS itself — which record it belongs to, which authority it is announced on, and that a
//! fetch of it is served here. This suite pins the one thing that is a property of the stored
//! REVIEW RECORD: whether the member is there at all, over the queries and page shapes a
//! discovery client reads the catalog through, and over the reads that report a listing.
//!
//! Every request goes through the `MultiServiceRouter`, so the protocol, the routing table and
//! the handlers are exercised end to end, and each announced page is fetched the way a browser
//! holding the address does: anonymously, over the path alone.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_marketplacediscovery_awsmarketplacediscovery::state::{
    reviews_page_url, REVIEW_SOURCE,
};

use crate::catalog_drilldown::{array, ok, text};
use crate::listing_media_addresses::{fetch, review_source, router_served_at};

/// The base this emulator is served at in every row below, which is the address the pages it
/// serves are announced on for a request that reached it there.
const SERVED_BASE: &str = "https://127.0.0.1:9297";

/// `SearchListingsInput$maxResults` is `@range 1..100`: the largest page a client can ask for.
const MAX_PAGE: u64 = 100;

/// How many pages a walk may take before it is treated as non-terminating; the catalog holds
/// far fewer listings than this.
const MAX_PAGES: usize = 1_000;

/// One query a discovery client reads the catalog through, walked at one page size.
struct Read {
    /// What the row is, for every assertion of it.
    case: &'static str,
    /// The `SearchListings` input, minus the paging members this walk sets.
    query: Value,
    /// The page size the walk asks for: 1 makes every page after the first a continuation
    /// page, MAX_PAGE reports the whole match set at once.
    max_results: u64,
}

/// The queries and page shapes the rule is driven over. The rows differ along what the rule
/// generalises over: the query that selects the match set (the whole catalog, a keyword
/// search, a rating-filtered one, a fulfillment-filtered one), the page size the client asks
/// for, and whether a row arrives on the first page or on a continuation page.
fn reads() -> Vec<Read> {
    let queries: [(&'static str, Value); 4] = [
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
    ];
    let mut reads = Vec::new();
    for (case, query) in queries {
        for max_results in [1_u64, MAX_PAGE] {
            reads.push(Read {
                case,
                query: query.clone(),
                max_results,
            });
        }
    }
    reads
}

/// Every summary `read` is served, in the order it saw them, each with the one-based number of
/// the page it arrived on.
async fn walked(router: &MultiServiceRouter, read: &Read) -> Vec<(usize, Value)> {
    let mut seen: Vec<(usize, Value)> = Vec::new();
    let mut token: Option<String> = None;
    let mut pages = 0_usize;
    loop {
        let mut input = read.query.clone();
        input["maxResults"] = json!(read.max_results);
        if let Some(token) = &token {
            input["nextToken"] = json!(token);
        }
        let body = ok(router, "searchListings", &input).await;
        pages += 1;
        assert!(
            pages <= MAX_PAGES,
            "case {} maxResults={}: a walk must terminate, got {pages} pages",
            read.case,
            read.max_results
        );
        for summary in array(&body, "listingSummaries") {
            seen.push((pages, summary));
        }
        token = body
            .get("nextToken")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        if token.is_none() {
            return seen;
        }
    }
}

/// How many reviews of this listing the summary's review source reports, and the address it
/// announces them at, if any.
fn reported(summary: &Value) -> (i64, Option<String>) {
    let Some((source, source_url)) = review_source(summary) else {
        return (0, None);
    };
    let total = source
        .get("totalReviews")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    (total, source_url)
}

/// RULE, over one summary: a source reporting reviews announces this listing's own reviews
/// page on the address this process answers requests at, and a fetch of it is answered here
/// with a page restating the record the summary came from; a source reporting none announces
/// nothing.
async fn assert_announces_where_its_reviews_are_read(
    router: &MultiServiceRouter,
    case: &str,
    summary: &Value,
) {
    let (source_id, _source_name) = REVIEW_SOURCE;
    let listing_id = text(summary, "listingId");
    let (total, announced) = reported(summary);
    assert_eq!(
        announced.is_some(),
        total > 0,
        "case {case} {listing_id}: a source reporting {total} reviews must announce where they \
         are read exactly where it holds some, got {announced:?}"
    );
    let Some(announced) = announced else {
        return;
    };
    // The address is this listing's own reviews page, on this emulator's own endpoint, and a
    // `URL` of the modelled shape (`@length(1..2048)`, `@pattern ^https?://.*$`).
    assert_eq!(
        announced,
        reviews_page_url(SERVED_BASE, &listing_id, source_id),
        "case {case} {listing_id}: expected this listing's own reviews page on the address this \
         process answers requests at, got {announced:?}"
    );
    assert!(
        announced.starts_with("https://") && (1..=2048).contains(&announced.len()),
        "case {case} {listing_id}: a published address must be a URL of 1..2048 characters \
         matching ^https?://.*$, got {announced:?} ({} characters)",
        announced.len()
    );

    // And the reviews are read there: the page is served HERE and restates the record.
    let page = fetch(router, "GET", &announced).await;
    assert_eq!(
        page.status, 200,
        "case {case} {listing_id}: expected the reviews announced at {announced:?} to be read \
         here, got {} ({:?})",
        page.status,
        page.as_text()
    );
    assert!(
        page.content_type.starts_with("text/html"),
        "case {case} {listing_id}: expected a page a client can open, got content type {:?}",
        page.content_type
    );
    for stated in [listing_id.clone(), total.to_string()] {
        assert!(
            page.as_text().contains(&stated),
            "case {case} {listing_id}: expected the page to restate {stated:?} off the record, \
             got {:?}",
            page.as_text()
        );
    }
}

/// RULE: every row of a search page whose review source holds reviews of its listing announces
/// where they are read, whichever query selected it, whatever page size the client asked for
/// and whichever page it arrived on.
///
/// Rows: the table of [`reads`] — four queries at two page sizes each — over every summary of
/// every page each walk is served.
#[tokio::test]
async fn every_search_row_announces_where_its_reviews_are_read() {
    let router = router_served_at(SERVED_BASE);
    let mut announced = 0_usize;
    let mut withheld = 0_usize;
    let mut continuation_rows = 0_usize;
    for read in reads() {
        let rows = walked(&router, &read).await;
        assert!(
            !rows.is_empty(),
            "case {} maxResults={}: the query must match listings of the seeded catalog",
            read.case,
            read.max_results
        );
        for (page_number, summary) in &rows {
            let case = format!(
                "{} maxResults={} page {page_number}",
                read.case, read.max_results
            );
            assert_announces_where_its_reviews_are_read(&router, &case, summary).await;
            let (_total, url) = reported(summary);
            if url.is_some() {
                announced += 1;
            } else {
                withheld += 1;
            }
            if *page_number > 1 {
                continuation_rows += 1;
            }
        }
    }
    assert!(
        announced > 0 && withheld > 0 && continuation_rows > 0,
        "case the table: the walks must cover a row announcing where its reviews are read and a \
         row announcing none, on continuation pages as well as first ones, got {announced} \
         announced and {withheld} withheld over {continuation_rows} continuation rows"
    );
}

/// RULE: the reviews page is the RECORD's, so the read that reports one listing announces the
/// same address the search page did, and the two cannot disagree about whether the source holds
/// reviews of it.
///
/// Rows: every listing of the catalog, read back through `GetListing`.
#[tokio::test]
async fn get_listing_announces_the_same_page_the_search_row_did() {
    let router = router_served_at(SERVED_BASE);
    let page = ok(&router, "searchListings", &json!({ "maxResults": MAX_PAGE })).await;
    let summaries = array(&page, "listingSummaries");
    assert!(
        !summaries.is_empty(),
        "case setup: the seeded catalog must report listings, got {page}"
    );
    for summary in &summaries {
        let listing_id = text(summary, "listingId");
        let listing = ok(
            &router,
            "getListing",
            &json!({ "listingId": listing_id.clone() }),
        )
        .await;
        let case = format!("GetListing {listing_id}");
        assert_announces_where_its_reviews_are_read(&router, &case, &listing).await;
        assert_eq!(
            reported(&listing),
            reported(summary),
            "case {case}: the two reads report one review record, so they announce one page"
        );
    }
}

/// RULE: only the page of the reviews a source of this catalog HOLDS for a listing is served,
/// so an address naming a listing or a source no record keeps reviews for answers with no
/// record of this catalog.
///
/// Rows: a page addressed to a source this catalog has none of, one addressed to a listing it
/// does not hold, and a listing identifier no record of it is.
#[tokio::test]
async fn an_address_naming_no_held_reviews_page_is_served_nothing() {
    let router = router_served_at(SERVED_BASE);
    let page = ok(&router, "searchListings", &json!({ "maxResults": MAX_PAGE })).await;
    let summary = array(&page, "listingSummaries").remove(0);
    let listing_id = text(&summary, "listingId");

    let cases: [(&str, String); 3] = [
        (
            "a page addressed to a source this catalog has none of",
            reviews_page_url(SERVED_BASE, &listing_id, "ANOTHER_REVIEW_SOURCE"),
        ),
        (
            "a page addressed to a listing this catalog does not hold",
            reviews_page_url(SERVED_BASE, "l-no-such-listing", REVIEW_SOURCE.0),
        ),
        (
            "a listing identifier no record of this catalog is",
            reviews_page_url(
                SERVED_BASE,
                "00000000-0000-0000-0000-000000000000",
                REVIEW_SOURCE.0,
            ),
        ),
    ];
    for (case, address) in cases {
        let answered = fetch(&router, "GET", &address).await;
        assert_ne!(
            answered.status, 200,
            "case {case}: {address:?} names no reviews page this catalog holds, got {} ({:?})",
            answered.status,
            answered.as_text()
        );
        assert!(
            !answered.as_text().contains(listing_id.as_str()),
            "case {case}: an answer for {address:?} must restate no record, got {:?}",
            answered.as_text()
        );
    }

    // And the address the record DID announce is still read here, so the answers above are the
    // address naming nothing rather than the route being unreachable. The catalog holds
    // listings nobody has reviewed yet, whose summary announces no address at all, so the row
    // this is read off is the first summary of the page that announces one.
    let announced = array(&page, "listingSummaries")
        .iter()
        .find_map(|summary| reported(summary).1)
        .unwrap_or_else(|| {
            panic!("case setup: a listing whose source reports reviews announces where they are read")
        });
    let page = fetch(&router, "GET", &announced).await;
    assert_eq!(
        page.status, 200,
        "case the announced page {announced:?}: expected it to be read here, got {}",
        page.status
    );
}
