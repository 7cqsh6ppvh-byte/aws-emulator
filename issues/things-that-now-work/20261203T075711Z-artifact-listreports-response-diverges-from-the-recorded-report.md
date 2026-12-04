Issue-Source: trace-sweep-divergence
Issue-Trace: artifact-catalog-list-reports
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: artifact-catalog-list-reports
Issue-Shape-Id: com.amazonaws.artifact#Artifact
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-073F0fUCdVVNKJrF:3"].periodEnd
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-073F0fUCdVVNKJrF:3"].periodStart
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-0QjvdIs6Bsw4uPxb:2"].name
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-0QjvdIs6Bsw4uPxb:2"].periodStart
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-9pQ2mT8xLbV4sZ1c:2"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-Af3KdN7yRw2HqS5e:2"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-Bq7WmF3xTk9ZpL2a:2"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-C4tYhR8nJd6VxQ3b:1"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-D9kPzX2mLb7TnR4c:2"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-E2nVbK6yQw8MsZ5d:1"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-F6sJdL9xRt3WqN7e:1"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-G3mQfT7bXz5KpV8h:1"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-H8wRnP4cYk2JsL6m:1"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-J5zXkM9dVb3QtR7n:1"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-K7bNqS2fWx8LmT4p:2"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-L4dTvJ8hZn6RkQ9s:1"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-M2hXsL5bQw9TnF4j:2"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-N7kDvR3mYt8ZpB6c:1"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-P5qZmJ8hXc2VtL9d:3"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-Q8tBnW4fKz6RmS3h:1"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-R3vYkT9pLd5XnQ7b:2"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-S6mFqH2xVb8JtZ4n:1"]
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-T5xWnQ8dKb3VzL6p:3"]
Issue-Related: 20261130T193055Z-artifact-listreports-serves-a-subset-of-the-report.md
Issue-Commit: 9a3b72ee3f4dd574c73cc7b18ca99d92be7a85f5

# artifact ListReports response diverges from the recorded report catalog: truncated catalog, forced .000 timestamp fraction, altered report name

