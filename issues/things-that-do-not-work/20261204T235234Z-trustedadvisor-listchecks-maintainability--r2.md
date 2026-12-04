Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 138f917b07bd27934e126fa4fb4a3e6062f39472

# The pillar/awsService/source cursor-scope contribution is written out twice, although their shared filter struct is the crate's one home for it

_Filed: 2026-12-04T23:52:34Z_
_Operation: ListChecks | Class: maintainability_

> _Note: this issue was identified against the code base at commit `138f917b07bd27934e126fa4fb4a3e6062f39472`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate factors each shared filter set into a struct that owns BOTH halves of what a filter does: the row predicate (`keeps`) and the cursor-scope contribution (`scope`). `ResourceFilters` follows that rule and both resource lists reach their scope through it. `ClassificationFilters` — the struct that owns the `pillar` / `awsService` / `source` filters shared by `ListChecks`, `ListRecommendations` and `ListOrganizationRecommendations` — owns only `keeps`. As a result the scope contribution of those same three filters is spelled out twice in this crate: once inline in the `ListChecks` handler, and once inside `RecommendationFilters::scope` (where the same three names appear, in the same order, among the recommendation listings' eight). The two copies must stay byte-identical for a cursor's scope to keep identifying a read uniquely, so renaming a scope key, reordering the pairs, or adding a fourth shared classification filter has to be done in two places and can silently drift: a drift in either copy changes which `nextToken` values a read accepts.

The fix is the one the crate already applies to `ResourceFilters`: give `ClassificationFilters` a `scope()` returning the three `(name, value)` pairs, call it from the `ListChecks` handler, and splice it into `RecommendationFilters::scope` in the position the three already occupy. The pairs, their names and their order are unchanged, so every scope string, every issued `nextToken` and every refusal stays byte-identical and no existing test changes.

## Evidence

Copy 1 — the handler spells the three pairs itself, `services/service-com-amazonaws-trustedadvisor-trustedadvisor/src/ops/list_checks.rs:217-224`:
```
        let scope = crate::state::list_scope(
            "checks",
            &[
                ("pillar", input.pillar.as_deref()),
                ("awsService", input.aws_service.as_deref()),
                ("source", input.source.as_deref()),
            ],
        );
```
Copy 2 — the same three names, in the same order, inside the shared recommendation-filter scope, `services/service-com-amazonaws-trustedadvisor-trustedadvisor/src/state.rs:1419-1431`:
```
        list_scope(
            list,
            &[
                ("type", self.r#type),
                ("status", self.status),
                ("pillar", self.pillar),
                ("awsService", self.aws_service),
                ("source", self.source),
```
The crate's own rule for a shared filter set, stated on the sibling struct, `src/state.rs:1151-1154`: "The three are modelled identically on the two operations and select over the resource's own stored members, so the predicate is stated once — by [`Self::keeps`] — and the cursor scope the filters contribute once, by [`Self::scope`]."

The struct that owns these three filters states only the predicate half, `src/state.rs:1216-1218`: "so the predicate is stated once — by [`Self::keeps`] — as [`ResourceFilters`] already states the resource lists'." — and `ClassificationFilters` (src/state.rs:1229-1242) declares `keeps` and nothing else.

The handler itself records that the three filters' logic belongs to that shared struct, `src/ops/list_checks.rs:10-14`: "Those three filters are modelled identically on the recommendation listings, so the tests they select by are not written here: this handler applies the crate's ONE predicate for them ([`crate::state::ClassificationFilters`])" — yet lines 217-224 immediately write out their scope half.

Note the contrast with the one handler that IS allowed to spell its own scope and says why, `src/ops/list_recommendations_for_resource.rs:288-292`: "Spelled out here rather than taken from either filter struct's `scope`: the names in a scope are the ones THIS request carries — `checkArn`, which the recommendation listings model as `checkIdentifier` — and the two structs each contribute filters this operation does not model." `ListChecks` has no such divergence: its three member names are exactly the shared ones.

Existing coverage that must stay green and unchanged: `tests/all/cursor_scope_encoding.rs::every_distinct_list_and_filter_set_encodes_to_its_own_cursor_scope` (scope injectivity over `list_scope`), `tests/all/page_token_refusal_sentence.rs` (all seven paginated reads, including "a cursor the same list issued under filters it was not issued under"), and `tests/all/shared_classification_filters.rs::the_catalog_and_both_recommendation_listings_select_alike_on_classification`.

## Steps to Reproduce

1. Open services/service-com-amazonaws-trustedadvisor-trustedadvisor/src/ops/list_checks.rs and read lines 217-224: the handler builds its cursor scope from the literal pairs ("pillar", …), ("awsService", …), ("source", …).
2. Open src/state.rs and read RecommendationFilters::scope at lines 1415-1432: the same three names appear again, in the same order, among the eight pairs of the recommendation listings' scope.
3. Compare with src/state.rs:1164-1188, where ResourceFilters owns both keeps() and scope(), and with src/state.rs:1229-1242, where ClassificationFilters owns keeps() only — so the three classification filters have no single home for their scope contribution.
4. Rename one scope key (e.g. "awsService" -> "aws_service") in only one of the two copies: it compiles and every test still passes for the other list, while tokens issued by one read are now accepted/refused under a different scope than the sibling read uses — the drift the shared struct exists to prevent.
