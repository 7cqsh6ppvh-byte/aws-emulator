Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 1ef9b350e9de0aefeef508aa8f36f06aed2a747c

# A QueryText of only separators is refused with "Exactly one of ... must be set" although QueryText was set

_Filed: 2026-12-02T04:09:45Z_
_Operation: SearchText | Class: error-response_

> _Note: this issue was identified against the code base at commit `1ef9b350e9de0aefeef508aa8f36f06aed2a747c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

SearchText trims `QueryText` and then DISCARDS it when the trimmed text is empty, so a request that did supply `QueryText` (a value the model allows: `@length 1..200`, and whitespace satisfies it) falls into the handler's `(None, None)` branch and is answered HTTP 400 `ValidationException` with the message "Exactly one of the following fields must be set: 'QueryId', 'QueryText'." and a `FieldList` naming both members — a rule the request did not break, because it set exactly one of the two.

The crate states the opposite rule for exactly this input in its sibling handlers: Autocomplete and Suggest both carry a comment saying a query that "spells no word at all (separators only)" matches no record and answers "an empty `ResultItems`, never a refusal the model does not declare", and Autocomplete's own test pins that (`("blank", "   ")` → 200 with no items).

SearchText is also inconsistent with ITSELF: the discard is keyed on `str::trim`, so only WHITESPACE-only queries are refused. A separators-only query made of punctuation (`"."`, `", -"`) survives the filter, reaches `state.text_candidates(".")`, and — because `score_against` returns `None` for an empty token list — is answered 200 with an empty `ResultItems`. Two queries that both spell no word get opposite answers (400 vs 200) purely on which separator characters the caller typed.

## Evidence

Handler — the member the caller SET is dropped, then reported as not set (services/service-com-amazonaws-geoplaces-placesservice/src/ops/search_text.rs:313-324):
```
        let query_text = input
            .query_text
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty());
        let query_text = match (query_text, input.query_id.as_deref()) {
            (None, None) => {
                return Err(SearchTextErrorModeled::ValidationException(
                    crate::state::exactly_one_of_exception(&QUERY_GROUP, &[]),
                )
                .into())
            }
```
with `const QUERY_GROUP: [&str; 2] = ["QueryId", "QueryText"];` (search_text.rs:160) and `exactly_one_of` producing "Exactly one of the following fields must be set: {}." (state.rs:2553-2558), the `FieldList` naming every member of the group because "present" is empty (state.rs:2581-2584).

The rule the same crate states for the same input — services/service-com-amazonaws-geoplaces-placesservice/src/ops/autocomplete.rs:229-234:
```
        // `QueryText` is `@required` and modeled `len 1..200`, both enforced at the
        // boundary. A query that satisfies that length but spells no word at all
        // (separators only) names no term to complete, so it matches no record and
        // completes to nothing — which is an empty `ResultItems`, never a refusal
        // the model does not declare nor the catalog unfiltered.
        let query_text = input.query_text.trim();
```
and services/service-com-amazonaws-geoplaces-placesservice/src/ops/suggest.rs:240-245: "A query that satisfies that length but spells no word at all (separators only) names nothing to suggest, so it matches no record and suggests nothing — an empty `ResultItems`, never a refusal the model does not declare nor the catalog unfiltered."

That rule is pinned by the crate's own test for Autocomplete — services/service-com-amazonaws-geoplaces-placesservice/tests/all/autocomplete_completions.rs:771-780:
```
    for (case, query) in [("blank", "   "), ("separators-only", ", -")] {
        let body = emulator
            .post_ok(case, AUTOCOMPLETE, &json!({"QueryText": query}))
            .await;
        assert!(items(&body).is_empty(), ...);
```

Why a punctuation-only SearchText query is answered 200 instead — services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:2285-2288:
```
fn score_against(terms: &[String], query_tokens: &[String]) -> Option<f64> {
    if query_tokens.is_empty() {
        return None;
    }
```

Smithy, `SearchTextRequest$QueryId` (smithy_query doc): "Exactly one of the following fields must be set: QueryText or QueryId." — the rule the refusal states, which a request carrying `QueryText: "   "` satisfies.

Test coverage: the only SearchText row for this message is `search-text-no-query` with `body: Some(json!({"MaxResults": 5}))` — QueryText ABSENT — at tests/all/catalog_coverage_and_position_resolution.rs:1081-1088. No test sends a blank-but-present QueryText to SearchText, so nothing pins the refusal filed here.

## Steps to Reproduce

1. POST /v2/search-text with {"QueryText": "   ", "BiasPosition": [-122.349358, 47.620506]} (QueryText is present and satisfies @length 1..200; exactly one of QueryText/QueryId is set, and exactly one area member is set).
2. Observe HTTP 400 ValidationException, Message "Exactly one of the following fields must be set: 'QueryId', 'QueryText'.", FieldList naming both members — although QueryText was set.
3. POST /v2/autocomplete with {"QueryText": "   "} — observe HTTP 200 with an empty ResultItems, the behaviour autocomplete.rs:229-233 states and tests/all/autocomplete_completions.rs:771 pins.
4. POST /v2/search-text with {"QueryText": ".", "BiasPosition": [-122.349358, 47.620506]} — observe HTTP 200 with an empty ResultItems, so the same 'spells no word' query is answered two different ways by the same handler depending on which separator was typed.
