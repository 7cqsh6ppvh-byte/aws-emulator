// SPDX-License-Identifier: CC0-1.0

//! The page walk this crate's suites drive a paginated read with, in one place.
//!
//! Every paginated read of this service resolves its page size through one
//! helper (`state::page_limit`) and cuts its pages with one token codec
//! (`state::encode_page_token`), so what a caller observes of a walk is one
//! rule: pages of at most the size asked for, none of them empty while entries
//! remain, a `nextToken` carried exactly while they do, and the pages
//! concatenating to the whole sequence exactly once. This module is that
//! observation, written once and handed the data that differs per read — the
//! operation, the member its page is carried in, what names one entry of it,
//! and the bounds of its own `maxResults` — so a suite about one read's paging
//! states its seeding and its expectations, not the walk.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, error_code};

/// A ceiling on the pages one walk may take, so a walk that fails to make
/// progress fails the test instead of running forever.
pub(crate) const MAX_PAGES: usize = 32;

/// One paginated read, as the wire sees it: where its page is carried, what
/// names one entry of that page, and the sizes its own `maxResults` range
/// admits.
pub(crate) struct Read {
    pub(crate) operation: &'static str,
    /// The response member the page is carried in.
    pub(crate) page_member: &'static str,
    /// The member paths (dot-separated) that together name one entry of the
    /// page; empty where the page is a list of plain strings.
    pub(crate) identity: &'static [&'static str],
    /// The page sizes to walk at, ascending, the last being the `range` maximum
    /// of this read's `maxResults` member. Every one is inside that range,
    /// because a size outside it is refused at the request boundary before the
    /// handler resolves a size at all — which is what
    /// [`assert_the_page_size_rule`] asserts of the size one past the last.
    ///
    /// Source: `smithy_query(query="operation", operation="<the read>")` —
    /// `maxResults` carries `range {min, max}` for each.
    pub(crate) page_sizes: &'static [i64],
}

/// What one entry of a page is named by: the values of the read's identity
/// members, or the entry itself where the page is a list of plain strings.
fn identity_of(entry: &Value, read: &Read) -> String {
    if read.identity.is_empty() {
        return entry.as_str().unwrap_or_default().to_string();
    }
    read.identity
        .iter()
        .map(|path| {
            let mut value = entry;
            for member in path.split('.') {
                value = &value[member];
            }
            match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            }
        })
        .collect::<Vec<String>>()
        .join("|")
}

/// The entries one answer reports, in the order it reported them.
fn page_of(body: &Value, read: &Read, case: &str) -> Vec<String> {
    body.get(read.page_member)
        .and_then(Value::as_array)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the page in {:?}, got {body}",
                read.page_member
            )
        })
        .iter()
        .map(|entry| identity_of(entry, read))
        .collect()
}

/// Drive `read` over the wire for `request`, whose sequence holds `stored`
/// entries, and assert the page-size rule on what it answers: a request naming
/// no size answers one page the documented default admits every stored entry
/// on; a request naming any size the modelled range admits answers pages of
/// exactly that size while entries remain — never an empty page while entries
/// remain, and never more entries than the size asked for — which together are
/// every stored entry exactly once, in one order; and a size one past the
/// range's maximum is refused at the request boundary, which is why no walk
/// above names one.
pub(crate) async fn assert_the_page_size_rule(
    router: &MultiServiceRouter,
    read: &Read,
    request: &Value,
    stored: usize,
) {
    let case = format!("{} with no maxResults", read.operation);
    let (status, body) = call(router, read.operation, request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} {body}"
    );
    let expected = page_of(&body, read, &case);
    assert_eq!(
        expected.len(),
        stored,
        "case {case:?}: the documented default page admits every one of {stored} stored entries, got {expected:?}"
    );
    let token = body["nextToken"].as_str();
    assert!(
        token.is_none(),
        "case {case:?}: no entries remain past the default page, so no nextToken is carried, got {token:?}"
    );

    for &page_size in read.page_sizes {
        let cap = usize::try_from(page_size).expect("a modelled page size is positive");
        let case = format!("{} with maxResults {page_size}", read.operation);
        let mut walked: Vec<String> = Vec::new();
        let mut paged = request.clone();
        paged["maxResults"] = json!(page_size);
        for taken in 0..MAX_PAGES {
            let (status, body) = call(router, read.operation, &paged).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 on page {taken}, got {status} {body}"
            );
            let page = page_of(&body, read, &case);
            let remaining = expected.len() - walked.len();
            assert_eq!(
                page.len(),
                remaining.min(cap),
                "case {case:?}: page {taken} carries every remaining entry up to {cap} of {remaining}, got {page:?}"
            );
            walked.extend(page);
            let token = body["nextToken"].as_str().map(str::to_string);
            assert_eq!(
                token.is_some(),
                walked.len() < expected.len(),
                "case {case:?}: a nextToken is carried exactly when entries remain past page {taken}, got {token:?}"
            );
            match token {
                Some(token) => paged["nextToken"] = json!(token),
                None => break,
            }
            assert!(
                taken + 1 < MAX_PAGES,
                "case {case:?}: the walk must terminate, got {MAX_PAGES} pages of {walked:?}"
            );
        }
        assert_eq!(
            walked, expected,
            "case {case:?}: expected every stored entry exactly once, in the order the default page reported them, got {walked:?}"
        );
    }

    // One past the `range` maximum of this read's own `maxResults`: the request
    // boundary refuses it, so the sizes walked above are every size a handler
    // ever resolves one from.
    let past_the_maximum = read
        .page_sizes
        .last()
        .expect("a paginated read is walked at at least one size")
        + 1;
    let case = format!("{} with maxResults {past_the_maximum}", read.operation);
    let mut refused = request.clone();
    refused["maxResults"] = json!(past_the_maximum);
    let (status, body) = call(router, read.operation, &refused).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 for a size past the modelled maximum, got {status} {body}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case {case:?}: expected a ValidationException, got {body}"
    );
}
