// SPDX-License-Identifier: CC0-1.0

//! When a page of `ListDeploymentPatternVersions` hands back a continuation token, and
//! when it does not — driven over HTTP through the same router the production emulator
//! serves with (the harness in `tests/all/harness.rs`).
//!
//! The rule under test is the `@paginated` contract's second half. A page answers the
//! items the request SELECTS — the versions of the named pattern that every filter the
//! request carries holds for — bounded by `maxResults`, and `nextToken` comes back
//! EXACTLY while a further page of that same listing still holds an item:
//!
//! * a page the page scope truncated carries a token, and the page that token resumes
//!   carries at least one item, so a client that loops on the token is never handed a
//!   page with nothing on it;
//! * the page that COMPLETES a listing carries no token at all, so the loop terminates
//!   on the response that served the last item rather than one call later;
//! * a listing that selects nothing is complete on its first page: an empty page, the
//!   member present and carrying no entry, and no token — a token there would tell a
//!   client that items remain where none do, and send it round the loop again.
//!
//! The invariant is asserted over a TABLE that spans what the rule generalises over:
//! every deployment pattern of the catalogue, selections of three sizes (every version
//! the pattern publishes, a narrowed subset, and none at all), and page sizes from one
//! item at a time to past the whole selection — including the request that names no
//! page size. Which versions a filter selects is NOT asserted here (the suite in
//! `tests/all/list_deployment_pattern_versions.rs` drives that): each row reads its own
//! selection off the unbounded call and then asserts that paging it reports exactly
//! that, whatever the page size.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::deployment_update::{every_pattern, one_pattern_per_workload};
use crate::harness::{one_page, walk_page_list, Harness, Page};

/// The route the model binds `ListDeploymentPatternVersions` to.
pub(crate) const PATH: &str = "/listDeploymentPatternVersions";
/// The member a page of versions travels on.
pub(crate) const ITEMS: &str = "deploymentPatternVersions";
/// The one `DeploymentPatternVersionFilterKey` the model declares.
const UPDATE_FROM_VERSION: &str = "updateFromVersion";

/// Filter values tried for a selection that holds nothing:
/// `DeploymentPatternVersionFilterValue` is
/// `^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$`, so these are version triples inside that
/// shape. No catalogue can publish every triple, so one of them selects nothing for any
/// pattern; which one is read off the service rather than assumed.
const SPARSE_FILTER_VALUES: &[&str] = &["9999.0.0", "0.0.1", "7.7.7"];

/// A request body naming only the two required members.
pub(crate) fn list_body(workload: &str, pattern: &str) -> Value {
    json!({
        "workloadName": workload,
        "deploymentPatternName": pattern,
    })
}

/// `body` with `member` set to `value`.
pub(crate) fn with(body: &Value, member: &str, value: Value) -> Value {
    let mut object = body
        .as_object()
        .expect("a request body is an object")
        .clone();
    object.insert(member.to_string(), value);
    Value::Object(object)
}

/// One `updateFromVersion` filter over a single value.
pub(crate) fn update_from(value: &str) -> Value {
    json!([{"name": UPDATE_FROM_VERSION, "values": [value]}])
}

