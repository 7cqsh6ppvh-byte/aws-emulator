// SPDX-License-Identifier: CC0-1.0

//! The addresses a SEARCH PAGE publishes for a client to FETCH, read off answers delivered
//! over a real SOCKET: the hop a client that renders a result page actually takes.
//!
//! The rule under test is the addressing's, not one operation's: every member of a response
//! that carries an address a client DEREFERENCES — here `ListingSummary$logoThumbnailUrl`
//! (`@required`, "The URL of the logo thumbnail image for the listing") and
//! `ReviewSourceSummary$sourceUrl` (optional, "The URL where you can read the reviews at their
//! source") — is published on the scheme and authority the ANSWERING REQUEST ARRIVED ON, and a
//! fetch of it at the socket that answered serves THAT listing's logo image, resp. THAT
//! listing's reviews page. Which address the request arrived on is
//!
//! * the address a FRONT END states the client dialled it at, where a front end re-addressed
//!   the request to this process, over the scheme that front end states;
//! * the address the request itself states, for a client that dialled this process directly;
//! * the address this process is SERVED at, for a request stating one that cannot lead a fetch
//!   back here.
//!
//! [`crate::announced_address_authority`] pins that reading in process, over the authorities a
//! client can state, and [`crate::announced_address_over_a_socket`] pins it over a socket for
//! the pages a SaaS fulfillment option publishes and for `GetListing`'s logo. This suite adds
//! the plane neither covers over a socket, and the response a RESULT PAGE is built from: the
//! addresses of every row of a `SearchListings` page — its first page and the continuation page
//! a token leads to — so a paginating client that dereferences every tile's image and turns
//! every `sourceUrl` into a "read the reviews" link closes both round trips against a served
//! emulator rather than only against a router in the same process.

use serde_json::{json, Value};

use crate::announced_address_over_a_socket::{
    assert_announced_on, called_over_the_socket, fetched_over_the_socket, reached_as,
    served_on_a_socket, split_announced, Reached, ROWS,
};
use crate::catalog_drilldown::{array, text};
use crate::listing_media_addresses::PNG_SIGNATURE;
use crate::search_page_announced_authority::query_shapes;

/// How many summaries a page of these walks carries: more than one, so a page carries several
/// records, and small enough that one row of the table takes a bounded number of fetches.
const PAGE_SIZE: u64 = 2;

/// How many pages of each walk are read: the first page and the continuation page its token
/// leads to, which is where a paginating client's two steps are.
const PAGES: usize = 2;

/// What one walk covered: how many published logos and reviews pages it fetched, and how many
/// of its pages were reached through a continuation token.
#[derive(Debug, Default)]
struct Covered {
    logos: usize,
    reviews: usize,
    continuation_pages: usize,
}

impl Covered {
    /// Add what another walk covered.
    fn and(mut self, other: Self) -> Self {
        self.logos += other.logos;
        self.reviews += other.reviews;
        self.continuation_pages += other.continuation_pages;
        self
    }
}

/// The review sources of `summary`, each with the `sourceUrl` it publishes, if any.
fn review_sources(summary: &Value) -> Vec<(Value, Option<String>)> {
    let Some(review_summary) = summary.get("reviewSummary") else {
        return Vec::new();
    };
    array(review_summary, "reviewSourceSummaries")
        .into_iter()
        .map(|source| {
            let url = source
                .get("sourceUrl")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            (source, url)
        })
        .collect()
}

