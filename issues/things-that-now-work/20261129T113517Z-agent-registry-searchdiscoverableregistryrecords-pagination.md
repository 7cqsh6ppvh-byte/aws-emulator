Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: b085cd2373fa1af30d279937f42274107f3c8d6d

# A HYBRID search mints a nextToken past the 20 results the model documents as its maximum across all pages (and KEYWORD has no total bound at all)

_Filed: 2026-11-29T11:35:17Z_
_Operation: SearchDiscoverableRegistryRecords | Class: pagination_

> _Note: this issue was identified against the code base at commit `b085cd2373fa1af30d279937f42274107f3c8d6d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The operation's own Smithy documentation states a TOTAL result bound per ranking method, across all pages: at most 1000 results for KEYWORD and at most 20 for HYBRID or SEMANTIC. The handler implements only a PER-PAGE bound (20 for HYBRID/SEMANTIC, 50 for KEYWORD) plus a single special case for SEMANTIC (no token at all). HYBRID — which is also the default ranking method for a request that names no `searchType` — is grouped with KEYWORD as "enumerable", so the handler keeps minting a `nextToken` for as long as any unserved ranked record remains. A caller searching a registry with 25 matching records under HYBRID is therefore served 20 records plus a token, and the resumed page serves the remaining 5, for 25 results across the pages of one search, where the model documents 20 as the maximum for that search type. KEYWORD carries no total bound at all, so a result set above 1000 is walked to its end. Nothing in the crate mentions either number: `grep -n '1000|across all pages|at most 20'` over the crate matches only the per-page `1..20`/`1..50` range comments, so the total-result rule is unimplemented rather than deliberately diverged from.

## Evidence

Model (smithy_query query="doc" shape="SearchDiscoverableRegistryRecords"): "Returns at most 1000 results across all pages when <code>KEYWORD</code>, and at most 20 results when it is <code>HYBRID</code> or <code>SEMANTIC</code>. To retrieve more records, refine the query or filters, or use <code>ListDiscoverableRegistryRecords</code> to list every record."

Handler, services/service-com-amazonaws-agentregistry-agentregistry/src/ops/search_discoverable_registry_records.rs:289-290 — the only condition on issuing a token is "this method pages" plus "unserved records remain":
    let next_token = (search_type.pages_beyond_the_first() && served < matched)
        .then(|| search_page::token(&page, served, &fingerprint));

and :381-387, which puts HYBRID in the walkable class:
    /// Whether a result of this method sits past the first page: a keyword-matched result
    /// set is enumerable, so every record that matches is reachable, while a similarity
    /// ranking of the whole registry answers with its most similar records "up to
    /// `maxResults`" and nothing beyond them.
    fn pages_beyond_the_first(self) -> bool {
        !matches!(self, Self::Semantic)
    }

The handler's own module header quotes the output member rule it is meant to satisfy (:77-79): "This field is absent when there are no more results, or when the search has returned the maximum number of results for its search type" — and the maximum the model states for HYBRID is the same 20 it states for SEMANTIC.

Page-size bounds only (:370-379) — `Self::Semantic | Self::Hybrid => MAX_MAX_RESULTS_SEMANTIC` is a per-page max, never a total.

Test coverage: tests/all/discovery_read_path.rs:2081-2087 (`a_keyword_ranked_search_pages_through_every_matching_record_exactly_once`) walks KEYWORD, HYBRID and the default over `BULK_RECORDS` = 12 records (discovery_read_path.rs:46), i.e. always under 20 total, so no existing test pins walking a HYBRID search past 20 results and honouring the documented total would leave it green.

## Steps to Reproduce

1. Seed a registry (as tests/all/discovery_read_path.rs `seed_record` does for BULK_REGISTRY) with 25 APPROVED records whose names all contain the term "bulk".
2. POST /discoverable-records-search with {"searchQuery": "bulk", "registryIds": ["<registry>"], "maxResults": 20} and NO searchType, so the request is ranked by the default HYBRID.
3. Observe HTTP 200 with 20 records AND a nextToken.
4. POST the same body again with that nextToken: observe HTTP 200 with the remaining 5 records — 25 results across the pages of one HYBRID search, where the operation doc states "at most 20 results when it is HYBRID or SEMANTIC".
5. Repeat with "searchType": "KEYWORD" over more than 1000 matching records and keep following nextToken: the walk never stops at the documented 1000.
