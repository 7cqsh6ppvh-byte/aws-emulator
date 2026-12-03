Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-agent-ingestion-job-lifecycle
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-agent-ingestion-job-lifecycle
Issue-Shape-Id: com.amazonaws.bedrockagent#AmazonBedrockAgentBuildTimeLambda
Issue-Key: bedrock-agent|StartIngestionJob|4xx->2xx|$.message
Issue-Key: bedrock-agent|StartIngestionJob|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: bedrock-agent|StartIngestionJob|4xx->2xx|status
Issue-Key: bedrock-agent|GetDataSource|2xx->2xx|$.dataSource.status
Issue-Key: bedrock-agent|ListIngestionJobs|2xx->2xx|$.ingestionJobSummaries[*]
Issue-Commit: f217524c7904abc5880afaf656105842d587dae9

# bedrock-agent data source status lifecycle is not modeled: 3 net-new causes in the ingestion-job flow

> _Note: this issue was identified against the code base at commit `f217524c7904abc5880afaf656105842d587dae9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartIngestionJob

## Description
Three net-new causes, all rooted in the emulator never giving a knowledge-base data source a terminal non-AVAILABLE status and never gating ingestion on that status. All three were replayed against the bootstrapped bedrock-agent service (it answers; it answers wrongly).

Cause 1 of 3: GetDataSource never leaves AVAILABLE, so the data source has no FAILED terminal state.
AWS: Smithy: GetDataSource -> GetDataSourceResponse.dataSource (DataSource, required); DataSource.status is required, target enum DataSourceStatus with values AVAILABLE, DELETING, DELETE_UNSUCCESSFUL, CREATING, UPDATING, FAILED. The modeled documentation for DataSource.status enumerates only Available and Deleting in prose, so for the failure transition this is recorded behavior only: the recording polls GetDataSource on a data source whose sync cannot succeed and the status moves OUT of AVAILABLE to a terminal failure state (the later recorded refusal in Cause 2 names that state as FAILED). The poll's fail_on set contains AVAILABLE precisely because AVAILABLE is the state the data source must not still be in.
Emulator: GetDataSource keeps answering 200 with $.dataSource.status == 'AVAILABLE' on every poll attempt; the poll gave up after 2 attempts with 'AVAILABLE' still in fail_on (expected the status to be something other than AVAILABLE, got 'AVAILABLE'). The status is evidently a constant written at create time and never advanced.
Why: a client that waits for a data source to reach a terminal state before acting polls forever, or — worse — concludes the source is healthy and ingestible when AWS has marked it FAILED. Every status-driven branch (retry, re-create, surface the failure to an operator) is dead code against the emulator.
Fix: the data source's state machine — the stored DataSource record's status field and whatever advances it in the bedrock-agent data-source state, read back by the GetDataSource handler. Statuses must be real transitions, not a literal.
Traces: bedrock-agent-ingestion-job-lifecycle#setup#3 (GetDataSource, 200 vs 200, $.dataSource.status).

Cause 2 of 3: StartIngestionJob on a non-ingestible data source is accepted instead of refused with 409 ConflictException.
AWS: Smithy: StartIngestionJob http PUT /knowledgebases/{knowledgeBaseId}/datasources/{dataSourceId}/ingestionjobs/, success code 202, errors include ConflictException (errorKind client, httpError 409, member message targeting NonBlankString). The recorded response is HTTP 409 with error code ConflictException (asserted via the x-amzn-errortype response header, which the recording requires to be present and shaped) and message 'You cannot start an ingestion job on a data source with status FAILED.' In that message the fixed text is 'You cannot start an ingestion job on a data source with status ' + '.'; the only variable part is the data source's CURRENT status value taken from service state (here FAILED, a DataSourceStatus member) — it is not a literal of this recording, and no id, timestamp or request id appears in it.
Emulator: answers HTTP 202 and starts the job. The response carries no $.message and no x-amzn-errortype header at all (expected 409 + message + errortype; got 202 with none of them), i.e. the pre-condition on data source status is simply absent from the StartIngestionJob path.
Why: a client is told its sync was accepted when AWS rejects it. It then waits on an ingestion job AWS never created, and never runs its ConflictException handling (fix the source, then retry), so a broken data source looks like a healthy one indefinitely. Because the emulator also creates state for the accepted job, the error is not even idempotent-safe to retry.
Fix: StartIngestionJob's handler/validation — a pre-condition check on the resolved data source's status that returns ConflictException (409) with the message above before any job is created; and the serializer must emit the x-amzn-errortype header for the modeled error.
Traces: bedrock-agent-ingestion-job-lifecycle#task#4 (StartIngestionJob, expected 409, got 202).

Cause 3 of 3: ListIngestionJobs reports the ingestion job that should never have been created.
AWS: Smithy: ListIngestionJobs http POST /knowledgebases/{knowledgeBaseId}/datasources/{dataSourceId}/ingestionjobs/, output ingestionJobSummaries (required list of IngestionJobSummary, members knowledgeBaseId/dataSourceId/ingestionJobId/status/startedAt/updatedAt required), paginated on nextToken. Recorded behavior: after the StartIngestionJob above is refused, no job exists for that data source, so the list comes back with no summary at index 0 — the required list is present but empty.
Emulator: answers 200 with an extra ingestionJobSummaries[0] describing a job in status STARTING with the description carried by the refused StartIngestionJob request, plus a zeroed statistics block. Expected no element at that index.
Why: the client's view of ingestion history is fabricated. A caller listing jobs to decide whether a sync is already running sees a phantom STARTING job, so it suppresses the sync it should issue (or waits for a job that will never progress), and any reconciliation that compares AWS's job list to its own records diverges permanently.
Why it is listed separately: it is a distinct observable surface (ListIngestionJobs' response body and the job state behind it) and must be re-replayed on its own; closing Cause 2 is expected to drain it, but a fix that only changes the StartIngestionJob status code while still recording the job leaves this cause live.
Fix: the ingestion-job state plus ListIngestionJobs' handler — a refused StartIngestionJob must leave no job record, and the list must project only jobs actually created.
Traces: bedrock-agent-ingestion-job-lifecycle#task#7 (ListIngestionJobs, 200 vs 200, extra $.ingestionJobSummaries[0]).

Not covered by any open issue: the open bedrock-agent issues concern knowledge-base/prompt wording, DeleteDataSource and ListFlowAliases stubs, the VECTORSEARCH collection endpoint and the ListKnowledgeBases nextToken message (20261108T221009Z-bedrock-agent-listknowledgebases-invalid-nexttoken-validationexception-message-is-emulator-authored.md) — none of them touch the data source status lifecycle or the ingestion-job pre-condition.

## Evidence
Replay of trace set simparity-wire-aws-v1 (25 fixtures, 239 steps, 230 passed, score 96.2%).

Cause 1 — fixture bedrock-agent-ingestion-job-lifecycle, step setup#3, GetDataSource, verdict mismatch, expected_status 200 / actual_status 200:
  $.dataSource.status: poll: 'AVAILABLE' is in fail_on after 2 attempt(s) (expected None, got 'AVAILABLE')

Cause 2 — fixture bedrock-agent-ingestion-job-lifecycle, step task#4, StartIngestionJob, verdict mismatch, expected_status 409 / actual_status 202:
  status: expected 409, got 202
  $.message: missing (expected 'You cannot start an ingestion job on a data source with status FAILED.', got None)
  $headers.x-amzn-errortype: missing (expected '<shaped-not-asserted>', got None)
Requirement: 409, error code ConflictException, message template 'You cannot start an ingestion job on a data source with status <DataSourceStatus>.' — fixed text verbatim, <DataSourceStatus> read from the data source in state.

Cause 3 — fixture bedrock-agent-ingestion-job-lifecycle, step task#7, ListIngestionJobs, verdict mismatch, expected_status 200 / actual_status 200:
  $.ingestionJobSummaries[0]: extra (expected None, got a summary with status 'STARTING', description 'Probe-triggered sync' and a zeroed statistics block)
The knowledgeBaseId/dataSourceId/ingestionJobId/startedAt/updatedAt values in that extra element are per-run and are NOT part of the requirement; the requirement is that no element exists.

Smithy model consulted: services/service-com-amazonaws-bedrockagent-amazonbedrockagentbuildtimelambda/smithy-model/com-amazonaws-bedrockagent-amazonbedrockagentbuildtimelambda.json — operations GetDataSource, StartIngestionJob, ListIngestionJobs; shapes DataSource, DataSourceStatus, ConflictException, IngestionJobSummary, IngestionJobStatus.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay wire fixture bedrock-agent-ingestion-job-lifecycle from trace set simparity-wire-aws-v1 against it (replay_wire_corpus).
3. Cause 1 — step setup#3: create the knowledge base and the data source as the fixture's setup does, then poll GET /knowledgebases/{knowledgeBaseId}/datasources/{dataSourceId}. Observe $.dataSource.status stays 'AVAILABLE' on every attempt instead of transitioning to the terminal failure status the recording requires.
4. Cause 2 — step task#4: with that data source in its post-sync-failure state, call PUT /knowledgebases/{knowledgeBaseId}/datasources/{dataSourceId}/ingestionjobs/ (StartIngestionJob). Observe HTTP 202 with an ingestionJob body instead of HTTP 409 with x-amzn-errortype: ConflictException and message 'You cannot start an ingestion job on a data source with status <status>.'
5. Cause 3 — step task#7: call POST /knowledgebases/{knowledgeBaseId}/datasources/{dataSourceId}/ingestionjobs/ (ListIngestionJobs) for the same data source. Observe ingestionJobSummaries contains one summary in status STARTING instead of being empty.
6. Re-replay bedrock-agent-ingestion-job-lifecycle steps setup#3, task#4 and task#7 to confirm all three causes are closed.
