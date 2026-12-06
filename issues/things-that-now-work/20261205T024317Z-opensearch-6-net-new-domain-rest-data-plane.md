Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: opensearch.update-by-query-script-touches-exactly-the-matched-documents opensearch.closed-point-in-time-reader-rejected opensearch.osq-deep-opensearch-2-template-priority-composition-and-equal-priority-overlap-rejected opensearch.search-aggregation-query-bucket-ordering opensearch.point-in-time-search-after-walk-isolated-from-concurrent-indexing opensearch.knn-vector-query-nearest-neighbour-ordering
Issue-Shape-Id: com.amazonaws.opensearch#AmazonOpenSearchService
Issue-Key: opensearch.update-by-query-script-touches-exactly-the-matched-documents|run#14|AssertionError|assert status == 200, f"_update_by_query returned HTTP {status!r}, expected 200: {ubq!r}"
Issue-Key: opensearch.closed-point-in-time-reader-rejected|run#27|AssertionError|assert status == 400, (
Issue-Key: opensearch.osq-deep-opensearch-2-template-priority-composition-and-equal-priority-overlap-rejected|run#33|AssertionError|assert status == 200 and _total(miss) == 0, (
Issue-Key: opensearch.search-aggregation-query-bucket-ordering|run#29|AssertionError|assert [b["key"] for b in _buckets(by_key)] == ["blue", "green", "red"], (
Issue-Key: opensearch.point-in-time-search-after-walk-isolated-from-concurrent-indexing|run#28|AssertionError|assert write_failures == [], (
Issue-Key: opensearch.knn-vector-query-nearest-neighbour-ordering|run#36|AssertionError|assert status == 404, f"closing deleted index expected HTTP 404, got {status}: {closed}"
Issue-Commit: 545cb77a4b5dd2b77fcb2488528e433215dd4e05

# opensearch: 6 net-new domain REST data-plane causes — _update_by_query and _close unrouted, invalid pit_id answered 404 not 400, term query matches unanalysed text, terms-agg order:_key ignored, concurrent _bulk refused 503 'server busy'

> _Note: this issue was identified against the code base at commit `545cb77a4b5dd2b77fcb2488528e433215dd4e05`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
OpenSearch domain REST data plane (es:ESHttpGet / es:ESHttpPost / es:ESHttpPut)

## Description
Six distinct, independently-closable defects in the emulator's OpenSearch domain REST data plane (the endpoint published as DomainStatus.Endpoint by a created domain). The opensearch Smithy model (services/service-com-amazonaws-opensearch-amazonopensearchservice, AmazonOpenSearchService 2021-01-01, restJson1, 103 operations, arnNamespace `es`) models only the control plane; the index/search REST surface reaches the domain through the es:ESHttp* actions and is therefore "recorded behavior only" everywhere below. Six causes — each must be closed separately.

Related open issues that do NOT cover these (the replay marks none of these six checks as owned): 20261111T041122Z-opensearch-ten-domain-rest-data-plane-endpoints-are.md (unrouted _close/_open, point-in-time, _delete_by_query, ... — Cause 2 below is the point-in-time route now EXISTING but refusing wrongly, Cause 1 is _update_by_query which that issue never names, Cause 6 is _close reached by a check that issue does not list) and 20261119T031228Z-opensearch-3-net-new-domain-data-plane-causes.md (nested aggs / script ingest processor — not term analysis, not bucket ordering).

--- Cause 1 of 6: POST /<index>/_update_by_query is unrouted ---
AWS: recorded behavior only. POST /<index>/_update_by_query with a `query` and a `script` answers HTTP 200 with the by-query report (`total`, `updated`, `version_conflicts`, `failures`) and applies the script to exactly the documents the query matched, leaving non-matching documents and their `_version` untouched.
Emulator: HTTP 400 with body `{"error": "no handler found for uri [/<index>/_update_by_query] and method [POST]"}`. Fixed text: `no handler found for uri [` ... `] and method [` ... `]`; the bracketed parts are the request's own path and method — index name and method are request values, not part of the requirement.
Why: scripted bulk update by query is unavailable, and the 400 reads to a client as a malformed request rather than an unsupported endpoint, so it will not retry or fall back to per-document updates.
Fix: the domain data plane's REST router plus an _update_by_query handler over the index's documents (script application, matched-subset semantics, the report body).
Traces: opensearch.update-by-query-script-touches-exactly-the-matched-documents.