/// RULE, over one summary: its logo is published on `expected_base` and served as that
/// listing's image at the socket that answered, and every review source that publishes where
/// its reviews are read publishes it on the same base, served there as that listing's page.
async fn assert_summary_publishes_served_addresses(
    port: u16,
    case: &str,
    expected_base: &str,
    summary: &Value,
) -> Covered {
    let listing_id = text(summary, "listingId");
    let case = format!("{case} {listing_id}");
    let mut covered = Covered::default();

    let logo = text(summary, "logoThumbnailUrl");
    assert_announced_on(&case, "logoThumbnailUrl", expected_base, &logo);
    let (authority, path) = split_announced(&logo);
    let image = fetched_over_the_socket(port, &path, &authority).await;
    assert_eq!(
        image.status, 200,
        "case {case}: expected the logo published at {logo:?} to be served at the socket that \
         answered, got {} ({:?})",
        image.status,
        image.as_text()
    );
    assert!(
        image.body.starts_with(&PNG_SIGNATURE),
        "case {case}: expected PNG bytes at {logo:?}, got {} bytes starting {:?}",
        image.body.len(),
        image.body.iter().take(8).collect::<Vec<_>>()
    );
    covered.logos += 1;

    for (source, url) in review_sources(summary) {
        let source_id = text(&source, "sourceId");
        let Some(url) = url else {
            continue;
        };
        assert_announced_on(&case, "sourceUrl", expected_base, &url);
        let (authority, path) = split_announced(&url);
        let page = fetched_over_the_socket(port, &path, &authority).await;
        assert_eq!(
            page.status, 200,
            "case {case} {source_id}: expected the reviews published at {url:?} to be read at \
             the socket that answered, got {} ({:?})",
            page.status,
            page.as_text()
        );
        assert!(
            page.as_text().contains(listing_id.as_str()),
            "case {case} {source_id}: expected the page at {url:?} to restate the listing whose \
             reviews it is, got {:?}",
            page.as_text()
        );
        covered.reviews += 1;
    }
    covered
}

/// Walk `query` over its first page and the continuation page its token leads to, as a client
/// that reached this socket the way `row` does, asserting the rule on every address every row
/// of every page publishes.
async fn assert_walk_publishes_served_addresses(
    port: u16,
    host: &str,
    row: &Reached,
    expected_base: &str,
    query_case: &str,
    query: &Value,
) -> Covered {
    let mut covered = Covered::default();
    let mut token: Option<String> = None;
    for page_number in 1..=PAGES {
        let case = format!("{} {query_case} page {page_number}", row.case);
        let mut input = query.clone();
        input["maxResults"] = json!(PAGE_SIZE);
        if let Some(token) = &token {
            input["nextToken"] = json!(token);
        }
        let body =
            called_over_the_socket(port, &case, host, row.stated, "searchListings", &input).await;
        let summaries = array(&body, "listingSummaries");
        assert!(
            !summaries.is_empty(),
            "case {case}: a page of this query's match set must carry summaries, got {body}"
        );
        if page_number > 1 {
            covered.continuation_pages += 1;
        }
        for summary in &summaries {
            let summarised =
                assert_summary_publishes_served_addresses(port, &case, expected_base, summary)
                    .await;
            covered = covered.and(summarised);
        }
        token = body
            .get("nextToken")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        if token.is_none() {
            break;
        }
    }
    covered
}

/// RULE, end to end over a socket: every address a search page publishes is on the address the
/// answering request arrived on, and the resource it names is served at the socket that
/// answered — the logo as the image of that listing's media record, the reviews page as that
/// listing's own.
///
/// One served emulator, every row of [`ROWS`] — a client that dialled this socket by address
/// and by its loopback name, one that resolves an AWS endpoint host, and four requests a front
/// end re-addressed here stating the address the client dialled (with its port, with the port
/// stated separately, with the scheme, and an address that cannot lead back here) — crossed
/// with every shape of query [`query_shapes`] builds (the default page, a page refined by a
/// facet the service itself offers, a keyword page and the first page of a paginated walk),
/// each walked over its first page and a continuation page.
#[tokio::test(flavor = "multi_thread")]
async fn every_row_of_a_search_page_publishes_addresses_this_socket_serves() {
    let (port, served, router) = served_on_a_socket().await;
    // Which facet value a refined query names is a property of the catalog rather than of a
    // row, so the shapes are built once, off the service's own `SearchFacets`.
    let shapes = query_shapes(&router).await;

    let mut covered = Covered::default();
    for row in ROWS {
        let (host, expected_base) = reached_as(row, port, &served);
        for (query_case, query) in &shapes {
            let walked = assert_walk_publishes_served_addresses(
                port,
                &host,
                row,
                &expected_base,
                query_case,
                query,
            )
            .await;
            covered = covered.and(walked);
        }
    }

    assert!(
        covered.logos >= ROWS.len()
            && covered.reviews >= ROWS.len()
            && covered.continuation_pages > 0,
        "case setup: every row must have fetched a logo and a reviews page it published, over a \
         continuation page as well as a first one, got {covered:?} over {} rows",
        ROWS.len()
    );
}
