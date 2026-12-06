// SPDX-License-Identifier: CC0-1.0

//! One call's pass over a deployment pattern's version line, and what the continuation it
//! hands back is good for — driven over HTTP through the same router the production
//! emulator serves with (the harness in `tests/all/harness.rs`).
//!
//! The rule under test. `nextToken` is an OPAQUE continuation naming the position one
//! pass of the listing reached, and `maxResults` bounds the NEXT pass rather than being
//! part of that position: the two are separate members of the request, and `@paginated`
//! (`inputToken`/`outputToken` `nextToken`, `pageSize` `maxResults`) lets a client choose
//! a different page size on every call. So:
//!
//! * a walk that names a different `maxResults` on every call still reports the versions
//!   the request selects, once each, in catalogue order, and every continuation it is
//!   handed fits `NextToken` (`@length(min: 1, max: 2048)`);
//! * the continuations one walk hands back are each its own, and the same walk run again
//!   hands back the same ones — a listing is a read, so nothing it reports depends on a
//!   previous call having happened.
//!
//! The rows span one pattern of every catalogue entry, crossed with page-size sequences
//! that grow, shrink and alternate — including the call that names no page size at all.
//! `tests/all/list_deployment_pattern_version_page_scope.rs` asserts WHEN a token comes
//! back and `tests/all/list_deployment_pattern_version_collection.rs` which collection it
//! walks; what belongs here is the continuation itself.

use std::collections::BTreeSet;

use crate::deployment_update::one_pattern_per_workload;
use crate::harness::{one_page, walk_page_list, Harness};
use crate::list_deployment_pattern_version_page_scope::{list_body, names, ITEMS, PATH};

/// `NextToken` is `@length(min: 1, max: 2048)`.
const TOKEN_LENGTH: std::ops::RangeInclusive<usize> = 1..=2048;

/// The page sizes a walk names, one per call, repeated until the listing ends. `None`
/// names no page size at all.
const PAGE_SIZE_SEQUENCES: &[&[Option<usize>]] = &[
    // Growing, shrinking, alternating, and a sequence that ends in the unbounded call.
    &[Some(1), Some(2), Some(4)],
    &[Some(4), Some(2), Some(1)],
    &[Some(1), Some(3), Some(1), Some(100)],
    &[Some(1), None],
];

#[tokio::test]
async fn a_continuation_resumes_the_listing_whatever_page_size_the_next_call_names() {
    let harness = Harness::new();
    for (workload, pattern) in one_pattern_per_workload(&harness).await {
        let base = list_body(&workload, &pattern);
        let case = format!("{workload}/{pattern}");
        // The line this pattern publishes, read off the call that names no page size —
        // this suite asserts how a continuation reports it, not what is in it.
        let (line, _) = one_page(&harness, &case, PATH, base.clone(), ITEMS).await;
        let published = names(&case, &line);
        assert!(
            published.len() > 1,
            "case {case:?}: the pattern must publish more than one version for a walk to resume, \
             got {published:?}"
        );
        for sizes in PAGE_SIZE_SEQUENCES {
            let case = format!("{case}, paged at {sizes:?}");
            let pages = walk_page_list(&harness, &case, PATH, &base, ITEMS, sizes).await;
            let reported: Vec<String> = pages
                .iter()
                .flat_map(|page| names(&case, &page.items))
                .collect();
            assert_eq!(
                reported, published,
                "case {case:?}: a walk that changes page size must still report {published:?} \
                 once each, in order, got {reported:?}"
            );
            // Every continuation is usable as the next request's nextToken, and each call
            // that promised more handed back its own position.
            let tokens: Vec<String> = pages.iter().filter_map(|page| page.token.clone()).collect();
            for (index, issued) in tokens.iter().enumerate() {
                assert!(
                    TOKEN_LENGTH.contains(&issued.len()),
                    "case {case:?}: continuation {index} must fit NextToken, got {} characters",
                    issued.len()
                );
            }
            let distinct: BTreeSet<&String> = tokens.iter().collect();
            assert_eq!(
                distinct.len(),
                tokens.len(),
                "case {case:?}: each call must hand back its own continuation, got {} distinct \
                 of {}",
                distinct.len(),
                tokens.len()
            );
            // A listing is a read: running the same walk again reports the same versions
            // and the same continuations.
            let again = walk_page_list(&harness, &case, PATH, &base, ITEMS, sizes).await;
            let reported_again: Vec<String> = again
                .iter()
                .flat_map(|page| names(&case, &page.items))
                .collect();
            let tokens_again: Vec<String> =
                again.iter().filter_map(|page| page.token.clone()).collect();
            assert_eq!(
                (reported_again, tokens_again),
                (reported, tokens),
                "case {case:?}: the same listing must answer the same versions and the same \
                 continuations"
            );
        }
    }
}
