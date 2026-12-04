Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: artifact.get-report-term-token-cross-resource-rejected
Issue-Shape-Id: com.amazonaws.artifact#Artifact
Issue-Key: artifact.get-report-term-token-cross-resource-rejected|run#4|AssertionError|raise AssertionError("no EXPLICIT/PUBLISHED report found in the first 300 catalog entries")
Issue-Commit: beb22eb63c1aa896cdf5f56c361bddfb428a27e5

# artifact report catalog contains no EXPLICIT-acceptance report, so the click-through term-acceptance class of ListReports/GetTermForReport/GetReport cannot be reached at all (1 cause)

> _Note: this issue was identified against the code base at commit `beb22eb63c1aa896cdf5f56c361bddfb428a27e5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListReports

## Description
Replay of the behavioral suite against the emulator built from this checkout produced 1 failing check on the artifact service. This issue carries 1 cause.

=== Cause 1 of 1: every entry of the served report catalog carries acceptanceType=PASSTHROUGH, so no EXPLICIT/PUBLISHED report exists for a client to accept a term for and the GetTermForReport/GetReport term-token path for click-through reports is unreachable (check artifact.get-report-term-token-cross-resource-rejected) ===

AWS: Smithy (services/service-com-amazonaws-artifact-artifact/smithy-model/com-amazonaws-artifact-artifact.json). ListReports is GET /v1/report/list, code 200, @readonly, @paginated(inputToken: nextToken, outputToken: nextToken, pageSize: maxResults, items: "reports"); input maxResults @httpQuery @range 1..300, nextToken @httpQuery @length 1..2048; output reports: ReportsList (list of ReportSummary), nextToken. ReportSummary carries state -> PublishedState enum (values PUBLISHED, UNPUBLISHED) and acceptanceType -> AcceptanceType enum, whose values the model documents as PASSTHROUGH ("Do not require explicit click-through acceptance of the Term associated with this Report") and EXPLICIT ("Require explicit click-through acceptance of the Term associated with this Report."). GetTermForReport is GET /v1/report/getTermForReport (reportId @required @pattern ^report-[a-zA-Z0-9]{16}$, optional reportVersion) and answers { documentPresignedUrl, termToken }; GetReport is GET /v1/report/get (reportId @required, termToken @required @length 1..256, optional reportVersion) and answers { documentPresignedUrl }, with ValidationException modelled at HTTP 400 (members message @required, reason @required, fieldList). The model fixes the shape of a catalog entry and that AcceptanceType has an EXPLICIT member, but it does not fix the catalog's content, so for the content this is recorded behavior only: the recording the check was taken from enumerates a published catalog of ~398 reports in which both acceptance types occur — the check's own comment records that acceptanceType and state are the only ReportSummary fields the live listing populates for filtering, and it expects at least one, in fact at least two with distinct term documents, EXPLICIT+PUBLISHED entries within the first 300 catalog entries. On real AWS the EXPLICIT class is the normal case for the certification/attestation documents whose term must be click-through accepted before download, and pairing report A with a termToken minted under a different term document is refused 400 ValidationException with message "The provided token is invalid." — that sentence is fixed text with no variable part, and the only request-derived values in the exchange are the reportId and the termToken.

Emulator: the catalog the emulator serves holds no EXPLICIT entry whatsoever, so the check cannot even construct its subject and aborts before any GetTermForReport/GetReport call: AssertionError("no EXPLICIT/PUBLISHED report found in the first 300 catalog entries") after paging ListReports with maxResults=100 up to 300 entries. The seed confirms this is unconditional and not a paging artefact: services/service-com-amazonaws-artifact-artifact/src/state.rs seed_catalog() (around line 3341) builds the whole catalog from programme_reports::SEED chained with accessibility_reports::ACCESSIBILITY_SEED, and every row in both sets is PASSTHROUGH — programme_reports.rs rows report-073F0fUCdVVNKJrF (line 62) and report-5eevElBv6MyRmQsD (line 108) both set acceptance_type: ACCEPTANCE_TYPE_PASSTHROUGH, and accessibility_reports.rs sets one shared ACCESSIBILITY_ACCEPTANCE = "PASSTHROUGH" (line 54) for every row of that class. state.rs defines ACCEPTANCE_TYPE_EXPLICIT (line 488) but no seeded report uses it. The catalog is also far smaller than the recorded one (five report resources against the recording's ~398), which is the same undersized-catalog condition the open issue 20261130T193055Z-artifact-listreports-serves-a-subset-of-the-report.md reports for the wire corpus; the suite reports this check with no owner and no stub path, so that issue does not cover it, and this filing adds the acceptance-type dimension it does not state: even a correctly paged subset is unusable here because the subset contains none of the EXPLICIT class. Because the catalog never yields a candidate, the downstream refusal the check exists to verify — GetReport(reportId=A, termToken minted for a report under a different term) answering 400 ValidationException with message "The provided token is invalid." while the correctly paired (A, A's token) answers 200 with a documentPresignedUrl — was never exercised, so its status, error code and message remain unverified rather than observed-wrong.

Why: a client relying on AWS's behavior cannot exercise click-through term acceptance at all. Compliance tooling that lists the catalog, filters acceptanceType == EXPLICIT to decide which documents need a term shown to a human, then calls GetTermForReport and GetReport, finds an empty candidate set and concludes no AWS Artifact document requires acceptance — the opposite of AWS, where the certifications and attestations that most need the acceptance receipt are in that class. The negative path that protects those documents (a termToken minted under one term document must not unlock a report governed by another) is equally unreachable, so an integration can neither confirm it is enforced nor regression-test it, and a reviewer reading a green run concludes the acceptance gate works when nothing ever asked for it.

Fix: the seeded report catalog in the artifact service's state — the programme-report and accessibility-report seed sets and the catalog builder that materialises them — must include published reports of BOTH AcceptanceType values, with at least two EXPLICIT+PUBLISHED reports governed by DISTINCT term documents so a token minted under one term is a cross-term token for the other, and the ListReports handler must enumerate them across its nextToken pages bounded by maxResults. Once a candidate exists, the GetReport handler's term-grant check (the state's grant/term-coverage rule) and its ValidationException serializer must be confirmed to refuse a cross-term pairing with HTTP 400, code ValidationException and the exact message "The provided token is invalid." while the correctly paired call still answers 200 with documentPresignedUrl. File and line citations for the seed sets are under Traces.

Traces: behavioral check artifact.get-report-term-token-cross-resource-rejected (verdict mismatch). Code read while diagnosing: services/service-com-amazonaws-artifact-artifact/src/state.rs lines 488-492 (the two AcceptanceType constants) and 3341-3390 (seed_catalog); services/service-com-amazonaws-artifact-artifact/src/state/programme_reports.rs lines 50-170 (rows at lines 62 and 108); services/service-com-amazonaws-artifact-artifact/src/state/accessibility_reports.rs line 54. Related open issue, which does not cover this check: 20261130T193055Z-artifact-listreports-serves-a-subset-of-the-report.md.

## Evidence
Behavioral suite summary: 22/23 passed (95.7%), 1 mismatched, 0 errored, 0 skipped, 0 unloadable; per-service: artifact 22/23 (96%), 1 failed.

Cause 1 — check artifact.get-report-term-token-cross-resource-rejected, verdict mismatch, group "overly-permissive", tags axis:rejection cap:c5 concern:negative-classes plane:control.

Failure, verbatim from the suite report:
  File "check_artifact_get_report_term_token_cross_resource_rejected.py", line 27, in run
    raise AssertionError("no EXPLICIT/PUBLISHED report found in the first 300 catalog entries")
  AssertionError: no EXPLICIT/PUBLISHED report found in the first 300 catalog entries

What the check does before that line: pages ListReports with maxResults=100 until nextToken is exhausted or 300 entries are seen, keeping entries where acceptanceType == "EXPLICIT" and state == "PUBLISHED". Its own comment records the recorded AWS catalog it was taken from: "ListReports' ReportSummary does not surface uploadState on real AWS (observed None on every entry of a 398-report catalog) -- acceptanceType/state are the only fields the list operation actually populates for filtering candidates." So the recording's catalog has ~398 entries and the check expects at least two EXPLICIT+PUBLISHED ones with different term documents inside the first 300. The emulator yields zero.

Expected vs actual:
  expected: ListReports pages contain >= 2 entries with acceptanceType=EXPLICIT and state=PUBLISHED whose GetTermForReport documentPresignedUrl paths differ; GetReport(reportId=A, termToken=A's token) -> 200 with a non-empty documentPresignedUrl; GetReport(reportId=A, termToken=B's token) -> HTTP 400, Error.Code "ValidationException", Error.Message exactly "The provided token is invalid." (fixed text, no variable part; the only request-derived values in the exchange are reportId and termToken).
  actual:   ListReports returns no entry at all with acceptanceType=EXPLICIT, so no GetTermForReport or GetReport call is made and neither the positive control nor the refusal is reached.

Source evidence that this is unconditional rather than a paging accident:
  services/service-com-amazonaws-artifact-artifact/src/state.rs:488 — pub const ACCEPTANCE_TYPE_EXPLICIT: &str = "EXPLICIT"; (defined, used by no seed row)
  services/service-com-amazonaws-artifact-artifact/src/state.rs:3341 — fn seed_catalog() { SEED.iter().chain(accessibility_reports::ACCESSIBILITY_SEED.iter()) ... acceptance_type: seed.acceptance_type.to_string() }
  services/service-com-amazonaws-artifact-artifact/src/state/programme_reports.rs:62 — acceptance_type: ACCEPTANCE_TYPE_PASSTHROUGH (report-073F0fUCdVVNKJrF)
  services/service-com-amazonaws-artifact-artifact/src/state/programme_reports.rs:108 — acceptance_type: ACCEPTANCE_TYPE_PASSTHROUGH (report-5eevElBv6MyRmQsD)
  services/service-com-amazonaws-artifact-artifact/src/state/accessibility_reports.rs:54 — const ACCESSIBILITY_ACCEPTANCE: &str = "PASSTHROUGH"; (shared by every row of that class)

Model evidence consulted (smithy_query on services/service-com-amazonaws-artifact-artifact/smithy-model/com-amazonaws-artifact-artifact.json):
  - ListReports: GET /v1/report/list, 200, @readonly, @paginated{nextToken/nextToken/maxResults/reports}; maxResults @range 1..300; errors AccessDeniedException(403), ValidationException(400), ResourceNotFoundException(404), ServiceQuotaExceededException(402), ThrottlingException(429), InternalServerException(500).
  - AcceptanceType: enum [PASSTHROUGH, EXPLICIT]; EXPLICIT doc "Require explicit click-through acceptance of the Term associated with this Report."
  - PublishedState: enum [PUBLISHED, UNPUBLISHED].
  - ReportSummary: id, name, state, arn, version, uploadState, description, periodStart, periodEnd, series, category, companyName, productName, statusMessage, acceptanceType.
  - GetTermForReport: GET /v1/report/getTermForReport, in {reportId @required, reportVersion}, out {documentPresignedUrl, termToken}; ValidationException httpError 400.
  - GetReport: GET /v1/report/get, in {reportId @required, reportVersion, termToken @required @length 1..256}, out {documentPresignedUrl}; ValidationException httpError 400 with members message @required, reason @required, fieldList.

## Steps to Reproduce
Cause 1 (check artifact.get-report-term-token-cross-resource-rejected):
1. Boot the emulator built from this checkout and point an AWS Artifact client at its data listener.
2. Call ListReports with maxResults=100 and follow nextToken until it is absent, collecting every entry.
3. Filter the collected entries for acceptanceType == "EXPLICIT" and state == "PUBLISHED". The result is EMPTY — every served entry is PASSTHROUGH — where the recorded AWS catalog (~398 entries) yields several within the first 300. The whole click-through acceptance class is therefore absent from the catalog.
4. Because of step 3 the rest of the exchange cannot be run. Once at least two EXPLICIT+PUBLISHED reports governed by DISTINCT term documents are served, continue: pick A, call GetTermForReport(reportId=A.id) and keep termToken_A plus the path part of documentPresignedUrl; walk the other EXPLICIT candidates calling GetTermForReport until one returns a different documentPresignedUrl path, and keep its termToken_B.
5. Call GetReport(reportId=A.id, termToken=termToken_A): expect HTTP 200 with a non-empty documentPresignedUrl (positive control).
6. Call GetReport(reportId=A.id, termToken=termToken_B): expect HTTP 400 with Error.Code "ValidationException" and Error.Message exactly "The provided token is invalid." — a 200, any other error code, or any other message is a further divergence.
