Issue-Source: trace-sweep-divergence
Issue-Trace: athena-batch-get-named-query-deleted-and-unknown-ids-unprocessed
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: athena-batch-get-named-query-deleted-and-unknown-ids-unprocessed athena-batch-get-query-execution-no-known-entry-rejected athena-catalog-list-application-dpu-sizes athena-service-catalog-metadata-and-workgroup-conflicts
Issue-Shape-Id: com.amazonaws.athena#AmazonAthena
Issue-Key: athena|BatchGetNamedQuery|2xx->2xx|$.UnprocessedNamedQueryIds[*]
Issue-Key: athena|BatchGetQueryExecution|4xx->2xx|$.AthenaErrorCode
Issue-Key: athena|BatchGetQueryExecution|4xx->2xx|$.ErrorCode
Issue-Key: athena|BatchGetQueryExecution|4xx->2xx|$.Message
Issue-Key: athena|BatchGetQueryExecution|4xx->2xx|$.__type
Issue-Key: athena|BatchGetQueryExecution|4xx->2xx|status
Issue-Key: athena|ListApplicationDPUSizes|2xx->2xx|$.ApplicationDPUSizes[*]
Issue-Commit: 9a3b72ee3f4dd574c73cc7b18ca99d92be7a85f5

# athena: 3 net-new wire causes — batch-get unprocessed-entry message text, all-unknown BatchGetQueryExecution answers 200, ListApplicationDPUSizes catalog wrong

