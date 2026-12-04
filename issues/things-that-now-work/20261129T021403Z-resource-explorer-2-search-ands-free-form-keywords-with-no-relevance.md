Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: resource-explorer-2.search-ranks-view-matching-more-keywords-first resource-explorer-2.search-unissued-next-token-rejected
Issue-Shape-Id: com.amazonaws.resourceexplorer2#ResourceExplorer
Issue-Key: resource-explorer-2.search-ranks-view-matching-more-keywords-first|_until#14|Timeout|seen = read()
Issue-Key: resource-explorer-2.search-unissued-next-token-rejected|run#17|AssertionError|assert message == expected, (
Issue-Commit: 16a7e211f4a184a7d811268beb50606b84db20bf

# Search ANDs free-form keywords with no relevance ranking, and refuses an unissued NextToken with a non-AWS message

> _Note: this issue was identified against the code base at commit `16a7e211f4a184a7d811268beb50606b84db20bf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Search

## Description
Two root causes in the resource-explorer-2 Search path. Both must be closed before submitting.

Cause 1 of 2: multi-keyword free-form search is treated as a logical AND and the result order carries no relevance ranking. Failing check: resource-explorer-2.search-ranks-view-matching-more-keywords-first.
AWS: Smithy models SearchInput$QueryString as "A string that includes keywords and filters that specify the resources that you want to include in the results... The search is completely case insensitive" (@length 0..1280, required) and points at the "Search query syntax reference for Resource Explorer" (https://docs.aws.amazon.com/resource-explorer/latest/userguide/using-search-query-syntax.html) for the grammar; the model itself does not state the keyword semantics, so for those this is recorded behavior only, as the behavioral check records it. Recorded behavior: with three resources in scope of the same filter term, a query of two free-form keywords where one resource's name/ARN contains BOTH keywords and the other two contain only ONE returns ALL THREE resources (free-form keywords are matched disjunctively, the filter terms still restricting), and orders them by relevance — the resource matching more keywords is at position 0, ahead of the two matching one, even though it is neither the first nor the last created and its name sorts between theirs. A query of the keyword that only one resource carries returns just that one resource. Resources$Count reflects the same match set.
Emulator: crate::state::query_matches (services/service-com-amazonaws-resourceexplorer2-resourceexplorer/src/state.rs) is `query.split_whitespace().all(|term| term_matches(term, resource))`, so EVERY free-form keyword must match. With the two-keyword query the emulator returns only the single resource whose name carries both keywords; the two resources carrying one keyword are dropped. Because that match set never becomes the full three, the check's poll for "all three views matched by the keyword query" never becomes satisfiable and the check ends at the harness timeout ("Check timed out after 60.0s") rather than reaching the ordering assertion. The emulator also imposes no relevance order at all: ops/search.rs emits results in the index-iteration order of state.indexed_resources, so even if the AND were relaxed the most-relevant resource would not be first.
Why: a client doing what Resource Explorer is for — typing several words to find a resource — gets an empty or near-empty answer from the emulator whenever its words do not all occur in one resource, instead of AWS's ranked union. Console-style "search as you type" and any client that takes Resources[0] as the best match reads the wrong resource or no resource, and Count under-reports the number of matching resources.
Fix: the query evaluator and the result ordering of the Search handler — crate::state::query_matches must distinguish free-form terms (free_form_term/is_filter_name already tell them apart) from filter terms, requiring all filter terms and accepting a resource that matches ANY free-form keyword, and the Search handler must order the matched resources by how many free-form keywords each matched (descending) before paginating. ListResources shares query_matches, so the change belongs in the shared evaluator, not duplicated per operation.
Traces: resource-explorer-2.search-ranks-view-matching-more-keywords-first.

Cause 2 of 2: an unissued/forged NextToken is refused with the emulator's own wording instead of AWS's message. Failing check: resource-explorer-2.search-unissued-next-token-rejected.
AWS: Smithy Search models NextToken (String @length 1..2048) and ValidationException (HTTP 400, "You provided an invalid value for one of the operation's parameters"). For a NextToken the operation never issued AWS answers HTTP 400 ValidationException with the message "The specified value for NextToken isn't valid." — that text is entirely fixed for this error class, carrying no value from the request or state (the member name NextToken is the parameter at fault). The error code is part of the contract and so is the message.
Emulator: the code is right (ValidationException) but the message is "NextToken is not a token this operation issued; omit it to start from the first page" — produced by the shared crate::state::paginate helper in src/state.rs, which hands its own prose to every paginated handler (the sibling out-of-range branch, "NextToken refers to a page that no longer exists; omit it to start from the first page", is the same defect in the same helper). The issued token still resumes correctly; only the refusal text diverges.
Why: clients and test suites match on the error message for pagination-token failures (retry/restart logic, log assertions, user-facing text). A client that recognises AWS's "The specified value for NextToken isn't valid." sees an unrecognised message and classifies a well-defined validation failure as unknown.
Fix: the validation/refusal wording behind the paginated handlers — crate::state::paginate's error strings (and therefore the ValidationException message the Search handler lifts them into) must be AWS's fixed text for an invalid NextToken rather than service-authored prose; the sibling paginated operations that call the same helper inherit the fix.
Traces: resource-explorer-2.search-unissued-next-token-rejected.

Neither cause overlaps the one open resource-explorer-2 issue (ListSupportedResourceTypes catalog contents), which concerns a different operation.

## Evidence
Cause 1 — check resource-explorer-2.search-ranks-view-matching-more-keywords-first, verdict mismatch: "Error: Check timed out after 60.0s". The check creates three views in one Region scoped by a shared tag filter (tag:sim2real=<run marker>): one named sim2real-aaa-<kwA>, one named sim2real-<kwA>-<kwB>, one named sim2real-zzz-<kwA>. It first confirms all three are searchable by the tag filter alone (that poll succeeds — the sibling check reaches its own post-indexing assertions), then polls Search with QueryString "<kwA> <kwB> tag:sim2real=<marker>" until the result set is all three, and asserts Resources[0] is the view whose name holds both keywords. AWS returns all three for that query with the both-keyword view first; the emulator's `all(|term| term_matches(...))` returns only the both-keyword view, so the awaited set never occurs and the check expires. Code: src/state.rs `pub fn query_matches(query, resource) -> bool { query.split_whitespace().all(|term| term_matches(term, resource)) }`; src/ops/search.rs filters with `query_matches(&input.query_string, resource) && query_matches(&view_filter, resource)` and paginates the survivors in iteration order, applying no ordering.

Cause 2 — check resource-explorer-2.search-unissued-next-token-rejected, verdict mismatch:
  AssertionError: a forged NextToken was refused with message 'NextToken is not a token this operation issued; omit it to start from the first page', expected "The specified value for NextToken isn't valid."
The check confirms a legitimately issued token resumes the listing, then calls Search(QueryString=<tag filter>, ViewArn=<view>, MaxResults=1, NextToken="bm90LWEtdG9rZW4tc2VhcmNoLWV2ZXItaXNzdWVk") — a value within NextToken's modelled 1..2048 length and never minted by Search. Expected: HTTP 400, Error.Code "ValidationException", Error.Message "The specified value for NextToken isn't valid." (fixed text, no per-request values). Actual: HTTP 400, Error.Code "ValidationException" (correct), Error.Message "NextToken is not a token this operation issued; omit it to start from the first page". Source: src/state.rs `paginate()` → `decode_page_token(kind, token).ok_or_else(|| "NextToken is not a token this operation issued; omit it to start from the first page".to_string())`, lifted into ValidationException by src/ops/search.rs.

## Steps to Reproduce
Cause 1:
1. Boot the emulator from this checkout; resource-explorer-2 answers (27/29 behavioral checks pass).
2. CreateIndex in the Region if absent and wait for State ACTIVE.
3. CreateView ViewName=<searcher> IncludedProperties=[{Name: tags}]; CreateView three more views tagged sim2real=<marker>, named sim2real-aaa-<kwA>, sim2real-<kwA>-<kwB>, sim2real-zzz-<kwA> (kwA/kwB two distinct nonce words).
4. Search(QueryString="tag:sim2real=<marker>", ViewArn=<searcher>, MaxResults=10) — all three views are returned (this works today).
5. Search(QueryString="<kwA> <kwB> tag:sim2real=<marker>", ViewArn=<searcher>, MaxResults=10). Emulator: only sim2real-<kwA>-<kwB> is returned. AWS: all three are returned, with sim2real-<kwA>-<kwB> at Resources[0].
6. Search(QueryString="<kwB> tag:sim2real=<marker>") — both AWS and the emulator return only the both-keyword view; this part already agrees.

Cause 2:
1. With the same index and a view that includes the tags property, create two views tagged sim2real=<marker>.
2. Search(QueryString="tag:sim2real=<marker>", ViewArn=<view>, MaxResults=1) and keep the returned NextToken; re-issuing it resumes at the second match (this works).
3. Search(QueryString="tag:sim2real=<marker>", ViewArn=<view>, MaxResults=1, NextToken="bm90LWEtdG9rZW4tc2VhcmNoLWV2ZXItaXNzdWVk").
4. Expected HTTP 400 ValidationException with Message "The specified value for NextToken isn't valid."; the emulator answers HTTP 400 ValidationException with Message "NextToken is not a token this operation issued; omit it to start from the first page".
5. The same helper backs the other paginated operations (ListViews, ListIndexes, ListResources, ListSupportedResourceTypes), so an unissued token there diverges in the same way.
