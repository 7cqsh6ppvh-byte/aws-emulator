// SPDX-License-Identifier: CC0-1.0

//! Whether a review summary announces WHERE its reviews are read, over the WHOLE catalog.
//!
//! `ReviewSourceSummary$sourceUrl` is OPTIONAL — "The URL where you can read the reviews at
//! their source" — while `sourceName`, `sourceId`, `averageRating` and `totalReviews` are
//! `@required` (`smithy_query(query="shape",shape="ReviewSourceSummary")`). An address a client
//! DEREFERENCES is published only where there is something to dereference, so the rule is: an
//! entry announces a `sourceUrl` exactly where the source it names keeps a page of THAT
//! listing's reviews — the source this origin answers for, holding at least one review of the
//! listing — and the member is ABSENT otherwise, which is what tells a client rendering a
//! result tile to render no "read the reviews" link.
//!
//! Both sides of that rule have to be REACHABLE through the API: a catalog whose every listing
//! were one its review source holds reviews of could never answer the absent member, however
//! the rule reads, so a client that handles it would never meet it. The catalog therefore holds
//! listings nobody has reviewed yet beside its reviewed ones, and this suite walks EVERY page
//! of EVERY listing to pin that both kinds are answered and that each kind follows the rule:
//! where the member is present, the address is that listing's own page on the base the answer
//! was announced on and the page is read HERE; where it is absent, nothing is served at the
//! address it would have had.
//!
//! [`crate::announced_reviews_pages`] pins the same rule over the queries and page shapes a
//! client reads the catalog through, [`crate::review_source_entries_announce_served_pages`] over
//! every entry of a summary, and [`crate::search_page_published_addresses_over_a_socket`] over a
//! real socket. This suite adds what none of them covers: the rule over the catalog ENTIRE —
//! every listing of every page — and the requirement that the catalog answer an unreviewed
//! listing at all.
//!
//! Every request goes through the `MultiServiceRouter`, so the protocol, the routing table and
//! the handlers are exercised end to end, and each address is fetched the way a browser holding
//! it does: anonymously, over the path alone.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_marketplacediscovery_awsmarketplacediscovery::state::{
    review_source_name, reviews_page_url, serves_the_reviews_of, REVIEW_SOURCE,
};

use crate::catalog_drilldown::{array, ok, text};
use crate::listing_media_addresses::{fetch, router_served_at};

/// The base this emulator is served at for the walks below, which is the address the pages it
/// serves are announced on for a request that reached it there.
const SERVED_BASE: &str = "https://127.0.0.1:9297";

/// The page size the catalog is walked at: smaller than the match set, so the walk crosses page
/// boundaries, and large enough that the whole catalog takes a bounded number of calls.
const PAGE_SIZE: u64 = 25;

/// How many pages a walk may take before it is treated as non-terminating; the catalog holds
/// far fewer listings than this.
const MAX_PAGES: usize = 1_000;

/// How many listings of each kind the round trips below are taken over: enough that several
/// records of each kind are dereferenced, bounded so the suite's call count stays small.
const FETCHED_PER_KIND: usize = 4;

/// One entry of a listing's review summary, as a response states it.
#[derive(Debug, Clone)]
struct Entry {
    /// `sourceId`: which source reports this entry.
    source_id: String,
    /// `sourceName`: the name the model states for that source.
    source_name: String,
    /// `totalReviews`: how many reviews of the listing the source holds.
    total_reviews: i64,
    /// `sourceUrl`, where the entry announces one at all.
    source_url: Option<String>,
}

/// The review-summary entries of `body`, which is a listing summary or a `GetListing` answer.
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

