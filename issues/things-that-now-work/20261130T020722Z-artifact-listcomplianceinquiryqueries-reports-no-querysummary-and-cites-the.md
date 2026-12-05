Issue-Source: trace-sweep-divergence
Issue-Trace: artifact-compliance-inquiry-basic-workflow
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: artifact-compliance-inquiry-basic-workflow
Issue-Shape-Id: com.amazonaws.artifact#Artifact
Issue-Key: artifact|ListComplianceInquiryQueries|2xx->2xx|$.queries[*]
Issue-Key: artifact|ListComplianceInquiryQueries|2xx->2xx|$.queries[*].citations[*].sourceLink
Issue-Commit: 1e02b32a3b82104f31a203094409263b128a8e87

# artifact ListComplianceInquiryQueries reports no QuerySummary and cites the wrong source link

## Resolution (cause 2 fixed; cause 1 declined as a generated per-run value)

Cause 2 is FIXED, and the replay key `$.queries[*].citations[*].sourceLink` is reported fixed. A
compliance answer is no longer retrieved over the Artifact report catalog: a catalog report is served
to an entitled account through this API under a term document and is published at no locator anyone
can follow, so a citation of one could only carry a page it is not the document of. The answer plane
now retrieves over the published compliance material the service holds
(`src/state/compliance_sources.rs`), one row per published document carrying the title it is published
under, the locator it is published at and the passages of its text this emulator quotes; a citation's
three members are all read off ONE such row, so its `sourceLink` locates the document its
`sourceContent` was quoted from and its `sourceLabel` names. `Report::source_link` and its seed
column, which supplied one programme landing page per catalog row, are gone.

Cause 1 is DECLINED. The `QuerySummary` IS served: the replay compares the leaves inside
`$.queries[0]` and now reports every `citations[*].sourceLink` of that element as matching, which is
only possible for an element the comparator found in the served list; the element-level key stays
while a free-text member of it differs, and the member that differs is `response` — the answer AWS's
own model generated for that one run, which the replay withholds and no rule of the service produces.
Reproducing another system's generated prose is not something an emulator can derive from the request
or from its state, so it is not implemented; `query`, `queryIdentifier`, `status`, `statusMessage`,
`reviewType` and `createdAt` are all compared as leaves and none of them is reported.

The rule both halves are now pinned by lives in `tests/all/compliance_citation_locators.rs` (every
published source of the corpus, not only the one a recorded answer quotes) and in
`tests/all/inquiry_query_answers.rs`.

> _Note: this issue was identified against the code base at commit `1e02b32a3b82104f31a203094409263b128a8e87`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListComplianceInquiryQueries

## Description
The emulator answers AWS Artifact's compliance-inquiry query listing with HTTP 200 but a payload that does not contain the query record the recorded AWS response carries, and the citation links it would carry point at the wrong kind of source. TWO causes, both observed on the same replayed step (fixture artifact-compliance-inquiry-basic-workflow, step task#3), because one response carries both faults.

