// SPDX-License-Identifier: CC0-1.0

//! WHICH collection a page of `ListDeploymentPatternVersions` is cut out of — driven over
//! HTTP through the same router the production emulator serves with (the harness in
//! `tests/all/harness.rs`).
//!
//! The rule under test comes from the model's resource graph rather than from one
//! response: `smithy_query(query="shape", shape="WorkloadDeploymentPattern,
//! DeploymentPatternVersion")` shows `WorkloadDeploymentPattern` (identifiers
//! `workloadName`, `deploymentPatternName`) declaring `resources`
//! `["DeploymentPatternVersion"]`, and `DeploymentPatternVersion` (identifiers
//! `workloadName`, `deploymentPatternName`, `deploymentPatternVersionName`) declaring
//! `read` `GetDeploymentPatternVersion` and `list` `ListDeploymentPatternVersions`. A
//! nested resource's list enumerates the resources of the ONE parent its ancestor
//! identifiers name, so the collection a page is cut out of is the named pattern's version
//! line — not the catalogue's versions at large — and `@paginated`'s `pageSize`
//! (`maxResults`) bounds how many items OF THAT collection one page reports. What a client
//! can check, and what this suite asserts over every `(workload, pattern)` pair the
//! catalogue holds crossed with several page sizes:
//!
//! * the number of calls a listing takes is ceil(versions / maxResults) for THAT pattern's
//!   line, so a page is never cut out of a wider collection (which would answer a page
//!   short of the items it asked for, or none at all, while entries of other patterns were
//!   passed over);
//! * every entry of every page carries the workload and the pattern the request named, and
//!   a filter narrows that same line — several patterns publish the same version NAMES, so
//!   the pair is what tells two versions apart;
//! * the three identifiers of each listed version route to it through the model's `read`.
//!
//! `tests/all/list_deployment_pattern_version_page_scope.rs` asserts WHEN a token comes
//! back; what belongs here is the collection the page scope is applied to.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::deployment_pattern_versions::get_version;
use crate::deployment_update::every_pattern;
use crate::harness::{one_page, walk_page_list, Harness};
use crate::list_deployment_pattern_version_page_scope::{
    list_body, names, update_from, value_that_selects_nothing, version_name, with, ITEMS, PATH,
};

/// `MaxWorkloadResults` is `@range(min: 1, max: 100)`, so this is the largest page the
/// shape allows — enough to hold any pattern's version line whole.
const WHOLE_LINE: usize = 100;

/// The members `DeploymentPatternVersionDataSummary` declares that identify the resource
/// (`smithy_query(query="shape", shape="DeploymentPatternVersionDataSummary")`), in the
/// order the resource's identifiers name them.
const IDENTIFYING_MEMBERS: &[&str] = &[
    "workloadName",
    "deploymentPatternName",
    "deploymentPatternVersionName",
];

/// How many calls a listing over `total` items takes at `page_size`.
fn calls(total: usize, page_size: usize) -> usize {
    total.div_ceil(page_size).max(1)
}

