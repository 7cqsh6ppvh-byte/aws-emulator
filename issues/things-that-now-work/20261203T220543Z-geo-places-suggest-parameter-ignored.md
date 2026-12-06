Issue-Severity: MEDIUM
Issue-Gap-Class: parameter-ignored
Issue-Commit: fda28f3dd3639e3dff21cc0d82d353c2b43db885

# The QueryId Suggest mints retains none of the request's filters, political view or language

_Filed: 2026-12-03T22:05:42Z_
_Operation: Suggest | Class: parameter-ignored_

> _Note: this issue was identified against the code base at commit `fda28f3dd3639e3dff21cc0d82d353c2b43db885`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`SuggestQueryResult$QueryId` is documented as retaining the shaping of the Suggest request it was minted for — "filters, political view and language". The handler mints it with `crate::state::encode_query_id(term.query_type, &term.term)`, which encodes exactly two things: a fixed kind marker and the query TERM. The `Filter` (`IncludeCountries`, `BoundingBox`, `Circle`), the `PoliticalView` and the `Language` of the Suggest request — all three in scope at the mint site — are silently dropped, so nothing of the original request travels inside the id.

The consequence is observable on the resume side: SearchText decodes the id back to the bare term (`Some((_, term)) => term`) and runs it against the whole catalog, so a Suggest request that was country-filtered, political-view-attributed or language-rendered produces an id that resumes as an unfiltered, default-view, default-language query. This is also what SearchText's own code asserts is NOT the case: its `QUERY_ID_CONFLICTS` comment justifies refusing `MaxResults` and every area member beside a `QueryId` on the premise that "A `QueryId` carries a query Suggest already shaped" — the id carries no shaping at all, so the caller is refused from supplying an area while the id supplies none either.

This is not a feature the crate never attempts: the mint/decode pair already exists and already carries two fields through the same separator-delimited encoding.

## Evidence

Model — `smithy_query(query="shape", shape="SuggestQueryResult")`, member `QueryId`:
"QueryId can be used to complete a follow up query through the SearchText API. The QueryId retains context from the original Suggest request such as filters, political view and language. See the SearchText API documentation for more details ..."

What is actually encoded — services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:3114-3127:
```
/// Encode the opaque `QueryId` of a query-term suggestion: the kind of term
/// (`SuggestQueryResult$QueryType`) and the term itself.
...
pub fn encode_query_id(query_type: &str, term: &str) -> String {
    hex::encode(format!(
        "{QUERY_ID_KIND}{TOKEN_SEPARATOR}{query_type}{TOKEN_SEPARATOR}{term}"
    ))
```

The mint site, with the dropped context in scope — src/ops/suggest.rs:428-437:
```
            result_items.push(SuggestResultItem {
                suggest_result_item_type: crate::state::SUGGEST_ITEM_QUERY.to_string(),
                query: Some(SuggestQueryResult {
                    query_id: Some(crate::state::encode_query_id(term.query_type, &term.term)),
                    query_type: Some(term.query_type.to_string()),
                }),
```
while `filter` (suggest.rs:247 `let filter = input.filter.as_ref();`), `language` (suggest.rs:357-358 `let language = crate::state::ResultLanguage::matched(input.language.as_deref(), &query_tokens);`) and `political_view` (suggest.rs:359-365 `let political_view = match crate::state::resolve_political_view(input.political_view.as_deref())`) are all already resolved in the same scope and are passed to the place items only.

The resume side keeps only the term — src/ops/search_text.rs:343-344:
```
                match resolved {
                    Some((_, term)) => term,
```
and the crate's own contradicting claim — src/ops/search_text.rs:165-170:
```
/// A `QueryId` carries a query Suggest already shaped, so every member that would
/// re-shape it is excluded: the query itself (`QueryText`), its page size
/// (`MaxResults`) and its search area.
```

Test coverage: `tests/all/suggest_suggestions.rs:913 suggest_query_suggestions_resolve_through_search_text` mints its id from `json!({"QueryText": query})` only (suggest_suggestions.rs:922) — no `Filter`, no `PoliticalView`, no `Language` — so no test pins the dropped context, and nothing in the crate justifies dropping it.

## Steps to Reproduce

1. POST /v2/suggest with {"QueryText": "coffee shop", "Filter": {"IncludeCountries": ["FRA"]}, "PoliticalView": "IND", "Language": "fr"} and take the `QueryId` off a `Query` result item.
2. Decode the id (it is hex of "SuggestQuery\u{1f}Category\u{1f}<term>"): it carries only the kind and the term — no country filter, no political view, no language.
3. POST /v2/search-text with {"QueryId": "<that id>"} — the resumed query answers places in every country the catalog holds, under the default attribution and in each entry's default language, although the model says the id "retains context from the original Suggest request such as filters, political view and language".
4. Note that the caller cannot re-supply that context either: src/ops/search_text.rs:171-177 refuses `BiasPosition`, `Filter.BoundingBox`, `Filter.Circle` and `MaxResults` beside a `QueryId` precisely because the id is assumed to carry the shaping.