Cause 1 of 2: ListComplianceInquiryQueries returns no QuerySummary for an inquiry that owns one.
AWS: Smithy: ListComplianceInquiryQueries is `GET /v1/compliance-inquiry/listQueries` with required query parameter `complianceInquiryId` (InquiryId, @pattern ^compliance-inquiry-[a-zA-Z0-9]{16}$), @readonly, @paginated(items: queries, inputToken/outputToken: nextToken, pageSize: maxResults), success status 200, output ListComplianceInquiryQueriesResponse{queries: QueriesList, nextToken}. QueriesList members are QuerySummary, whose required members are queryIdentifier (Integer), query (LongStringAttribute), status (QueryStatus: PROCESSING|COMPLETED|FAILED), statusMessage (QueryStatusMessage) and createdAt (TimestampAttribute, date-time), with optional response, reviewType (HUMAN|AI), citations (CitationList) and updatedResponseVersions. Recorded behavior: once the inquiry created earlier in the workflow has been processed, this listing reports that inquiry's query as one QuerySummary, carrying its citations. AWS therefore reports a query the account submitted for the whole life of the inquiry; it does not report an empty page for an inquiry that exists.
Emulator: the replay verdict is `mismatch` with expected status 200 and actual status 200, and the diverging key is `$.queries[0]: missing (expected {'citations': [...], ...}, got None)` — the response is well-formed and 200, but index 0 of `queries` is absent, i.e. the emulator serves an empty query page for an inquiry it resolved successfully (an unresolvable inquiry would have been refused by the front door instead of answered 200).
Why: a client that submits a compliance inquiry and then enumerates its queries to read the answer gets nothing back. Every downstream step keyed off a QuerySummary — reading `response`, `status`/`statusMessage` to decide whether processing finished, submitting PutComplianceInquiryFeedback against a `queryIdentifier`, or exporting the inquiry — has no record to act on, so the inquiry surface is unusable against the emulator while it appears healthy (200, no error).
Fix: the ListComplianceInquiryQueries handler and the compliance-inquiry state it pages over — the page walk reads the inquiry's stored query collection, so either the create path is not persisting the submitted query onto the inquiry record or the clock-owed materialisation drops it before the page is cut. Hypothesis: the query records are not durably attached to the inquiry the listing resolves, since the handler itself unconditionally projects whatever that collection holds.
Traces: fixture artifact-compliance-inquiry-basic-workflow, step task#3 (divergence key service=artifact|ListComplianceInquiryQueries|status=200->200, key $.queries[0]). Components: services/service-com-amazonaws-artifact-artifact/src/ops/list_compliance_inquiry_queries.rs lines 220-244 (resolve the inquiry, then walk_page over inquiry.queries projecting query.to_summary()); services/service-com-amazonaws-artifact-artifact/src/state.rs (ComplianceInquiry::materialise / InquiryQuery::reported_answer, the transition that releases a query's answer).