#[tokio::test]
async fn every_page_is_cut_out_of_the_named_patterns_version_line() {
    let harness = Harness::new();
    // One row per (workload, pattern) pair the catalogue holds, so the rule is asserted
    // wherever in the catalogue the request points — including the pairs whose versions
    // the catalogue publishes last.
    for (workload, pattern) in every_pattern(&harness).await {
        let base = list_body(&workload, &pattern);
        let case = format!("{workload}/{pattern}");
        let (line, token) = one_page(&harness, &case, PATH, base.clone(), ITEMS).await;
        assert!(
            !line.is_empty() && token.is_none(),
            "case {case:?}: a pattern's whole version line fits one default page, got {} items \
             with token {token:?}",
            line.len()
        );
        let published = names(&case, &line);
        assert!(
            published.len() > 1,
            "case {case:?}: the pattern must publish more than one version for a page size to \
             bound the line, got {published:?}"
        );

        // Page sizes the rule generalises over: one item a call, a few, the whole line
        // and the shape's ceiling.
        for page_size in [1usize, 2, published.len(), WHOLE_LINE] {
            let case = format!("{case} at maxResults {page_size}");
            let pages =
                walk_page_list(&harness, &case, PATH, &base, ITEMS, &[Some(page_size)]).await;
            // The collection is THIS pattern's line, so the call count is decided by that
            // line and the page size — not by how many versions the catalogue holds.
            assert_eq!(
                pages.len(),
                calls(published.len(), page_size),
                "case {case:?}: a listing of {} versions at {page_size} a page takes {} calls, \
                 got {}",
                published.len(),
                calls(published.len(), page_size),
                pages.len()
            );
            let reported: Vec<Value> = pages.into_iter().flat_map(|page| page.items).collect();
            let walked = names(&case, &reported);
            assert_eq!(
                walked, published,
                "case {case:?}: paging must report the pattern's own line once each, in order, \
                 got {walked:?}"
            );
            // Every entry is a version OF THE PAIR the request named.
            for summary in &reported {
                assert_eq!(
                    (
                        summary["workloadName"].as_str(),
                        summary["deploymentPatternName"].as_str()
                    ),
                    (Some(workload.as_str()), Some(pattern.as_str())),
                    "case {case:?}: a page carried an entry of another pattern: {summary}"
                );
            }
        }

        // A filter narrows the line it is applied to and nothing else: the narrowed
        // selection is a subset of this pattern's own versions.
        let nothing = value_that_selects_nothing(&harness, &case, &base).await;
        for (label, value) in [
            (
                "the oldest published version",
                published.last().cloned().expect("a published version"),
            ),
            ("a version the pattern does not publish", nothing),
        ] {
            let case = format!("{case}, filtered from {label}");
            let body = with(&base, "filters", update_from(&value));
            let (selected, _) = one_page(&harness, &case, PATH, body, ITEMS).await;
            for summary in &selected {
                let name = version_name(&case, summary);
                assert!(
                    published.contains(&name),
                    "case {case:?}: the filter reported {name:?}, which this pattern does not \
                     publish: {summary}"
                );
            }
        }
    }
}

#[tokio::test]
async fn each_listed_versions_identifiers_route_to_it_through_the_models_read() {
    let harness = Harness::new();
    // Which patterns publish each version NAME, so the rows below reach the names several
    // patterns share — the case a collection pooled across patterns, or a cursor built
    // without the pair, would get wrong.
    let mut holders: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (workload, pattern) in every_pattern(&harness).await {
        let case = format!("{workload}/{pattern}");
        let (line, _) = one_page(&harness, &case, PATH, list_body(&workload, &pattern), ITEMS).await;
        for summary in &line {
            let name = version_name(&case, summary);
            let case = format!("{case}@{name}");
            // The listing reports each member the resource is identified by, as the
            // request's own identifiers — nothing is reported as a version of some other
            // pattern, and nothing is left for the client to infer.
            for member in IDENTIFYING_MEMBERS {
                assert!(
                    summary[*member].is_string(),
                    "case {case:?}: a listed version must report {member}, got {summary}"
                );
            }
            // Those three identifiers are what the model's `read` takes, and they route
            // to the version the listing reported: the two views are one record. (Both
            // are projected from one place in the crate, so what this row exercises is
            // the ROUTING of the identifiers, not agreement between two independent
            // readers.)
            let read = get_version(&harness, &case, &workload, &pattern, &name).await;
            assert_eq!(
                summary, &read,
                "case {case:?}: the identifiers must read back the version the listing \
                 reported, got {read}"
            );
            holders
                .entry(name)
                .or_default()
                .insert(format!("{workload}/{pattern}"));
        }
    }
    // The catalogue publishes at least one version name under several patterns, so the
    // rows above really did exercise a name that identifies nothing on its own.
    let shared = holders
        .values()
        .filter(|holders| holders.len() > 1)
        .count();
    assert!(
        shared > 0,
        "the catalogue must publish one version name under several patterns for this rule to \
         have a row, got {holders:?}"
    );
}