/// Every listing summary the catalog reports, in the order the walk met them, read over as many
/// pages as `SearchListings` serves at [`PAGE_SIZE`].
async fn whole_catalog(router: &MultiServiceRouter) -> Vec<Value> {
    let mut seen: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    let mut pages = 0_usize;
    loop {
        let mut input = json!({ "maxResults": PAGE_SIZE });
        if let Some(token) = &token {
            input["nextToken"] = json!(token);
        }
        let body = ok(router, "searchListings", &input).await;
        pages += 1;
        assert!(
            pages <= MAX_PAGES,
            "case the catalog walk: a walk must terminate, got {pages} pages"
        );
        seen.extend(array(&body, "listingSummaries"));
        token = body
            .get("nextToken")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        if token.is_none() {
            break;
        }
    }
    assert!(
        pages > 1 && !seen.is_empty(),
        "case the catalog walk: the seeded catalog must report more listings than one page of \
         {PAGE_SIZE} carries, got {} listings over {pages} pages",
        seen.len()
    );
    seen
}

/// RULE, over one entry: it names a source the model declares by both of the names the model
/// states for it, and announces where its reviews are read exactly where that source keeps a
/// page of this listing's reviews — this origin's own source, holding at least one of them —
/// and that address is this listing's own page on `base`.
fn assert_entry_follows_the_rule(case: &str, base: &str, listing_id: &str, entry: &Entry) -> bool {
    let case = format!("{case} {listing_id} {}", entry.source_id);
    assert_eq!(
        review_source_name(&entry.source_id),
        Some(entry.source_name.as_str()),
        "case {case}: an entry names its source by the name the model states for it, got {:?} \
         for {:?}",
        entry.source_name,
        entry.source_id
    );
    assert!(
        entry.total_reviews >= 0,
        "case {case}: totalReviews is a non-negative count, got {}",
        entry.total_reviews
    );

    let announces = serves_the_reviews_of(&entry.source_id) && entry.total_reviews > 0;
    let expected = announces.then(|| reviews_page_url(base, listing_id, &entry.source_id));
    assert_eq!(
        entry.source_url, expected,
        "case {case}: a source holding {} reviews of this listing announces where they are read \
         exactly where this origin keeps that page, expected {expected:?}, got {:?}",
        entry.total_reviews, entry.source_url
    );
    if let Some(announced) = &entry.source_url {
        assert!(
            announced.starts_with("https://") && (1..=2048).contains(&announced.len()),
            "case {case}: a published address is a URL of 1..2048 characters matching \
             ^https?://.*$, got {announced:?} ({} characters)",
            announced.len()
        );
    }
    announces
}

