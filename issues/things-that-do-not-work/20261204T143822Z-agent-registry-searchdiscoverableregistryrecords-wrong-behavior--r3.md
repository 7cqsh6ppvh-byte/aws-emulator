Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 77dc43250a956b7be2382e4ebe3b53742bd3a239

# Empty searchQuery is answered in record-id order, not "most recently updated first"

_Filed: 2026-12-04T14:38:22Z_
_Operation: SearchDiscoverableRegistryRecords | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `77dc43250a956b7be2382e4ebe3b53742bd3a239`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The model documents a specific ordering for the empty-string query: an empty `searchQuery` returns the records matching `filters` *most recently updated first*. The handler has no `updatedAt` ordering at all. For an empty query every record is ranked identically — `keyword_rank` short-circuits to band 0 for KEYWORD/HYBRID when the query has no terms, SEMANTIC puts every record in the single `SIMILARITY_ONLY_RANK` band, and `similarity()` is 0.0 for every record because the Sørensen–Dice coefficient of an empty query against any non-empty text is 0 — so the `sort_by` on (rank, similarity) is a no-op and the stable sort preserves the pre-sort order, which the handler deliberately establishes as ASCENDING RECORD ID (`crate::state::record_page::in_record_id_order`). The records a caller gets back for an empty query are therefore ordered by record id (and, once `maxResults` truncates the ranking, the records SERVED are the lowest record ids rather than the most recently updated ones), which is the opposite of what the member's own doc states. The crate never states the ordering rule for an empty query anywhere: the only comment about it (`query_terms`, line 508-509) speaks about membership only — "one carrying no term at all (`SearchQuery` is modelled `@length{min:0}`) narrows nothing" — so nothing in the crate justifies the divergence.

## Evidence

Smithy, `SearchDiscoverableRegistryRecordsRequest$searchQuery` (smithy_query query="doc"): "The natural language query to search for matching registry records. If you specify an empty string, the operation returns the records that match the <code>filters</code>, most recently updated first, up to the result limit for the <code>searchType</code>."

Handler — the order a page is cut from is ascending record id, and the ranking adds nothing for an empty query:
- services/service-com-amazonaws-agentregistry-agentregistry/src/ops/search_discoverable_registry_records.rs:275-277 — `for record in crate::state::record_page::in_record_id_order(registry.discoverable_records(),)`
- src/state/record_page.rs:26-31 — "`records` in the order every paginated discovery read serves them: ascending record id." … `ordered.sort_unstable_by(|left, right| left.record_id.cmp(&right.record_id));`
- search_discoverable_registry_records.rs:298-302 — `ranked.sort_by(|left, right| { left.rank.cmp(&right.rank).then_with(|| right.similarity.total_cmp(&left.similarity)) });` with the comment "The sort is stable, so records a method ranks equally keep the record-id order they were ranked in above"
- search_discoverable_registry_records.rs:673-676 — `fn keyword_rank(...) { if terms.is_empty() { return Some(0); }` (every record in one band)
- search_discoverable_registry_records.rs:703-710 — `similarity(...)` folds `::strsim::sorensen_dice(&query, text)` with an empty `query`, i.e. 0.0 for every record, so the tie-break cannot order anything either
- search_discoverable_registry_records.rs:309-314 — the page is `ranked.into_iter().skip(page.served).take(max_results)`, so the truncation also follows record-id order
- `updated_at` IS available on the projected record (src/state.rs:435 `pub updated_at: DateTime,`), and no handler line reads it.

The handler's only statement about an empty query is about membership, not order — search_discoverable_registry_records.rs:508-509: "term by term; one carrying no term at all (`SearchQuery` is modelled `@length{min:0}`) narrows nothing."

Test coverage cannot distinguish the two orders: tests/all/discovery_read_path.rs:1210-1211 (`// An empty query matches every discoverable record.` → `("", DISCOVERABLE.to_vec())`) and tests/all/discovery_read_path.rs:897-905 assert the empty-query answer equals `DISCOVERABLE` (`["rec000000001", "rec000000002", "rec000000004"]`, tests/all/discovery_read_path.rs:62-64), and the seed gives only `rec000000001` a distinct `updatedAt` (tests/all/discovery_read_path.rs:292 `.with_updated_at(DateTime::from_secs(UPDATED_AT_SECS))`, while the other two keep `updated_at: created_at`, line 129) — so most-recently-updated-first yields the same `[rec1, rec2, rec4]` and those tests stay green either way. Both tests state identity/membership reasons, not an ordering reason.

## Steps to Reproduce

1. Seed a registry with two APPROVED records: `recA...` with a record id that sorts FIRST and an old `updatedAt`, and `recB...` with a record id that sorts SECOND and a much newer `updatedAt` (seed through the control plane as tests/all/discovery_read_path.rs:180 `seed_record` does).
2. POST /discoverable-records-search with `{"searchQuery": "", "registryIds": [<registryId>], "maxResults": 20}`.
3. Observe `registryRecords` comes back [recA, recB] — ascending record id — while the `searchQuery` doc requires the most recently updated record (recB) first.
4. Repeat with `maxResults: 1`: the single served record is recA (lowest record id) instead of recB, so the documented "most recently updated first, up to the result limit" page returns the wrong record entirely.