> _Note: this issue was identified against the code base at commit `9a3b72ee3f4dd574c73cc7b18ca99d92be7a85f5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListReports

## Description
GET /v1/report/list (ListReports) answers 200, but the body the emulator serves is not the catalog AWS serves: entries are missing, every ReportSummary timestamp is re-formatted, and at least one report name is rewritten. 3 causes, all on fixture artifact-catalog-list-reports step task#1.

Cause 1 of 3 — the served report catalog is a strict subset of the recorded one.
AWS: Smithy: ListReports (GET /v1/report/list, 200, output ListReportsResponse.reports: ReportsList of ReportSummary, paginated inputToken=nextToken/outputToken=nextToken/pageSize=maxResults, maxResults @range 1..300). The model does not enumerate the catalog contents, so recorded behavior only: the recorded response lists the whole AWS Artifact report catalog, one ReportSummary per published report version, each keyed by its arn (arn:aws:artifact:<region>::report/<reportId>:<version>) and carrying id, name, state, arn, version, description, periodStart, periodEnd, series, category, companyName, productName, acceptanceType.
Emulator: for a large number of the recorded arns the reports list contains no entry at all — the replay reports `missing (expected {...}, got None)` for each (e.g. the ReportSummary for arn:aws:artifact:us-east-1::report/report-CKWRe4CwVxUEA8yg:2 and arn:aws:artifact:us-east-1::report/report-EoPCqoQjoEEMygkU:1 are absent, and the cluster's key list names on the order of several hundred such absent arns).
Why: a client that lists the catalog to find a compliance report by series/category/name — the normal way AWS Artifact is used — simply cannot see most reports, so a subsequent GetReportMetadata/GetReport on a report that exists in AWS fails against the emulator and any inventory or agreement-acceptance flow built on the listing silently covers a fraction of the catalog.
Fix: the artifact service's seeded report catalog (the state the ListReports handler pages over) must contain every report version the recorded catalog carries, not a sample of it; if the handler truncates while paging, the paginated nextToken path in the ListReports handler is the second place to look.

Cause 2 of 3 — ReportSummary timestamps are re-serialized with a forced .000 fractional second.
AWS: Smithy: ReportSummary.periodStart and ReportSummary.periodEnd target TimestampAttribute with timestampFormat date-time (RFC3339 date-time on the wire). Recorded behavior for the actual values: the recorded catalog carries each report's timestamp exactly as stored, and for these reports that is second precision with no fractional part — 'periodEnd': '2025-10-31T00:00:00Z', 'periodStart': '2024-11-01T00:00:00Z', 'periodStart': '2025-10-01T00:00:00Z'. Other records in the same recorded catalog do carry a 3-digit fraction, so the requirement is that the serialized value reproduce the stored instant's precision, not that it be normalized to one fixed shape.
Emulator: every ReportSummary timestamp comes back with a hard-coded 3-digit fraction appended — '2025-10-31T00:00:00.000Z' where the recording has '2025-10-31T00:00:00Z', '2024-11-01T00:00:00.000Z' where it has '2024-11-01T00:00:00Z', '2025-10-01T00:00:00.000Z' where it has '2025-10-01T00:00:00Z'. Status is 200 in both cases; only the rendered timestamp text differs. These are not per-run clock values: they are fixed report-period boundaries from the catalog, so the difference is a serializer defect and not environment noise.
Why: clients that compare, de-duplicate, cache-key or snapshot-diff the periodStart/periodEnd strings (or that assert on a recorded fixture) see every report as changed, and a strict RFC3339 consumer expecting the AWS-rendered form gets a different string for the same instant.
Fix: the artifact ListReports output serializer for the date-time timestamp members of ReportSummary — render the stored instant without inventing a fractional-second component.

Cause 3 of 3 — a ReportSummary name does not match the recorded catalog.
AWS: Smithy: ReportSummary.name targets ShortStringAttribute, @length 1..256, @pattern ^[a-zA-Z0-9_\-\s]*$; recorded behavior only for the text itself — the recorded listing returns the report's published title verbatim.
Emulator: for the report at arn:aws:artifact:us-east-1::report/report-0QjvdIs6Bsw4uPxb:2 the cluster reports a value_mismatch on $.reports[...].name, i.e. the name served for that report version is not the recorded title.
Why: the report title is how a client (and a human picking a document) identifies a report; a rewritten or paraphrased title breaks name-based lookup and any assertion on the catalog text.
Fix: the artifact service's seeded report catalog entry for that report version — the name must be stored and returned as the recorded catalog spells it, not regenerated.

Related (does NOT cover this): open issue 20261130T193055Z-artifact-listreports-serves-a-subset-of-the-report.md describes the same operation, but this replay reports the cluster with an empty owned_by (no open issue carries its replay key for the key set now observed, which includes the ReportSummary.name mismatch), so it is filed net-new.

Traces: artifact-catalog-list-reports#task#1 (ListReports, expected 200, actual 200, verdict mismatch).

## Evidence
Fixture artifact-catalog-list-reports, step task#1, operation ListReports, verdict mismatch, expected_status 200 / actual_status 200, affected_count 1, owned_by [], stub_path "".

Timestamp formatting (expected -> actual):
  $.reports[arn="arn:aws:artifact:us-east-1::report/report-5eevElBv6MyRmQsD:7"].periodEnd: '2025-10-31T00:00:00Z' -> '2025-10-31T00:00:00.000Z'
  $.reports[arn="arn:aws:artifact:us-east-1::report/report-5eevElBv6MyRmQsD:7"].periodStart: '2024-11-01T00:00:00Z' -> '2024-11-01T00:00:00.000Z'
  $.reports[arn="arn:aws:artifact:us-east-1::report/report-0c1IXmudeXuTlHJJ:3"].periodStart: '2025-10-01T00:00:00Z' -> '2025-10-01T00:00:00.000Z'
  (same shape reported for report-073F0fUCdVVNKJrF:3 .periodStart/.periodEnd and report-0QjvdIs6Bsw4uPxb:2 .periodStart)

Missing catalog entries (expected object present, got None), e.g.:
  $.reports[arn="arn:aws:artifact:us-east-1::report/report-CKWRe4CwVxUEA8yg:2"] — expected acceptanceType PASSTHROUGH, category 'Alignment Documents', companyName AWS, id report-CKWRe4CwVxUEA8yg, series 'Laws and Regulations', state PUBLISHED, version 2, visibility PUBLIC
  $.reports[arn="arn:aws:artifact:us-east-1::report/report-EoPCqoQjoEEMygkU:1"] — expected a Certifications and Attestations ACR entry
  the cluster's divergence key list enumerates several hundred further whole-entry absences (report-0nXRsThNM4eHtuyn:4, report-0rFcyFMKMKeV4r7E:1, report-0tuV14iFC4pwSHN8:1, ... report-tQN2Z2hlb3pFUHXb:6).

Name mismatch:
  $.reports[arn="arn:aws:artifact:us-east-1::report/report-0QjvdIs6Bsw4uPxb:2"].name (value_mismatch).

Model facts used: ListReports GET /v1/report/list -> 200, output reports: ReportsList<ReportSummary>, @paginated(items=reports); ReportSummary.periodStart/.periodEnd: TimestampAttribute, timestampFormat date-time; ReportSummary.name: ShortStringAttribute @length 1..256 @pattern ^[a-zA-Z0-9_\-\s]*$.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus simparity-wire-aws-v1 (replay_wire_corpus).
2. Fixture artifact-catalog-list-reports, step task#1 issues the recorded ListReports call: GET /v1/report/list on the artifact endpoint with SigV4, no maxResults/nextToken.
3. Compare the 200 body to the recorded one: (a) index both sides by $.reports[*].arn and diff the key sets — the emulator's set is a strict subset, several hundred recorded arns have no entry; (b) read periodStart/periodEnd on any entry that is present — the emulator appends '.000' to instants the recording renders at second precision; (c) read $.reports[arn="arn:aws:artifact:us-east-1::report/report-0QjvdIs6Bsw4uPxb:2"].name — it differs from the recorded title.
4. Re-replay artifact-catalog-list-reports#task#1 after the fix; the step must pass with no missing entries, no value_mismatch on name, and timestamps rendered exactly as recorded.