/// RULE, over one entry, end to end: the page an announcing entry names is read HERE and
/// restates the record the entry came from; nothing is served at the address an entry that
/// announces none would have had.
async fn assert_entry_round_trips(
    router: &MultiServiceRouter,
    case: &str,
    base: &str,
    listing_id: &str,
    entry: &Entry,
) {
    let case = format!("{case} {listing_id} {}", entry.source_id);
    // The address this entry's reviews would be read at, whether or not it announces one.
    let would_be = reviews_page_url(base, listing_id, &entry.source_id);
    let answered = fetch(router, "GET", &would_be).await;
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

/// RULE: over the catalog ENTIRE, every review-summary entry announces where its reviews are
/// read exactly where this origin keeps that page, and both sides of that rule are answered —
/// the catalog holds listings its review source holds reviews of and listings nobody has
/// reviewed yet, so a client meets an entry that announces a page and one that announces none.
///
/// Rows: every listing of every page of a walk over the whole catalog, crossed with every entry
/// of its summary — so the table spans what the rule generalises over: the source an entry names
/// (the one this origin answers for and each outside source the model declares), how many
/// reviews it reports (many, few, none at all) and how many sources one listing's reviews are
/// aggregated from.
#[tokio::test]
async fn every_listing_of_the_catalog_announces_a_page_exactly_where_one_is_kept() {
    let router = router_served_at(SERVED_BASE);
    let summaries = whole_catalog(&router).await;

    let (mut announcing, mut silent, mut unreviewed_here) = (0_usize, 0_usize, 0_usize);
    let mut fetched_announcing = 0_usize;
    let mut fetched_silent = 0_usize;
    for summary in &summaries {
        let listing_id = text(summary, "listingId");
        let entries = entries(summary);
        assert!(
            !entries.is_empty(),
            "case the catalog walk {listing_id}: a review summary states what each source \
             reporting about the listing holds, got none"
        );
        for entry in &entries {
            let announces =
                assert_entry_follows_the_rule("the catalog walk", SERVED_BASE, &listing_id, entry);
            if announces {
                announcing += 1;
            } else {
                silent += 1;
            }
            if serves_the_reviews_of(&entry.source_id) && entry.total_reviews == 0 {
                unreviewed_here += 1;
            }
            // The round trips take a bounded number of records of each kind: the rule above is
            // asserted over every entry, and dereferencing every one of them would make the
            // suite's call count the catalog's size.
            let fetch_this = if announces {
                fetched_announcing < FETCHED_PER_KIND
            } else {
                fetched_silent < FETCHED_PER_KIND
            };
            if fetch_this {
                assert_entry_round_trips(
                    &router,
                    "the catalog walk",
                    SERVED_BASE,
                    &listing_id,
                    entry,
                )
                .await;
                if announces {
                    fetched_announcing += 1;
                } else {
                    fetched_silent += 1;
                }
            }
        }
    }

    assert!(
        announcing > 0 && silent > 0 && unreviewed_here > 0,
        "case the catalog: the catalog must answer an entry that announces where its reviews are \
         read, one that announces none, and a listing the source this origin answers for holds \
         no reviews of, got {announcing} announcing, {silent} silent and {unreviewed_here} \
         unreviewed here over {} listings",
        summaries.len()
    );
    assert!(
        fetched_announcing > 0 && fetched_silent > 0,
        "case the catalog: the round trips must cover both kinds, got {fetched_announcing} \
         announced pages and {fetched_silent} addresses that serve nothing"
    );
}

/// RULE: the review summary is the RECORD's, so the read that reports ONE listing states the
/// entries the search row did and announces the same addresses — a listing nobody has reviewed
/// yet announcing none through either operation.
///
/// Rows: the first [`FETCHED_PER_KIND`] listings of each kind the catalog walk met — reviewed by
/// the source this origin answers for, and not reviewed at all — read back through `GetListing`.
#[tokio::test]
async fn get_listing_states_the_entries_the_search_row_did() {
    let router = router_served_at(SERVED_BASE);
    let summaries = whole_catalog(&router).await;
    let (source_id, _source_name) = REVIEW_SOURCE;

    let mut sampled: Vec<(&'static str, &Value)> = Vec::new();
    for kind in ["reviewed here", "unreviewed here"] {
        let wanted_reviews = kind == "reviewed here";
        sampled.extend(
            summaries
                .iter()
                .filter(|summary| {
                    entries(summary).iter().any(|entry| {
                        entry.source_id == source_id && (entry.total_reviews > 0) == wanted_reviews
                    })
                })
                .take(FETCHED_PER_KIND)
                .map(|summary| (kind, summary)),
        );
    }
    assert!(
        sampled.len() > FETCHED_PER_KIND,
        "case the sample: the catalog must report listings of both kinds — reviewed by the source \
         this origin answers for and not reviewed at all — got {} sampled of {} listings",
        sampled.len(),
        summaries.len()
    );

    for (kind, summary) in sampled {
        let listing_id = text(summary, "listingId");
        let listing = ok(
            &router,
            "getListing",
            &json!({ "listingId": listing_id.clone() }),
        )
        .await;
        let case = format!("GetListing {kind}");
        let (read, searched) = (entries(&listing), entries(summary));
        assert_eq!(
            read.len(),
            searched.len(),
            "case {case} {listing_id}: the two reads report one review record, got {read:?} and \
             {searched:?}"
        );
        for (read, searched) in read.iter().zip(searched.iter()) {
            assert_eq!(
                (&read.source_id, read.total_reviews, &read.source_url),
                (
                    &searched.source_id,
                    searched.total_reviews,
                    &searched.source_url
                ),
                "case {case} {listing_id}: the two reads state one entry per source, got {read:?} \
                 and {searched:?}"
            );
            assert_entry_follows_the_rule(&case, SERVED_BASE, &listing_id, read);
            assert_entry_round_trips(&router, &case, SERVED_BASE, &listing_id, read).await;
        }
    }
}
