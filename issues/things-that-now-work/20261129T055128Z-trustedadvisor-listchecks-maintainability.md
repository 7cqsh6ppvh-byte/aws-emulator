Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 9abeaa4bce3f1711f44e3003477813dc19d8241c

# ListChecks hand-rolls the pillar/awsService/source filter tests the crate's shared recommendation-filter predicate already states

_Filed: 2026-11-29T05:51:28Z_
_Operation: ListChecks | Class: maintainability_

> _Note: this issue was identified against the code base at commit `9abeaa4bce3f1711f44e3003477813dc19d8241c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states as a design rule that a filter modelled identically on more than one operation is selected with ONE predicate, so the copies cannot drift. `crate::state::RecommendationFilters::keeps` is that predicate for the recommendation listings, and it states three tests that `ListChecks` models identically over the same member names: `pillar` as a MEMBERSHIP test over the entry's `pillars` list, `awsService` as a membership test over its `aws_services` list, and `source` as an EQUALITY test on its `source`.

`list_checks.rs` writes those same three tests out a second time, inline in `handle`, over `crate::state::Check` — which carries `pillars`, `aws_services` and `source` under exactly those names. So the one rule "pillar/awsService are membership, source is equality" lives in two places in this crate's own code and the two copies can drift: a change to how `pillar` selects (for example, matching case-insensitively, or treating an empty `pillars` list specially) would have to be made twice to keep the check catalog and the recommendation listings selecting alike.

The same gap was already filed and FIXED for the sibling read that hand-rolled these tests (`20261127T103237Z-trustedadvisor-listrecommendationsforresource-maintainability--r2.md`, "ListRecommendationsForResource hand-rolls three filter tests the crate's two shared filter predicates already state"); the `ListChecks` copy was left behind. A fix (a small shared three-filter predicate the recommendation predicate and `ListChecks` both call, or a `Check` implementation of the existing classification seam) changes no response and no existing test: both copies compute the identical boolean.

## Evidence

Copy 1 — the shared predicate, in this crate's state module:

services/service-com-amazonaws-trustedadvisor-trustedadvisor/src/state.rs:1289-1300
```
    pub fn keeps<Entry: RecommendationFilterable>(&self, entry: &Entry) -> bool {
        let row = entry.classification();
        ...
            && self
                .pillar
                .is_none_or(|pillar| row.pillars.iter().any(|stored| stored == pillar))
            && self
                .aws_service
                .is_none_or(|service| row.aws_services.iter().any(|stored| stored == service))
            && self.source.is_none_or(|source| row.source == source)
```

and the rule the module states about it — state.rs:1207-1212:
```
/// The two listings model the same eight filters over members the two entry
/// types carry identically, so they apply ONE rule to two kinds of entry. This
/// is the seam that lets that rule be stated once — by
/// [`RecommendationFilters`] — instead of once per operation, where the
/// account-level and the organization-level listing could drift apart on the
/// same members.
```

Copy 2 — the same three tests written again inside the handler:

services/service-com-amazonaws-trustedadvisor-trustedadvisor/src/ops/list_checks.rs:247-261
```
        // Every filter is an equality (or membership) test against the stored
        // check; an absent filter matches every check.
        let matching: Vec<(String, CheckSummary)> = state
            .checks
            .iter()
            .filter(|(_, check)| {
                input
                    .pillar
                    .as_ref()
                    .is_none_or(|pillar| check.pillars.iter().any(|stored| stored == pillar))
                    && input.aws_service.as_ref().is_none_or(|service| {
                        check.aws_services.iter().any(|stored| stored == service)
                    })
                    && input.source.as_ref().is_none_or(|source| &check.source == source)
            })
```

The members are the same on both sides — `Check` declares `pillars: Vec<String>`, `aws_services: Vec<String>`, `source: String` (state.rs:596-598), exactly the members `RecommendationClassification` carries (state.rs:1196-1198).

Test coverage that pins the behaviour a fix must not change:
* services/service-com-amazonaws-trustedadvisor-trustedadvisor/tests/all/recommendation_loop.rs:235 `list_checks_reports_the_catalog_and_honours_every_filter`, whose cases include `("?pillar=performance", &["rds-idle-db-instances"])` with the comment "`performance` is the second pillar of a check that also carries `cost_optimizing`: the filter is membership, not equality" (lines 251-253), plus `?awsService=…`, `?source=…` and two-filter rows (lines 255-272);
* services/service-com-amazonaws-trustedadvisor-trustedadvisor/tests/all/shared_recommendation_filters.rs:242-264, which pins the shared predicate's pillar rows for the recommendation listings.

## Steps to Reproduce

1. Open services/service-com-amazonaws-trustedadvisor-trustedadvisor/src/state.rs and read `RecommendationFilters::keeps` (lines 1289-1306) together with the doc above `RecommendationFilterable` (lines 1203-1216), which states that a filter modelled identically on several operations is selected with one predicate so the copies cannot drift.
2. Open services/service-com-amazonaws-trustedadvisor-trustedadvisor/src/ops/list_checks.rs and read the filter closure in `handle` (lines 247-261): the pillar membership test, the awsService membership test and the source equality test are written out again over `crate::state::Check`, which carries `pillars`, `aws_services` and `source` under the same names.
3. Observe that changing how any one of the three selects (e.g. the pillar membership test) now has to be edited in both places for the check catalog and the recommendation listings to keep selecting alike.
4. Confirm the behaviour is already pinned, so collapsing the copies must leave responses untouched: tests/all/recommendation_loop.rs:235 `list_checks_reports_the_catalog_and_honours_every_filter` (pillar/awsService/source and combined-filter rows) and tests/all/shared_recommendation_filters.rs:242-264.
