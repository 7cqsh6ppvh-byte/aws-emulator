Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 454f8997da60863551de0c86570f88b6daf7bb66

# SearchText refuses a QueryId request that carries the search area the model requires (and the optional MaxResults)

_Filed: 2026-12-02T16:12:08Z_
_Operation: SearchText | Class: validation_

> _Note: this issue was identified against the code base at commit `454f8997da60863551de0c86570f88b6daf7bb66`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The handler treats `QueryId` as exclusive not only with `QueryText` — the one exclusion the model states — but also with `MaxResults`, `BiasPosition`, `Filter.BoundingBox` and `Filter.Circle`, answering HTTP 400 `ValidationException` for each pair.

The model states the area group as an unconditional requirement on EVERY SearchText request: `SearchTextRequest$BiasPosition` says "Exactly one of the following fields must be set: BiasPosition, Filter.BoundingBox, or Filter.Circle." The handler does the opposite for a `QueryId` request: it refuses whichever one of the three the caller set, and requires none. So a client that follows the model (always sending exactly one area member) can never use `QueryId` at all — every such request is rejected. The handler's own non-QueryId branch enforces that very sentence (`present_areas.len() != 1` -> `exactly_one_of_exception`), so the two branches of one handler read the same model sentence opposite ways.

The same over-refusal hits `MaxResults`, which the model documents as "An optional limit for the number of results returned in a single call" with no mention of `QueryId`: the page size of a resumed query is refused instead of applied. `NextToken` is (correctly) not in the conflict list, so a resumed query can be paged — but only at the default page size, because asking for a page size is a 400.

Nothing in the model carries the rule the code implements; the crate's own comment states it as an inference ("A `QueryId` carries a query Suggest already shaped, so every member that would re-shape it is excluded"), and the test below pins that inference rather than a modelled sentence.

## Evidence

Model (smithy_query doc, shape=SearchTextRequest, member=BiasPosition) — the requirement the handler suspends AND refuses for a QueryId request:
  "<note> <p>Exactly one of the following fields must be set: <code>BiasPosition</code>, <code>Filter.BoundingBox</code>, or <code>Filter.Circle</code>.</p> </note>"

Model (smithy_query doc, shape=SearchTextRequest, member=QueryId) — the ONLY exclusivity the model states for QueryId:
  "<note> <p>Exactly one of the following fields must be set: <code>QueryText</code> or <code>QueryId</code>.</p> </note>"

Model (smithy_query doc, shape=SearchTextRequest, member=MaxResults):
  "<p>An optional limit for the number of results returned in a single call.</p> <p>Default value: 20</p>"

Handler — the extra exclusions, services/service-com-amazonaws-geoplaces-placesservice/src/ops/search_text.rs:171-177:
  `const QUERY_ID_CONFLICTS: [&str; 5] = [\n    "QueryText",\n    "MaxResults",\n    "BiasPosition",\n    "Filter.BoundingBox",\n    "Filter.Circle",\n];`
and the refusal it drives, search_text.rs:325-342:
  `(_, Some(query_id)) => { ... let conflicts = crate::state::members_present(&QUERY_ID_CONFLICTS, &[input.query_text.is_some(), input.max_results.is_some(), areas_set[0], areas_set[1], areas_set[2]]);\n   if !conflicts.is_empty() { return Err(... query_id_exception(&conflicts, resolved.is_none()) ...) }`

The same handler enforcing the model sentence on the other branch, search_text.rs:358-371:
  `// "Exactly one of the following fields must be set: BiasPosition,`
  `// Filter.BoundingBox, or Filter.Circle"`
  `// (`SearchTextRequest$BiasPosition`): for SearchText the group is`
  `// REQUIRED as well as exclusive ...`
  `if present_areas.len() != 1 { return Err(... exactly_one_of_exception(&crate::state::AREA_GROUP, &present_areas) ...) }`

The behaviour is pinned by a test whose stated reason is the crate's inference, not model text — services/service-com-amazonaws-geoplaces-placesservice/tests/all/catalog_coverage_and_position_resolution.rs:1981-1984 and the rows at 2024-2033:
  "/// A `QueryId` resumes a query Suggest already shaped, so a request that sets one\n/// may carry no member that would re-shape it"
  `QueryIdRow { case: "query-id-with-max-results", body: json!({"QueryId": minted, "MaxResults": 5}), fields: vec![("MaxResults".to_string(), pair("MaxResults"))] },`
  `QueryIdRow { case: "query-id-with-bias-position", body: json!({"QueryId": minted, "BiasPosition": [-122.3493, 47.6205]}), fields: vec![("BiasPosition".to_string(), pair("BiasPosition"))] },`
where `pair(member)` is "Only one of the following fields may be set: 'QueryId', '<member>'."

## Steps to Reproduce

1. POST /v2/suggest with {"QueryText": "coffee shop"} and take the `QueryId` off a `Query` result item (the id Suggest mints).
2. POST /v2/search-text with {"QueryId": "<that id>", "BiasPosition": [-122.3493, 47.6205]} — the request a model-following client sends, because `SearchTextRequest$BiasPosition` says exactly one of BiasPosition / Filter.BoundingBox / Filter.Circle must be set. Observe HTTP 400 ValidationException with message "Only one of the following fields may be set: 'QueryId', 'BiasPosition'." instead of the resumed query's results.
3. Repeat with {"QueryId": "<that id>", "Filter": {"BoundingBox": [-180,-90,180,90]}} and with {"QueryId": "<that id>", "Filter": {"Circle": {...}}} — each is refused on the same group, so no area member can accompany a QueryId while the model requires one.
4. POST /v2/search-text with {"QueryId": "<that id>", "MaxResults": 5} — observe HTTP 400 "Only one of the following fields may be set: 'QueryId', 'MaxResults'.", although the model documents MaxResults as "An optional limit for the number of results returned in a single call" and declares no exclusion with QueryId.
