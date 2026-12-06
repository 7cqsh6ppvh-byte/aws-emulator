Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 3efe1137a7d8aebd355ef6dadecd8ad703c9da68

# SearchText refuses a QueryId request that carries the search area the model requires

_Filed: 2026-12-01T23:37:38Z_
_Operation: SearchText | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `3efe1137a7d8aebd355ef6dadecd8ad703c9da68`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

SearchText's handler splits the request into two branches: a `QueryText` branch and a `QueryId` branch. The model states the search-area rule unconditionally on `SearchTextRequest$BiasPosition` — "Exactly one of the following fields must be set: BiasPosition, Filter.BoundingBox, or Filter.Circle" — but the handler enforces that rule ONLY in the `QueryText` branch and INVERTS it in the `QueryId` branch: a request that sets `QueryId` together with any one of the three area members is refused with HTTP 400 (`QUERY_ID_CONFLICTS` contains `BiasPosition`, `Filter.BoundingBox`, `Filter.Circle`), while a request that sets `QueryId` and none of them — which violates the quoted sentence — is answered 200. So a SearchText request carrying a `QueryId` can never satisfy the modelled area rule: setting an area is rejected, and setting none is the only accepted form.

The same branch also refuses `MaxResults` beside a `QueryId`, although `SearchTextRequest$MaxResults` is modelled as an independent optional member with its own documented default ("An optional limit for the number of results returned in a single call. Default value: 20") and the model's `QueryId` documentation says only that the id carries "the improved query terms for the original query" — nothing about the page size or the search area travelling inside it. A client that resumes a Suggest query therefore cannot choose its page size at all, even though `NextToken` paging is accepted on the same request.

The crate's own justification for the exclusion is an inference ("A `QueryId` carries a query Suggest already shaped, so every member that would re-shape it is excluded"), not a modelled rule, and it contradicts the model sentence quoted above.

## Evidence

Smithy, `SearchTextRequest$BiasPosition` (smithy_query shape=SearchTextRequest): "<p>The position, in longitude and latitude, that the results should be close to. ...</p> <note> <p>Exactly one of the following fields must be set: <code>BiasPosition</code>, <code>Filter.BoundingBox</code>, or <code>Filter.Circle</code>.</p> </note>"

Smithy, `SearchTextRequest$QueryId`: "The query Id returned by the suggest API. If passed in the request, the SearchText API will preform a SearchText query with the improved query terms for the original query made to the suggest API. ... Exactly one of the following fields must be set: QueryText or QueryId." (says nothing about the search area or MaxResults)

Smithy, `SearchTextRequest$MaxResults`: "An optional limit for the number of results returned in a single call." / "Default value: 20", `range {min:1,max:100}`.

Handler, services/service-com-amazonaws-geoplaces-placesservice/src/ops/search_text.rs:171-177:
```
const QUERY_ID_CONFLICTS: [&str; 5] = [
    "QueryText",
    "MaxResults",
    "BiasPosition",
    "Filter.BoundingBox",
    "Filter.Circle",
];
```
search_text.rs:325-342 (the `QueryId` branch) builds `conflicts` from `areas_set[0..2]` and `input.max_results.is_some()` and returns `query_id_exception(...)` — HTTP 400 — as soon as one is present.
search_text.rs:357-371 (the `QueryText` branch) is the ONLY place the modelled requirement is applied: "// `(`SearchTextRequest$BiasPosition`): for SearchText the group is REQUIRED as well as exclusive" … `if present_areas.len() != 1 { return Err(... exactly_one_of_exception(&crate::state::AREA_GROUP, &present_areas) ...) }`.

The behaviour is pinned by tests/all/catalog_coverage_and_position_resolution.rs:2004-2033, whose stated reason is an inference rather than modelled text: "// The resumed query on its own is answered, and needs no search area: the query it resumes already carries one." and row `query-id-with-bias-position` → `"Only one of the following fields may be set: 'QueryId', 'BiasPosition'."`.

## Steps to Reproduce

1. POST /v2/suggest with {"QueryText": "coffee shop"} and take the `QueryId` of a `Query` result item.
2. POST /v2/search-text with {"QueryId": "<that id>", "BiasPosition": [-122.3493, 47.6205]} — a request that satisfies both modelled sentences (exactly one of QueryText/QueryId, and exactly one of BiasPosition/Filter.BoundingBox/Filter.Circle). Observed: HTTP 400 ValidationException "Only one of the following fields may be set: 'QueryId', 'BiasPosition'."
3. POST /v2/search-text with {"QueryId": "<that id>"} alone — a request that sets none of the three area members the model says exactly one of must be set. Observed: HTTP 200 with result items.
4. POST /v2/search-text with {"QueryId": "<that id>", "MaxResults": 5} — Observed: HTTP 400, so a resumed query cannot be paged at the caller's requested size even though `NextToken` is accepted on the same request.