--- Cause 2 of 6: a syntactically invalid pit_id is answered 404 search_context_missing_exception instead of 400 ---
AWS: recorded behavior only. A _search naming a pit_id that is not a decodable reader handle is a client error: HTTP 400. Only a WELL-FORMED handle whose context no longer exists yields HTTP 404 with `search_context_missing_exception`. The two classes are distinguished by status: 400 = the id itself is invalid, 404 = the id was valid and its context is gone.
Emulator: every unknown id is funnelled into the missing-context branch — HTTP 404 with `{"error": {"type": "search_phase_execution_exception", "reason": "all shards failed", "phase": "query", "root_cause": [{"type": "search_context_missing_exception", "reason": "No search context found for id [<pit_id>]"}], ...}, "status": 404}`. Fixed text `No search context found for id [` + the id from the request + `]`; the id is a request value.
Why: a client cannot tell a corrupt/truncated pit_id (never retryable, fix the caller) from an expired reader (retryable by reopening a PIT), so it retries forever on a permanently bad handle or gives up on an expired one.
Fix: the search handler's point-in-time id parsing — validate/decode the handle first and refuse an undecodable one with HTTP 400 before consulting reader state.
Traces: opensearch.closed-point-in-time-reader-rejected.

--- Cause 3 of 6: a `term` query on a `text` field matches the raw unanalysed value ---
AWS: recorded behavior only. A `text` field is analysed at index time (standard analyzer: lowercased, split on whitespace), so a `term` query — which is NOT analysed — for a multi-word, mixed-case value such as `Alpha Beta` matches NOTHING on a text field: HTTP 200 with `hits.total.value == 0`. Only the individual lowercase tokens (`alpha`, `beta`) match.
Emulator: HTTP 200 with `hits.total.value == 1` — the document whose source value is exactly that string is returned, i.e. the term query is compared against the stored source value rather than against the field's analysed token stream.
Why: every text-vs-keyword distinction collapses. A client's term/keyword filters silently match documents AWS would not return (and conversely would miss lowercase-token matches), so relevance and exact-match filtering, and the whole reason to reindex a text field into a keyword mapping, are wrong.
Fix: the data plane's index mapping + query execution — build and query an analysed token index for `text` fields and keep `term` unanalysed against those tokens (keyword fields stay whole-value).
Traces: opensearch.osq-deep-opensearch-2-template-priority-composition-and-equal-priority-overlap-rejected.

--- Cause 4 of 6: a terms aggregation's `order: {"_key": "asc"}` is ignored ---
AWS: recorded behavior only. A terms aggregation with `"order": {"_key": "asc"}` returns its buckets sorted by key ascending; `_count` ordering (the default, descending doc_count) applies only when no `order` is given, and `{"_key":"desc"}` reverses the key order.
Emulator: the `order` clause is dropped and buckets come back in the default doc-count order — for keys blue/green/red the replay got `['red', 'blue', 'green']` where key-ascending requires `['blue', 'green', 'red']`. The key values are request/state data; the requirement is that the returned bucket sequence honours the requested ordering.
Why: a client that pages or truncates aggregation buckets (`size`) receives the wrong buckets entirely, not merely a different order — ordered-by-key reports and any UI that relies on stable key ordering are wrong.
Fix: the search handler's aggregation stage — honour the `order` member of a terms aggregation (`_key`/`_count`, asc/desc) when assembling and truncating buckets.
Traces: opensearch.search-aggregation-query-bucket-ordering.

--- Cause 5 of 6: concurrent _bulk requests are refused HTTP 503 'server busy' ---
AWS: recorded behavior only. Concurrent _bulk batches against one domain all succeed: HTTP 200 with a per-item `items` array (individual items may carry 429/`es_rejected_execution_exception` only under genuine queue saturation, which a single-digit number of small batches does not cause). A plain-text `server busy` body is not an AWS response shape at all.
Emulator: 4 of the concurrent _bulk batches answered HTTP 503 with the non-JSON body `server busy`, so the writes never happened.
Why: any client that indexes from more than one thread — every bulk ingest pipeline — loses documents or must serialise, and the 503 carries no AWS error code (no `type`/`reason` JSON envelope), so retry/backoff logic keyed on es_rejected_execution_exception cannot classify it.
Fix: the domain data plane's request admission/concurrency control and the _bulk handler — serve concurrent writes rather than shedding them, and if load shedding is ever modelled it must use the modelled JSON error envelope, not a bare `server busy` 503.
Traces: opensearch.point-in-time-search-after-walk-isolated-from-concurrent-indexing.

--- Cause 6 of 6: POST /<index>/_close on a DELETED index answers the 400 routing envelope instead of 404 index_not_found_exception ---
AWS: recorded behavior only. POST /<index>/_close against an index that does not exist is refused with HTTP 404 and an `index_not_found_exception` whose fixed reason text is `no such index [` + the requested index name + `]` (the index name is a request value).
Emulator: HTTP 400 `{"error": "no handler found for uri [/<index>/_close] and method [POST]"}` — the route does not exist, so the missing-index refusal can never be produced.
Why: a client cannot distinguish 'this index is gone' from 'this request was malformed', so index-lifecycle cleanup logic that keys on 404 never terminates.
Fix: the domain data plane's REST router and index-state handler — add the _close/_open routes and the 404 index_not_found_exception for an unknown index. Open issue 20261111T041122Z-opensearch-ten-domain-rest-data-plane-endpoints-are.md Cause 1 describes this same route gap for a different set of checks and does not carry this check's replay key; closing that cause should close this one, but this check must be replayed to confirm it.
Traces: opensearch.knn-vector-query-nearest-neighbour-ordering.

