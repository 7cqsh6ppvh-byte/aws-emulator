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
Issue-Key: artifact|ListReports|2xx->2xx|$.reports[arn="arn:aws:artifact:us-east-1::report/report-7g5j2DTVeNXWx7St:1"].periodStart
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
Issue-Related: 20261126T102444Z-artifact-listreports-omits-most-published-report-catalog-entries.md
Issue-Commit: da75594961fe0d07e558f272ab96f100e70a5cf7

# artifact ListReports serves a truncated report catalog and seconds-precision date-time values

> _Note: this issue was identified against the code base at commit `da75594961fe0d07e558f272ab96f100e70a5cf7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListReports

## Description
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout found 1 net-new wire divergence on the artifact service (the run's other cluster, ListComplianceInquiryQueries on artifact-compliance-inquiry-basic-workflow#task#3, is reported owned_by an open issue and is NOT re-filed here). 1 cause.

=== Cause 1 of 1: ListReports returns only a small subset of the published report catalog, and renders TimestampAttribute members without their fractional-second group (fixture artifact-catalog-list-reports, step task#1) ===

AWS: Smithy (services/service-com-amazonaws-artifact-artifact/smithy-model/com-amazonaws-artifact-artifact.json): ListReports is GET /v1/report/list with http code 200, @readonly, input { maxResults (httpQuery maxResults, @range 1..300), nextToken (httpQuery nextToken, @length 1..2048) }, output { reports: ReportsList, nextToken: NextTokenAttribute @length 1..2048 }, and @paginated(inputToken: nextToken, outputToken: nextToken, pageSize: maxResults, items: "reports"); modeled errors AccessDeniedException 403, ValidationException 400, ResourceNotFoundException 404, ServiceQuotaExceededException 402, ThrottlingException 429, InternalServerException 500. ReportsList is a list of ReportSummary, whose members are id -> ReportId (@pattern ^report-[a-zA-Z0-9]{16}$), arn -> LongStringAttribute (@length 1..2048, @pattern ^[^<>]*$), version -> VersionAttribute (long, @range min 1), name/series/category/companyName/productName -> ShortStringAttribute (@length 1..256), description -> LongStringAttribute (@length 1..2048), state -> PublishedState, uploadState -> UploadState, acceptanceType -> AcceptanceType, statusMessage, and periodStart/periodEnd -> TimestampAttribute with @timestampFormat date-time (smithy_query shape TimestampAttribute: timestamp, timestampFormat date-time). The model fixes the response shape and the wire rendering of its timestamps, not the catalog's content, so for the content this is recorded behavior only: the recorded 200 response enumerates the published report catalog - one ReportSummary per PUBLISHED report resource, each keyed by an arn of the form arn:aws:artifact:<region>::report/<reportId>:<version> - with every member of an entry read from the stored metadata of the report that entry's id/arn/version identifies, and the listing divided into nextToken pages (bounded per page by maxResults) rather than silently truncated. The recording renders periodStart/periodEnd as an RFC 3339 date-time with a three-digit fractional-second group and a Z offset (YYYY-MM-DDTHH:MM:SS.mmmZ): the '.mmm' group and the 'T'/'Z' literals are fixed text of that rendering, while the particular instant, report id, arn, version and name in any one entry are catalog content keyed by the report resource and are not themselves the requirement.

Emulator: the call answers HTTP 200 (expected_status 200, actual_status 200 - there is no status, error code or error message divergence in this cause), but the served reports list diverges in two ways. (a) Catalog entries are absent: recorded entries have no counterpart in the served list and are reported as member-less whole-entry paths, e.g. verbatim from the replay detail `$.reports[arn="arn:aws:artifact:us-east-1::report/report-CKWRe4CwVxUEA8yg:2"]: missing (expected {'acceptanceType': 'PASSTHROUGH', 'category': 'Alignment Documents', 'companyName': 'AWS', 'id': 'report-CKWRe4CwVxUEA8yg', 'series': 'Laws and Regulations', 'state': 'PUBLISHED', 'version': 2, 'periodStart': '2023-06-01T00:00:00.000Z', ...}, got None)` and the same for `.../report-EoPCqoQjoEEMygkU:1`. The cluster's normalized divergence key repeats hundreds of such whole-entry paths (report-0nXRsThNM4eHtuyn:4, report-0rFcyFMKMKeV4r7E:1, report-0tuV14iFC4pwSHN8:1, report-LIE0oFai46aosWjf:58, report-fKrDN0SZZokcr6rx:29, report-pMuIoxgVQUTXLcGa:30, ...), so what is served is a small subset of the catalog rather than one page of it. (b) The date-time members that ARE served lose their fractional second: `$.reports[arn="arn:aws:artifact:us-east-1::report/report-7g5j2DTVeNXWx7St:1"].periodStart: value_mismatch (expected '2024-11-01T00:00:00.000Z', got '2024-11-01T00:00:00Z')` - the instant agrees and only the three-digit fractional-second group is dropped - and the divergence key names the same member on further entries (report-073F0fUCdVVNKJrF:3 .periodStart and .periodEnd, report-0QjvdIs6Bsw4uPxb:2 .periodStart), plus report-0QjvdIs6Bsw4uPxb:2 .name, so an entry that IS served can still carry a name that is not the stored name for its arn. Replay reports this cluster with service=artifact, stub_path="" and owned_by=[] - it is neither blocked by an unimplemented operation nor owned by an open issue. Hypothesis: the artifact service's state seeds only a handful of report resources (and/or the handler truncates the list instead of paging it), and the ReportSummary serializer formats TimestampAttribute with a seconds-precision date-time writer.

Why: a client relying on AWS's behavior cannot enumerate the compliance report catalog. Compliance automation and report pickers that page ListReports to exhaustion and then call GetReport by id never see most published reports, so a caller looking for a particular document finds nothing to request or download, and inventory/diff jobs conclude those documents were withdrawn. An entry whose name is not the stored name for its arn is presented under the wrong title. Dropping the fractional-second group makes periodStart/periodEnd unequal as strings to the same instant as AWS serializes it, so string comparisons, cache keys and golden-response assertions over the reporting period fail even for entries that are otherwise correct.

Fix: the ListReports handler and the seeded report catalog in the artifact service's state - every PUBLISHED report resource must be enumerable across the operation's nextToken pages (bounded per page by maxResults, @range 1..300), and each ReportSummary member must be read from the stored report that the entry's id/arn/version identifies - plus the ReportSummary serializer's TimestampAttribute rendering, which must emit the date-time with its three-digit fractional-second component for periodStart and periodEnd (and for every other TimestampAttribute member of this service).

Related open issue (does NOT cover this cluster per replay, which reports owned_by=[]): 20261126T102444Z-artifact-listreports-omits-most-published-report-catalog-entries.md describes the same ListReports behavior and carries the same fixture/step; this filing re-binds the cluster to its verbatim replay key so the fix is gated on re-replaying it.

Traces: artifact-catalog-list-reports#task#1 (ListReports, verdict mismatch, 200 -> 200, affected_count 1).

## Evidence
Replay summary: trace_set_id simparity-wire-aws-v1, emulator_up=true, bootstrap_signal=false, 11 fixtures replayed, 31 steps, 29 passed, 2 mismatched, 0 errored, 0 blocked, score_pct 93.5, divergence_count 2.

Cause 1 - fixture artifact-catalog-list-reports, step task#1, service artifact, operation ListReports, verdict mismatch, expected_status 200, actual_status 200, affected_count 1, affected [artifact-catalog-list-reports#task#1], stub_path "", owned_by [].
Expected (recorded AWS) vs actual (emulator), per diverging JSON path:
  $.reports[arn="arn:aws:artifact:us-east-1::report/report-7g5j2DTVeNXWx7St:1"].periodStart -> expected '2024-11-01T00:00:00.000Z', got '2024-11-01T00:00:00Z' (value_mismatch; the instant agrees, only the three-digit fractional-second group of the date-time rendering is missing)
  $.reports[arn="arn:aws:artifact:us-east-1::report/report-CKWRe4CwVxUEA8yg:2"] -> expected the full ReportSummary (id report-CKWRe4CwVxUEA8yg, version 2, state PUBLISHED, series 'Laws and Regulations', category 'Alignment Documents', acceptanceType PASSTHROUGH, periodStart '2023-06-01T00:00:00.000Z'), got None - entry absent
  $.reports[arn="arn:aws:artifact:us-east-1::report/report-EoPCqoQjoEEMygkU:1"] -> expected the full ReportSummary (id report-EoPCqoQjoEEMygkU, version 1, category 'Certifications and Attestations', acceptanceType PASSTHROUGH, periodStart '2024-11-01T00:00:00.000Z'), got None - entry absent
Divergence key (abridged): service=artifact|ListReports|status=200->200|keys=$.reports[arn=".../report-073F0fUCdVVNKJrF:3"].periodEnd, ....periodStart, $.reports[arn=".../report-0QjvdIs6Bsw4uPxb:2"].name, ....periodStart, then hundreds of member-less whole-entry paths: report-0nXRsThNM4eHtuyn:4, report-0rFcyFMKMKeV4r7E:1, report-0tuV14iFC4pwSHN8:1, report-1KaYpOBS1YqdkgLq:2, report-2qxiJVQcB8Y6i4h4:11, report-LIE0oFai46aosWjf:58, report-fKrDN0SZZokcr6rx:29, report-pMuIoxgVQUTXLcGa:30, ...

Model evidence consulted (smithy_query, services/service-com-amazonaws-artifact-artifact/smithy-model/com-amazonaws-artifact-artifact.json):
  - ListReports: http { method GET, uri /v1/report/list, code 200 }, readonly, input { maxResults httpQuery @range 1..300, nextToken httpQuery @length 1..2048 }, output { reports: ReportsList, nextToken: NextTokenAttribute @length 1..2048 }, paginated { inputToken nextToken, outputToken nextToken, pageSize maxResults, items reports }; errors AccessDeniedException(403), InternalServerException(500), ResourceNotFoundException(404), ServiceQuotaExceededException(402), ThrottlingException(429), ValidationException(400).
  - ReportsList: list of ReportSummary.
  - ReportSummary: id -> ReportId @pattern ^report-[a-zA-Z0-9]{16}$; arn -> LongStringAttribute @length 1..2048 @pattern ^[^<>]*$; version -> VersionAttribute long @range min 1; name/series/category/companyName/productName -> ShortStringAttribute @length 1..256; description -> LongStringAttribute @length 1..2048; state -> PublishedState; uploadState -> UploadState; acceptanceType -> AcceptanceType; statusMessage -> StatusMessage; periodStart/periodEnd -> TimestampAttribute @timestampFormat date-time.
  - TimestampAttribute: timestamp with @timestampFormat date-time.

## Steps to Reproduce
Cause 1 (ListReports - fixture artifact-catalog-list-reports, step task#1):
1. Boot the emulator built from this checkout and point an AWS Artifact client (or plain HTTPS) at its data listener.
2. Call ListReports: GET /v1/report/list, following nextToken until no token is returned, collecting every entry across all pages.
3. The call answers HTTP 200. Diff the set of entry arns returned against the recorded catalog: recorded arns such as arn:aws:artifact:us-east-1::report/report-CKWRe4CwVxUEA8yg:2, .../report-EoPCqoQjoEEMygkU:1, .../report-0nXRsThNM4eHtuyn:4 and .../report-LIE0oFai46aosWjf:58 appear in no page - the served list is a small subset of the published catalog, not one page of it.
4. For an arn the emulator DOES return - e.g. .../report-7g5j2DTVeNXWx7St:1 - read .periodStart: it is serialized as a date-time WITHOUT the fractional-second group ('2024-11-01T00:00:00Z' where the recording has '2024-11-01T00:00:00.000Z'). Repeat for .../report-073F0fUCdVVNKJrF:3 (.periodStart and .periodEnd) and .../report-0QjvdIs6Bsw4uPxb:2 (.periodStart, and .name, which is not the stored name for that arn).
5. Expected: the listing enumerates every PUBLISHED report of the stored catalog across its nextToken pages (bounded per page by maxResults, @range 1..300); each ReportSummary member equals the stored metadata of the report that entry's id/arn/version identifies; and periodStart/periodEnd are rendered as @timestampFormat date-time including the three-digit fractional-second component.
6. Re-replay fixture artifact-catalog-list-reports step task#1 to confirm the cluster passes.
