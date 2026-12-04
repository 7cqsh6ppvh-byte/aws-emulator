// SPDX-License-Identifier: CC0-1.0

//! WHICH RESOURCE the address a review source publishes identifies.
//!
//! `ReviewSourceSummary$sourceUrl` is "The URL where you can read the reviews at their source"
//! (`smithy_query(query="shape",shape="ReviewSourceSummary")`) — an address a client
//! DEREFERENCES, and one page per listing: the reviews read there are THAT listing's. So the
//! rule this suite pins is about what the address NAMES: a page a response publishes for a
//! client to dereference identifies the record it serves by the identifiers the same response
//! reports that record under — here the listing's own `listingId` and the source's `sourceId`
//! — so a client holding the address can tell whose reviews it reads and the address resolves
//! back to that listing's record. An address built from a handle no response of this service
//! hands out identifies, to its holder, no resource at all.
//!
//! [`crate::announced_reviews_pages`] pins WHETHER the member is there (a source announces the
//! page exactly where it holds reviews of the listing) and
//! [`crate::announced_address_authority`] pins WHICH AUTHORITY it is announced on. This suite
//! pins the PATH between the two: the record part of the address, over every listing of the
//! catalog, over the endpoint bases this emulator reports itself at, and over the three reads
//! that publish a review summary — a search page, the continuation page of a one-row walk, and
//! the listing read back on its own.
//!
//! Every request goes through the `MultiServiceRouter`, and each published address is fetched
//! the way a browser holding it does: anonymously, over the path alone.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_marketplacediscovery_awsmarketplacediscovery::state::{
    reviews_page_url, LISTING_REVIEWS_PLANE_SEGMENT, REVIEW_SOURCE,
};

use crate::catalog_drilldown::{array, ok, text};
use crate::listing_media_addresses::{fetch, review_source, router_served_at, ENDPOINT_BASES};

/// `SearchListingsInput$maxResults` is `@range 1..100`: the largest page a client can ask for,
/// so one call reports as much of the catalog as a page can carry.
const MAX_PAGE: u64 = 100;

/// How many pages a one-row walk may take before it is treated as non-terminating; the catalog
/// holds far fewer listings than this.
const MAX_PAGES: usize = 1_000;

/// The reserved namespace segment every plane this emulator serves at its own front door is
/// addressed under (`service_common::data_plane_addressing::EMULATOR_PATH_NAMESPACE`).
const PLANE_NAMESPACE: &str = "_aws";

/// The segment that names the collection a reviews page belongs to, as the plane's layout
/// states it (`state::listing_reviews`).
const REVIEWS_LIST_SEGMENT: &str = "reviews-list";

/// The path of an announced absolute address, which is what the segments below are read off.
fn path_of(url: &str) -> String {
    let without_scheme = url.split_once("://").map_or(url, |(_scheme, rest)| rest);
    match without_scheme.find('/') {
        Some(at) => without_scheme[at..].to_string(),
        None => "/".to_string(),
    }
}

/// RULE, over one published reviews address: its path is the reviews plane's, and the record
/// part of it is the LISTING whose reviews are read there followed by the SOURCE that keeps
/// them — each by the identifier the same response reports — followed by the authenticator this
/// process minted for that page.
fn assert_address_names_the_record(
    case: &str,
    base: &str,
    listing_id: &str,
    source_id: &str,
    url: &str,
) {
    assert_eq!(
        url,
        reviews_page_url(base, listing_id, source_id),
        "case {case}: expected the page of {listing_id:?}'s reviews at {source_id:?} published \
         on {base:?}, got {url:?}"
    );
    let path = path_of(url);
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    assert_eq!(
        segments.len(),
        6,
        "case {case}: a reviews address is the plane namespace, the plane, the collection, the \
         listing, the source and the authenticator, got {path:?}"
    );
    for (position, expected) in [
        (0, PLANE_NAMESPACE),
        (1, LISTING_REVIEWS_PLANE_SEGMENT),
        (2, REVIEWS_LIST_SEGMENT),
        (3, listing_id),
        (4, source_id),
    ] {
        assert_eq!(
            segments[position], expected,
            "case {case}: expected segment {position} of the reviews address to be {expected:?}, \
             got {path:?}"
        );
    }
    assert!(
        (1..=2048).contains(&url.len()) && url.starts_with("http"),
        "case {case}: a published address must be a URL of 1..2048 characters matching \
         ^https?://.*$, got {url:?} ({} characters)",
        url.len()
    );
}