## Evidence
Verbatim from the behavioral replay (368 checks, 327 passed):

Cause 1 — opensearch.update-by-query-script-touches-exactly-the-matched-documents:
  AssertionError: _update_by_query returned HTTP 400, expected 200: {'error': 'no handler found for uri [/sim2real-behav-ubq/_update_by_query] and method [POST]'}
  Expected (AWS): HTTP 200 with the by-query report; actual: HTTP 400 routing envelope.

Cause 2 — opensearch.closed-point-in-time-reader-rejected:
  AssertionError: a syntactically invalid pit id answered HTTP 404, expected 400: {'error': {'root_cause': [{'type': 'search_context_missing_exception', 'reason': 'No search context found for id [sim2real-not-a-pit-id]'}], 'type': 'search_phase_execution_exception', 'reason': 'all shards failed', 'phase': 'query', 'grouped': True, 'failed_shards': [{'shard': -1, 'index': None, 'reason': {'type': 'search_context_missing_exception', 'reason': 'No search context found for id [sim2real-not-a-pit-id]'}}], 'caused_by': {'type': 'search_context_missing_exception', 'reason': 'No search context found for id [sim2real-not-a-pit-id]'}}, 'status': 404}
  Expected (AWS): HTTP 400 for an undecodable pit_id; HTTP 404 search_context_missing_exception is reserved for a well-formed handle whose context is gone.

Cause 3 — opensearch.osq-deep-opensearch-2-template-priority-composition-and-equal-priority-overlap-rejected:
  AssertionError: term 'Alpha Beta' on text 'code' in '<index>' must match nothing (the value is analysed into lowercase tokens); got HTTP 200: {'hits': {'total': {'value': 1, 'relation': 'eq'}, 'hits': [{'_id': 'd1', '_source': {'code': 'Alpha Beta', 'from_component': 'Gamma Delta'}}]}}
  Expected (AWS): HTTP 200 with hits.total.value == 0.

Cause 4 — opensearch.search-aggregation-query-bucket-ordering:
  AssertionError: order:{"_key":"asc"} ignored, got ['red', 'blue', 'green']
  Expected (AWS): buckets in key-ascending order, ['blue', 'green', 'red'] for those keys.

Cause 5 — opensearch.point-in-time-search-after-walk-isolated-from-concurrent-indexing:
  AssertionError: 4 concurrent _bulk batches failed, so the isolation assertions would be about writes that never happened: [(503, {'raw': 'server busy'}), (503, {'raw': 'server busy'})]
  Expected (AWS): HTTP 200 with an `items` array per batch.

Cause 6 — opensearch.knn-vector-query-nearest-neighbour-ordering:
  AssertionError: closing deleted index expected HTTP 404, got 400: {'error': 'no handler found for uri [/sim2real-behav-knn/_close] and method [POST]'}
  Expected (AWS): HTTP 404 index_not_found_exception, reason `no such index [<index>]`.

Index names, domain names and the literal pit id string above are per-run harness values and are not part of any requirement; the statuses, error codes/types and the fixed message text are.

## Steps to Reproduce
1. CreateDomain with the minimal single-node topology (InstanceType t3.small.search, InstanceCount 1, DedicatedMasterEnabled false, ZoneAwarenessEnabled false, EBSOptions gp3 10 GiB), EngineVersion OpenSearch_2.11, AccessPolicies allowing this account's principals es:* on the domain; wait for Processing=false and read DomainStatus.Endpoint.
2. Create an index with a `text` field and index a few documents through the SigV4-signed REST data plane.
3. Cause 1: POST /<index>/_update_by_query with {"query":...,"script":...} -> observe HTTP 400 'no handler found' instead of HTTP 200 with the by-query report.
4. Cause 2: open a PIT (POST /<index>/_search/point_in_time?keep_alive=1m), then POST /<index>/_search with body {"pit":{"id":"not-a-pit-id"}} -> observe HTTP 404 search_context_missing_exception instead of HTTP 400.
5. Cause 3: index a document with text field `code` = "Alpha Beta", then POST /<index>/_search with {"query":{"term":{"code":"Alpha Beta"}}} -> observe 1 hit instead of 0.
6. Cause 4: POST /<index>/_search with a terms aggregation on a keyword field carrying "order":{"_key":"asc"} over keys with unequal doc counts -> observe buckets in doc-count order instead of key order.
7. Cause 5: issue several _bulk batches concurrently from multiple threads against the same endpoint -> observe HTTP 503 with the plain body 'server busy' for some batches instead of HTTP 200 with `items`.
8. Cause 6: DELETE /<index>, then POST /<index>/_close -> observe HTTP 400 'no handler found' instead of HTTP 404 index_not_found_exception with reason `no such index [<index>]`.