Cause 2 of 2: Citation$sourceLink reports the emulator's catalog programme page instead of the published compliance source AWS cites.
AWS: Smithy: Citation has members sourceLabel (ShortStringAttribute), sourceContent (LongStringAttribute) and sourceLink (LongStringAttribute) — documented as the label of, content text from, and link to the compliance source. Recorded behavior only for the values: in the recorded response every citation of the query carries a sourceLink that is the URL of the published AWS compliance material the passage was quoted from, the same URL appears as that citation's sourceLabel, and sourceContent is prose quoted from that published page. The requirement is structural, not the literal URL: sourceLink must locate the published source the citation's sourceContent was quoted from and that its sourceLabel names, so the triple describes one real source document.
Emulator: the cluster's diverging key set additionally names `$.queries[0].citations[0].sourceLink`, `$.queries[0].citations[1].sourceLink` and `$.queries[0].citations[2].sourceLink` — every citation of the answer diverges on its link. The emulator does not retrieve over published compliance material at all: it synthesises the answer by free-text search over its own seeded Artifact report catalog and copies each matching catalog row's fixed programme-overview link into the citation, so sourceLink is a per-programme landing page chosen by the seed data rather than the locator of the source the quoted passage came from, and sourceLabel becomes the report's catalog name rather than the source the link resolves to.
Why: a client that follows a citation's sourceLink to verify or display the evidence behind a compliance answer is sent to a page that does not contain the quoted sourceContent, so the citation triple is internally inconsistent. Code that de-duplicates or groups citations by sourceLink collapses distinct sources onto one programme page, and any assertion that sourceLabel and sourceLink identify the same source fails.
Why this is net-new: the only other artifact divergence in this corpus (ListReports, fixture artifact-catalog-list-reports step task#1) is already owned by open issue 20261126T102444Z-artifact-listreports-omits-most-published-report-catalog-entries, which carries that exact replay key; it is deliberately not re-filed here. No open issue carries the compliance-inquiry replay key.
Fix: the compliance-inquiry answer producer (the citation assembly in the inquiry-answer state module) and the corpus it retrieves over — the citation's link must be the locator of the source its content was quoted from, which means the retrieval corpus must carry a per-source published locator rather than reusing one programme page per catalog row.
Traces: fixture artifact-compliance-inquiry-basic-workflow, step task#3 (keys $.queries[0].citations[0].sourceLink, $.queries[0].citations[1].sourceLink, $.queries[0].citations[2].sourceLink). Components: services/service-com-amazonaws-artifact-artifact/src/state/inquiry_answers.rs lines 248-260 (source_link: entry.source_link.clone() when the citation triple is assembled), lines 192-208 (AnswerCorpus::from_catalog copies Report::source_link into each corpus entry), line 40 (ANSWER_CITATION_CAPACITY = 3); services/service-com-amazonaws-artifact-artifact/src/state.rs lines 556-564 and 3310-3321 (Report::source_link and the seed rows that supply one programme link per row).

## Evidence
Replay of trace set simparity-wire-aws-v1 (11 fixtures, 31 steps, 29 passed, 2 mismatched, score 93.5%, emulator_up=true, bootstrap_signal=false).

Divergence cluster: service=artifact, operation=ListComplianceInquiryQueries, verdict=mismatch, fixture_id=artifact-compliance-inquiry-basic-workflow, step_key=task#3, affected=[artifact-compliance-inquiry-basic-workflow#task#3], stub_path empty, owned_by empty.

Expected status 200; actual status 200 — the divergence is entirely in the body.

Diverging keys reported for the cluster:
  $.queries[0]
  $.queries[0].citations[0].sourceLink
  $.queries[0].citations[1].sourceLink
  $.queries[0].citations[2].sourceLink

Detail, verbatim from the replay:
  $.queries[0]: missing (expected {'citations': [{'sourceContent': 'Amazon S3 is an AWS managed service, and third-party auditors regularly assess the security and compliance of it as part of multiple AWS compliance programs.', 'sourceLabel': 'https://aws.amazon.com/blogs/industries/fsi-services-spotlight-featuring-amazon-simple-storage-service-amazon-s3/', 'sourceLink': 'https://aws.amazon.com/blogs/industries/fsi-services-spotlight-featuring-amazon-simple-storage-service-amazon-s3/'}, {'sourceContent': 'Amazon S3 is in the scope of the following compliance programs. SOC 1,2,3; PCI; ISO/IEC 27001:2013, ...', 'sourceLabel': '<same published source URL>', 'sourceLink': '<same published source URL>'}, {'sourceContent': 'You can obtain corresponding compliance reports under an AWS non-disclosure agreement (NDA) through AWS Artifact.', 'sourceLabel': '<same published source URL>', 'sourceLink': '<same published source URL>'}, ...]}, got None)

Expected (AWS): HTTP 200 with queries[0] present — a QuerySummary for the inquiry's query, carrying its required queryIdentifier/query/status/statusMessage/createdAt plus the response and the citations supporting it, each citation's sourceLink locating the published source its sourceContent was quoted from and its sourceLabel names.
Actual (emulator): HTTP 200 with no element at queries[0] (empty query page) for an inquiry the handler resolved successfully; and where citations are compared, every citations[*].sourceLink diverges because the emulator's answer is retrieved over its own seeded Artifact report catalog and reports that catalog row's fixed programme-overview link (src/state/inquiry_answers.rs:257, `source_link: entry.source_link.clone()`) rather than the locator of the quoted source.

The second artifact divergence in this corpus (ListReports, artifact-catalog-list-reports#task#1, periodStart millisecond component dropped and most catalog rows missing) is already owned by open issue 20261126T102444Z-artifact-listreports-omits-most-published-report-catalog-entries, whose front matter carries Issue-Trace: artifact-catalog-list-reports / Issue-Step: task#1, so it is not re-filed.

## Steps to Reproduce
1. git clone the project repo and build/boot the emulator from that checkout.
2. Replay the wire fixture corpus simparity-wire-aws-v1 and look at fixture artifact-compliance-inquiry-basic-workflow.
3. The fixture drives the basic compliance-inquiry workflow against the artifact service: create a compliance inquiry carrying a query, let its clock-owed processing become due, then at step task#3 call ListComplianceInquiryQueries (GET /v1/compliance-inquiry/listQueries?complianceInquiryId=<the inquiry id minted in the earlier step>).
4. Observe the emulator answers HTTP 200 (the recorded status) but the body has no element at $.queries[0]: the `queries` list is empty, so the inquiry's QuerySummary — its queryIdentifier, query text, status/statusMessage, createdAt, response and citations — is never reported.
5. Observe that the citation links the same step compares also diverge: $.queries[0].citations[0..2].sourceLink. The emulator's answer path builds citations from its seeded report catalog and copies each row's fixed programme-overview link into sourceLink (services/service-com-amazonaws-artifact-artifact/src/state/inquiry_answers.rs:257), so a citation's link does not locate the source its sourceContent was quoted from or that its sourceLabel names, unlike the recorded response where sourceLabel and sourceLink are the published source the passage came from.
6. Re-replay artifact-compliance-inquiry-basic-workflow#task#3 after a fix: the step must report the inquiry's QuerySummary and every citation's sourceLink must locate the published source its sourceContent was quoted from.