/// RULE, over one published reviews address: a fetch of it at the authority it was announced on
/// serves THAT listing's reviews page, and nothing of the listing `other`.
async fn assert_address_serves_that_listings_page(
    router: &MultiServiceRouter,
    case: &str,
    summary: &Value,
    url: &str,
    other: &str,
) {
    let listing_id = text(summary, "listingId");
    let page = fetch(router, "GET", url).await;
    assert_eq!(
        page.status, 200,
        "case {case}: expected the reviews announced at {url:?} to be read here, got {} ({:?})",
        page.status,
        page.as_text()
    );
    assert!(
        page.content_type.starts_with("text/html"),
        "case {case}: expected a page a client can open, got content type {:?}",
        page.content_type
    );
    let served = page.as_text();
    assert!(
        served.contains(&listing_id) && served.contains(&text(summary, "listingName")),
        "case {case}: expected the page at {url:?} to restate the listing whose reviews it is \
         ({listing_id:?}), got {served:?}"
    );
    assert!(
        other.is_empty() || !served.contains(other),
        "case {case}: expected the page at {url:?} to restate no other listing, got {other:?} in \
         {served:?}"
    );
}

/// Every listing summary a one-row walk of the whole catalog is served, with the one-based
/// number of the page it arrived on — so every row after the first is reached through a
/// continuation token.
async fn one_row_pages(router: &MultiServiceRouter) -> Vec<(usize, Value)> {
    let mut seen: Vec<(usize, Value)> = Vec::new();
    let mut token: Option<String> = None;
    let mut pages = 0_usize;
    loop {
        let mut input = json!({ "maxResults": 1 });
        if let Some(token) = &token {
            input["nextToken"] = json!(token);
        }
        let body = ok(router, "searchListings", &input).await;
        pages += 1;
        assert!(
            pages <= MAX_PAGES,
            "case a one-row walk: the walk must terminate, got {pages} pages"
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

/// RULE: every reviews address a read of this catalog publishes names the listing whose reviews
/// are read there and the source that keeps them, and a fetch of it serves that listing's own
/// page.
///
/// The rows differ along what the rule generalises over: which listing the address belongs to
/// (every listing of the catalog, hand-written tier and derived tier alike), the endpoint base
/// the read was answered at ([`ENDPOINT_BASES`]: a loopback literal, a loopback name, a
/// bracketed IPv6 literal and an emulator served on no port), and which read published the
/// address (a whole search page, the continuation page of a one-row walk, and the listing read
/// back through `GetListing`).
#[tokio::test]
async fn every_published_reviews_address_names_the_listing_and_source_it_serves() {
    let (source_id, _source_name) = REVIEW_SOURCE;
    let mut covered = 0_usize;
    let mut continuation_rows = 0_usize;
    for base in ENDPOINT_BASES {
        let router = router_served_at(base);

        // A whole page of the catalog, which is the list of listings every row below is taken
        // from, and the id of another listing no address may serve the page of.
        let summaries = array(
            &ok(&router, "searchListings", &json!({ "maxResults": MAX_PAGE })).await,
            "listingSummaries",
        );
        assert!(
            summaries.len() > 1,
            "case {base:?}: the seeded catalog must report several listings, got {}",
            summaries.len()
        );

        let mut announced_addresses: Vec<String> = Vec::new();
        for (index, summary) in summaries.iter().enumerate() {
            let listing_id = text(summary, "listingId");
            let other = text(&summaries[(index + 1) % summaries.len()], "listingId");
            let case = format!("{base:?} search page {listing_id}");
            let Some((source, Some(url))) = review_source(summary) else {
                continue;
            };
            assert_address_names_the_record(
                &case,
                base,
                &listing_id,
                &text(&source, "sourceId"),
                &url,
            );
            assert_address_serves_that_listings_page(&router, &case, summary, &url, &other).await;
            announced_addresses.push(url);
            covered += 1;

            // The same record read back on its own publishes the same address: the page is the
            // RECORD's, so two reads of it cannot disagree about where it is read.
            let listing = ok(
                &router,
                "getListing",
                &json!({ "listingId": listing_id.clone() }),
            )
            .await;
            let read = review_source(&listing).and_then(|(_source, url)| url);
            assert_eq!(
                read.as_deref(),
                announced_addresses.last().map(String::as_str),
                "case {case}: GetListing must publish the same reviews address the search page \
                 did, got {read:?}"
            );
        }
        assert!(
            !announced_addresses.is_empty(),
            "case {base:?}: a listing whose source holds reviews must publish where they are \
             read"
        );
        let unique: std::collections::BTreeSet<&String> = announced_addresses.iter().collect();
        assert_eq!(
            unique.len(),
            announced_addresses.len(),
            "case {base:?}: a reviews page is one listing's, so no two listings announce one \
             address, got {announced_addresses:?}"
        );

        // And the rule holds whichever page a row arrived on: the continuation pages of a walk
        // that reports one listing at a time.
        for (page_number, summary) in one_row_pages(&router).await {
            let listing_id = text(&summary, "listingId");
            let case = format!("{base:?} one-row page {page_number} {listing_id}");
            let Some((source, Some(url))) = review_source(&summary) else {
                continue;
            };
            assert_address_names_the_record(
                &case,
                base,
                &listing_id,
                &text(&source, "sourceId"),
                &url,
            );
            assert_eq!(
                text(&source, "sourceId"),
                source_id,
                "case {case}: the review source of this catalog is the one the model declares, \
                 got {source}"
            );
            if page_number > 1 {
                continuation_rows += 1;
                assert_address_serves_that_listings_page(&router, &case, &summary, &url, "").await;
            }
            covered += 1;
        }
    }
    assert!(
        covered > 0 && continuation_rows > 0,
        "case the table: the rows must cover addresses published on continuation pages as well \
         as first ones, got {covered} addresses over {continuation_rows} continuation rows"
    );
}

/// RULE: the record part of a published reviews address is what the page served there is looked
/// up by, and the authenticator is minted over that part, so an address naming another listing
/// or another source than the one it was minted for is served nothing — a client cannot read
/// one listing's reviews at another listing's address.
///
/// The rows differ along which part of the record is substituted: another listing of this
/// catalog, a listing it does not hold, another source of `ReviewSourceId`, and a source it
/// keeps no page for.
#[tokio::test]
async fn an_address_whose_record_part_was_substituted_is_served_nothing() {
    let base = ENDPOINT_BASES[0];
    let router = router_served_at(base);
    let summaries = array(
        &ok(&router, "searchListings", &json!({ "maxResults": MAX_PAGE })).await,
        "listingSummaries",
    );
    let published: Vec<(String, String, String)> = summaries
        .iter()
        .filter_map(|summary| {
            let (_source, url) = review_source(summary)?;
            Some((
                text(summary, "listingId"),
                text(summary, "listingName"),
                url?,
            ))
        })
        .collect();
    assert!(
        published.len() > 1,
        "case setup: several listings of this catalog must publish where their reviews are read, \
         got {}",
        published.len()
    );

    let (listing_id, listing_name, url) = published[0].clone();
    let (other_listing, other_name, _other_url) = published[1].clone();
    let authenticator = url
        .rsplit('/')
        .next()
        .expect("a published address ends in its authenticator")
        .to_string();
    let plane = format!(
        "{base}/{PLANE_NAMESPACE}/{LISTING_REVIEWS_PLANE_SEGMENT}/{REVIEWS_LIST_SEGMENT}"
    );
    let (source_id, _source_name) = REVIEW_SOURCE;

    let cases: Vec<(&str, String)> = vec![
        (
            "another listing of this catalog, under this page's authenticator",
            format!("{plane}/{other_listing}/{source_id}/{authenticator}"),
        ),
        (
            "a listing this catalog does not hold",
            format!("{plane}/l-no-such-listing/{source_id}/{authenticator}"),
        ),
        (
            "another source, under this page's authenticator",
            format!("{plane}/{listing_id}/G2/{authenticator}"),
        ),
        (
            "a source this catalog keeps no page for",
            reviews_page_url(base, &listing_id, "G2"),
        ),
        (
            "a listing this catalog does not hold, addressed as this service mints it",
            reviews_page_url(base, "l-no-such-listing", source_id),
        ),
    ];
    for (case, address) in cases {
        let answered = fetch(&router, "GET", &address).await;
        assert_ne!(
            answered.status, 200,
            "case {case}: {address:?} names no reviews page this catalog publishes, got {} ({:?})",
            answered.status,
            answered.as_text()
        );
        for restated in [listing_name.as_str(), other_name.as_str()] {
            assert!(
                !answered.as_text().contains(restated),
                "case {case}: an answer for {address:?} must restate no record, got {restated:?} \
                 in {:?}",
                answered.as_text()
            );
        }
    }

    // And the address the record DID publish is still read here, so the answers above are the
    // substitution rather than the route being unreachable.
    let page = fetch(&router, "GET", &url).await;
    assert_eq!(
        page.status, 200,
        "case the published address {url:?}: expected it to be read here, got {} ({:?})",
        page.status,
        page.as_text()
    );
}