/// The version name one reported summary carries.
pub(crate) fn version_name(case: &str, summary: &Value) -> String {
    summary["deploymentPatternVersionName"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a reported version carries no name: {summary}"))
        .to_string()
}

/// The version names `summaries` carry, in the order they were reported.
pub(crate) fn names(case: &str, summaries: &[Value]) -> Vec<String> {
    summaries
        .iter()
        .map(|summary| version_name(case, summary))
        .collect()
}

/// One answered page as the version names it carried and the token it handed back, read
/// through the crate's one single-page read — which requires HTTP 200 and the items
/// member to be PRESENT, an empty page saying what it has to say by carrying no entry
/// rather than by leaving the member out.
async fn page_of(harness: &Harness, case: &str, body: Value) -> (Vec<String>, Option<String>) {
    let (items, token) = one_page(harness, case, PATH, body, ITEMS).await;
    (names(case, &items), token)
}

/// The invariant: a token comes back exactly while a further page holds an item.
fn assert_token_tells_the_truth(
    case: &str,
    pages: &[Page],
    page_size: Option<usize>,
    selection: &[String],
) {
    let last = pages
        .len()
        .checked_sub(1)
        .unwrap_or_else(|| panic!("case {case:?}: a listing answers at least one page"));
    for (index, page) in pages.iter().enumerate() {
        if let Some(size) = page_size {
            assert!(
                page.items.len() <= size,
                "case {case:?}: page {index} held {} items, more than the maxResults {size} it \
                 asked for: {:?}",
                page.items.len(),
                names(case, &page.items)
            );
        }
        if index == last {
            assert!(
                page.token.is_none(),
                "case {case:?}: the page that completed the listing must hand back no token, \
                 got {:?}",
                page.token
            );
            continue;
        }
        assert!(
            page.token.is_some(),
            "case {case:?}: page {index} is followed by a further page, so it must hand back a \
             token"
        );
        // A token promised an item, so the page it resumes carries one.
        assert!(
            !pages[index + 1].items.is_empty(),
            "case {case:?}: the token page {index} handed back resumed an EMPTY page, so the \
             token claimed items that do not exist"
        );
        // Nothing was held back: a page is only cut short of the selection by the page
        // scope the request named.
        if let Some(size) = page_size {
            assert_eq!(
                page.items.len(),
                size,
                "case {case:?}: page {index} handed back a token after serving {} of the {size} \
                 items it could have, items {:?}",
                page.items.len(),
                names(case, &page.items)
            );
        }
    }
    let walked: Vec<String> = pages
        .iter()
        .flat_map(|page| names(case, &page.items))
        .collect();
    assert_eq!(
        walked, selection,
        "case {case:?}: paging must report the selection {selection:?} once each, in order, got \
         {walked:?}"
    );
}

/// The filter value that selects NOTHING for `base`'s pattern, read off the service: the
/// first of [`SPARSE_FILTER_VALUES`] whose unbounded call answers an empty page.
pub(crate) async fn value_that_selects_nothing(
    harness: &Harness,
    case: &str,
    base: &Value,
) -> String {
    for value in SPARSE_FILTER_VALUES {
        let case = format!("{case} filtered from {value}");
        let (items, _) = page_of(harness, &case, with(base, "filters", update_from(value))).await;
        if items.is_empty() {
            return (*value).to_string();
        }
    }
    panic!(
        "case {case:?}: no filter value of {SPARSE_FILTER_VALUES:?} selects nothing for this \
         pattern, so this suite's empty-selection rows need a value the catalogue does not \
         publish"
    )
}

#[tokio::test]
async fn a_token_comes_back_exactly_while_a_further_page_holds_an_item() {
    let harness = Harness::new();
    // Which of the three selection sizes the table reached, so a row that stops narrowing
    // cannot leave the rule asserted over one size only.
    let mut sizes_spanned: BTreeSet<&str> = BTreeSet::new();
    for (workload, pattern) in one_pattern_per_workload(&harness).await {
        let base = list_body(&workload, &pattern);
        let case = format!("{workload}/{pattern}");
        let (published, _) = page_of(&harness, &case, base.clone()).await;
        assert!(
            published.len() > 1,
            "case {case:?}: the pattern must publish more than one version for a page scope to \
             narrow, got {published:?}"
        );
        let nothing = value_that_selects_nothing(&harness, &case, &base).await;
        // The rows: the whole published set, a set one filter narrows, and a selection
        // that holds nothing — the three sizes a page scope is applied to.
        let rows = [
            ("unfiltered", base.clone()),
            (
                "filtered from the oldest published version",
                with(
                    &base,
                    "filters",
                    update_from(published.last().expect("a published version")),
                ),
            ),
            (
                "filtered from a version the pattern does not publish",
                with(&base, "filters", update_from(&nothing)),
            ),
        ];
        for (label, body) in rows {
            let case = format!("{case}, {label}");
            // The selection itself is whatever the service reports when no page size
            // bounds it: this suite asserts how it is PAGED, not what is in it.
            let unbounded =
                walk_page_list(&harness, &case, PATH, &body, ITEMS, &[None]).await;
            let selection: Vec<String> = unbounded
                .iter()
                .flat_map(|page| names(&case, &page.items))
                .collect();
            assert_token_tells_the_truth(&case, &unbounded, None, &selection);
            sizes_spanned.insert(match selection.len() {
                0 => "none",
                count if count == published.len() => "every published version",
                _ => "a narrowed subset",
            });
            // A selection that holds nothing is complete on its first page: one call, no
            // entry, no token.
            if selection.is_empty() {
                assert_eq!(
                    unbounded.len(),
                    1,
                    "case {case:?}: a listing that selects nothing must be complete on its first \
                     page, got {} pages",
                    unbounded.len()
                );
            }
            // Page sizes the rule generalises over: one item at a time, several, exactly
            // the selection, and past it.
            let total = selection.len();
            for page_size in [1usize, 2, total.max(1), total + 1] {
                let case = format!("{case}, at maxResults {page_size}");
                let pages =
                    walk_page_list(&harness, &case, PATH, &body, ITEMS, &[Some(page_size)]).await;
                assert_token_tells_the_truth(&case, &pages, Some(page_size), &selection);
            }
        }
    }
    assert_eq!(
        sizes_spanned.len(),
        3,
        "the table must span a selection of every published version, a narrowed one and an empty \
         one, reached {sizes_spanned:?}"
    );
}

#[tokio::test]
async fn a_listing_that_selects_nothing_answers_an_empty_page_and_no_token() {
    let harness = Harness::new();
    // Every pattern of the catalogue, so the answer to "nothing selected" is the same
    // wherever the request points.
    for (workload, pattern) in every_pattern(&harness).await {
        let base = list_body(&workload, &pattern);
        let case = format!("{workload}/{pattern}");
        let nothing = value_that_selects_nothing(&harness, &case, &base).await;
        let body = with(&base, "filters", update_from(&nothing));
        // Named page size or not, the answer is the same: the member present, carrying no
        // entry, and no token to send a client round the loop again.
        for page_size in [None, Some(1usize), Some(100)] {
            let case = match page_size {
                Some(size) => format!("{case}, selecting nothing at maxResults {size}"),
                None => format!("{case}, selecting nothing"),
            };
            let request = match page_size {
                Some(size) => with(&body, "maxResults", json!(size)),
                None => body.clone(),
            };
            let (items, token) = page_of(&harness, &case, request.clone()).await;
            assert!(
                items.is_empty() && token.is_none(),
                "case {case:?}: expected an empty page and no token, got {items:?} with token \
                 {token:?}"
            );
            // A read changes nothing a later caller sees.
            let (again, token_again) = page_of(&harness, &case, request).await;
            assert!(
                again.is_empty() && token_again.is_none(),
                "case {case:?}: the same request must answer the same page, got {again:?} with \
                 token {token_again:?}"
            );
        }
    }
}