> _Note: this issue was identified against the code base at commit `9a3b72ee3f4dd574c73cc7b18ca99d92be7a85f5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetNamedQuery

## Description
Three independent root causes in the athena emulator, each found by replaying the wire corpus. All three must be closed before this issue is submitted.

=== Cause 1 of 3: BatchGetNamedQuery's UnprocessedNamedQueryIds ErrorMessage is re-worded ===
AWS: Smithy (com.amazonaws.athena#AmazonAthena): BatchGetNamedQuery input NamedQueryIds (required, @length min 1 max 50); output UnprocessedNamedQueryIds targets a list of UnprocessedNamedQueryId { NamedQueryId, ErrorCode, ErrorMessage } — "Information about a named query ID that could not be processed", ErrorMessage being "The error message returned when the processing request for the named query failed". Recorded behavior for the message itself: an id that names no named query (one deleted, one never created) is reported with ErrorCode NAMED_QUERY_NOT_FOUND and ErrorMessage of the form "NamedQuery <id> was not found" — the fixed text is "NamedQuery " and " was not found", and the only variable part is the id, echoed verbatim from the request. The call itself stays HTTP 200.
Emulator: status and ErrorCode are right (200, NAMED_QUERY_NOT_FOUND) but the message template differs: it emits "NamedQuery: <id> does not exist" — an inserted colon after the noun and "does not exist" in place of "was not found". Both unprocessed entries of the replayed batch diverge this way.
Why: the error message is part of the contract for a partial-failure entry. A client (or a test harness, or a log-based alarm) that distinguishes "this id is gone" from other per-entry failures by AWS's message text never matches, so a deleted named query is misclassified even though the batch call succeeded.
Fix: the BatchGetNamedQuery handler/serializer that builds UnprocessedNamedQueryId entries — the not-found ErrorMessage template.
Traces: athena-batch-get-named-query-deleted-and-unknown-ids-unprocessed#task#6

=== Cause 2 of 3: BatchGetQueryExecution answers HTTP 200 for a batch in which no id resolves, instead of refusing it ===
AWS: Smithy: BatchGetQueryExecution input QueryExecutionIds (required, @length min 1 max 50); modeled errors InvalidRequestException (client, HTTP 400) and InternalServerException (server, 500). Recorded behavior for the all-unknown case: when NOT ONE requested id names an existing execution, the whole call is refused with HTTP 400, __type/ErrorCode/AthenaErrorCode-bearing body — __type "InvalidRequestException", ErrorCode "INVALID_INPUT", AthenaErrorCode "INVALID_INPUT" — and Message "At least one valid query execution Id is required." (entirely fixed text, no request- or state-derived part). A MIXED batch still answers 200 with the resolvable ids under QueryExecutions and the rest under UnprocessedQueryExecutionIds.
Emulator: the all-unknown batch answers HTTP 200 and no error body at all ($.__type, $.ErrorCode, $.AthenaErrorCode and $.Message are all absent); the ids are simply listed as unprocessed. Three consecutive steps of the fixture diverge identically.
Why: a caller that reads 200 as "the batch was processed" treats a wholly unresolvable batch as a valid empty result and never surfaces the bad input, where on AWS the same call is a 400 that aborts its lookup path and is retried/reported.
Fix: the BatchGetQueryExecution handler's request validation — the all-unknown case must be refused with InvalidRequestException/INVALID_INPUT before the per-id partial-failure list is built.
Note: the open BEHAVIORAL issue 20261127T092512Z-athena-8-net-new-causes-batchgetqueryexecution-never-refuses.md describes the same emulator defect as its Cause 1, but it carries only behavioral check ids and no wire replay key, so this wire divergence is filed here with the fixture binding a fixer can re-replay.
Traces: athena-batch-get-query-execution-no-known-entry-rejected#task#1 (also task#2, task#3)

=== Cause 3 of 3: ListApplicationDPUSizes serves a one-row placeholder catalog instead of the Spark application runtimes ===
AWS: Smithy: ListApplicationDPUSizes output ApplicationDPUSizes targets a list of ApplicationDPUSizes { ApplicationRuntimeId (NameString, @length 1..128), SupportedDPUSizes (list of int) } — "Contains the application runtime IDs and their supported DPU sizes"; the member doc gives "Athena notebook version 1" only as an EXAMPLE, not as the catalog's content. Recorded behavior otherwise: the operation enumerates every supported Spark application runtime as its own row — the recording returns three rows, one per coordinator/server/worker runtime id, each with its supported DPU-size list. The row set is a fixed service catalog, not a per-account or per-run value.
Emulator: it answers HTTP 200 with exactly ONE row whose ApplicationRuntimeId is the literal doc example "Athena notebook version 1"; the second and third recorded rows are absent entirely. Observed in two fixtures.
Why: a client that sizes a Spark session by looking up its runtime's supported DPU sizes finds no entry for the runtime it is about to use, so capacity validation and any UI/CLI driven off this catalog present a single bogus runtime instead of the real set.
Fix: the ListApplicationDPUSizes handler's catalog data (the static application-runtime table it serves), and its paginated serializer which must emit one row per runtime.
Traces: athena-catalog-list-application-dpu-sizes#task#1, athena-service-catalog-metadata-and-workgroup-conflicts#task#3

## Evidence
Cause 1 (BatchGetNamedQuery, fixture athena-batch-get-named-query-deleted-and-unknown-ids-unprocessed step task#6, status 200 == 200):
  $.UnprocessedNamedQueryIds[0] expected {ErrorCode: 'NAMED_QUERY_NOT_FOUND', ErrorMessage: 'NamedQuery <id> was not found', NamedQueryId: <id>}; got {NamedQueryId: <id>, ErrorCode: 'NAMED_QUERY_NOT_FOUND', ErrorMessage: 'NamedQuery: <id> does not exist'}.
  $.UnprocessedNamedQueryIds[1] diverges the same way for the second (never-created) id. Only the id is request-derived; 'NamedQuery ' / ' was not found' is the fixed text that must be reproduced.

Cause 2 (BatchGetQueryExecution, fixture athena-batch-get-query-execution-no-known-entry-rejected steps task#1, task#2, task#3):
  status: expected 400, got 200.
  $.__type: expected 'InvalidRequestException', got absent.
  $.AthenaErrorCode: expected 'INVALID_INPUT', got absent.
  $.ErrorCode: expected 'INVALID_INPUT', got absent.
  $.Message: expected 'At least one valid query execution Id is required.' (fixed text in full), got absent.

Cause 3 (ListApplicationDPUSizes, fixtures athena-catalog-list-application-dpu-sizes step task#1 and athena-service-catalog-metadata-and-workgroup-conflicts step task#3, status 200 == 200):
  $.ApplicationDPUSizes[0]: expected {'ApplicationRuntimeId': 'PySpark Cordinator', 'SupportedDPUSizes': [1]}, got {'ApplicationRuntimeId': 'Athena notebook version 1', 'SupportedDPUSizes': [1]}.
  $.ApplicationDPUSizes[1]: expected {'ApplicationRuntimeId': 'Notebook Server', 'SupportedDPUSizes': [1]}, got None (absent).
  $.ApplicationDPUSizes[2]: expected {'ApplicationRuntimeId': 'PySpark Worker', 'SupportedDPUSizes': [1]}, got None (absent).

## Steps to Reproduce
Replay the wire corpus (trace set simparity-wire-aws-v1) and re-run the fixtures named under each cause.
Cause 1: CreateNamedQuery a query, DeleteNamedQuery it, then call BatchGetNamedQuery with NamedQueryIds = [that deleted id, a UUID never created]. Expect HTTP 200, NamedQueries empty and two UnprocessedNamedQueryIds entries whose ErrorMessage reads 'NamedQuery <the requested id> was not found'. Fixture athena-batch-get-named-query-deleted-and-unknown-ids-unprocessed, step task#6.
Cause 2: call BatchGetQueryExecution with QueryExecutionIds containing only ids that name no execution. Expect HTTP 400 with __type InvalidRequestException, ErrorCode and AthenaErrorCode 'INVALID_INPUT' and Message 'At least one valid query execution Id is required.'; a mixed batch of real + unknown ids must still answer 200. Fixture athena-batch-get-query-execution-no-known-entry-rejected, steps task#1..task#3.
Cause 3: call ListApplicationDPUSizes with no filters. Expect one ApplicationDPUSizes row per supported Spark application runtime (the recording shows 'PySpark Cordinator', 'Notebook Server' and 'PySpark Worker', each with SupportedDPUSizes [1]), not a single 'Athena notebook version 1' row. Fixtures athena-catalog-list-application-dpu-sizes step task#1 and athena-service-catalog-metadata-and-workgroup-conflicts step task#3.
