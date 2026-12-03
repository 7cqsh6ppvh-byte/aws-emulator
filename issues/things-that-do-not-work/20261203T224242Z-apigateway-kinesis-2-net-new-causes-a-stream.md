Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__kinesis.binary-body-convert-to-text-lands-original-bytes-as-record-data apigateway__kinesis.rest-api-delete-stream-integration-without-stream-name-rejected-then-named-delete-removes-it apigateway__kinesis.rest-api-post-stream-resource-creates-the-named-stream-and-zero-shard-count-rejected apigateway__kinesis.rest-delete-stream-method-deletes-stream-through-post-integration apigateway__kinesis.rest-get-sharditerator-method-returns-iterator-that-reads-the-stream apigateway__kinesis.rest-put-record-convert-to-text-base64-encodes-binary-body apigateway__kinesis.rest-put-record-integration-with-get-backend-method-rejected
Issue-Key: apigateway__kinesis.binary-body-convert-to-text-lands-original-bytes-as-record-data|_call_until_authorized#28|Timeout|time.sleep(delay)
Issue-Key: apigateway__kinesis.rest-api-delete-stream-integration-without-stream-name-rejected-then-named-delete-removes-it|run#29|AssertionError|assert time.monotonic() < deadline, (
Issue-Key: apigateway__kinesis.rest-api-post-stream-resource-creates-the-named-stream-and-zero-shard-count-rejected|run#28|AssertionError|assert time.monotonic() < deadline, f"the proxied stream never became ACTIVE: {created!r}"
Issue-Key: apigateway__kinesis.rest-delete-stream-method-deletes-stream-through-post-integration|_stream_active#13|AssertionError|raise AssertionError(f"stream stayed {summary['StreamStatus']!r}, never ACTIVE")
Issue-Key: apigateway__kinesis.rest-get-sharditerator-method-returns-iterator-that-reads-the-stream|_stream_active#13|AssertionError|raise AssertionError(f"stream stayed {summary['StreamStatus']!r}, never ACTIVE")
Issue-Key: apigateway__kinesis.rest-put-record-convert-to-text-base64-encodes-binary-body|_stream_active#13|AssertionError|raise AssertionError(f"stream stayed {summary['StreamStatus']!r}, never ACTIVE")
Issue-Key: apigateway__kinesis.rest-put-record-integration-with-get-backend-method-rejected|_stream_active#13|AssertionError|raise AssertionError(f"stream stayed {summary['StreamStatus']!r}, never ACTIVE")
Issue-Commit: fda28f3dd3639e3dff21cc0d82d353c2b43db885

# apigateway__kinesis: 2 net-new causes — a stream's CREATING→ACTIVE and DELETING→gone transitions are not observed by DescribeStreamSummary/ListStreams, and the binary CONVERT_TO_TEXT PutRecord integration never reaches a verdict

> _Note: this issue was identified against the code base at commit `fda28f3dd3639e3dff21cc0d82d353c2b43db885`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStream, DeleteStream, DescribeStreamSummary, PutRecord

## Description
Two net-new root causes, both grounded in the apigateway__kinesis behavioral checks. Six checks are blocked by the first; one by the second. Neither is covered by an open issue: 20261202T104913Z-apigateway-kinesis-a-successful-deletestream-relayed-through-a.md covers only the HTTP body (`{}` vs empty) of a relayed DeleteStream, and the apigateway VTL/execute-api bundles (20261127T214652Z-apigateway-10-net-new-vtl-mapping-template-causes.md, 20261130T050522Z-*) cover neither the Kinesis stream lifecycle nor the octet-stream CONVERT_TO_TEXT path.

=== Cause 1 of 2: a Kinesis stream's asynchronous lifecycle transitions are never observed — a created stream keeps reporting CREATING and a deleted stream keeps reporting DELETING for the whole of the window the caller polls ===
Failing checks: apigateway__kinesis.rest-delete-stream-method-deletes-stream-through-post-integration, apigateway__kinesis.rest-get-sharditerator-method-returns-iterator-that-reads-the-stream, apigateway__kinesis.rest-put-record-convert-to-text-base64-encodes-binary-body, apigateway__kinesis.rest-put-record-integration-with-get-backend-method-rejected, apigateway__kinesis.rest-api-post-stream-resource-creates-the-named-stream-and-zero-shard-count-rejected, apigateway__kinesis.rest-api-delete-stream-integration-without-stream-name-rejected-then-named-delete-removes-it

AWS: Smithy (com-amazonaws-kinesis-kinesis-20131202) CreateStream documents the contract — "CreateStream is an asynchronous operation. Upon receiving a CreateStream request, Kinesis Data Streams immediately returns and sets the stream status to CREATING. After the stream is created, Kinesis Data Streams sets the stream status to ACTIVE." DeleteStream documents the other half — "After a DeleteStream request, the specified stream is in the DELETING state until Kinesis Data Streams completes the deletion", after which the stream names no resource: DescribeStreamSummary answers 400 ResourceNotFoundException with the message "Stream <StreamName> under account <account-id> not found." (fixed text "Stream ", " under account ", " not found."; the stream name comes from the request and the account id from the caller's credential scope), and ListStreams no longer names it. Both transitions are terminal and settle, for a one-shard PROVISIONED stream, within seconds — a client is expected to poll DescribeStreamSummary and reach ACTIVE (and reach not-found after a delete), which is exactly what every one of these six checks does.

Emulator: the transition is never seen by the caller. After CreateStream (called directly by the client in four checks, and through a REST stage AWS integration to kinesis:action/CreateStream in rest-api-post-stream-resource-...), DescribeStreamSummary keeps answering StreamStatus 'CREATING' for the whole of the check's polling window — e.g. "AssertionError: stream stayed 'CREATING', never ACTIVE" and "AssertionError: the proxied stream never became ACTIVE: {... 'StreamStatus': 'CREATING', 'StreamModeDetails': {'StreamMode': 'PROVISIONED'}, 'OpenShardCount': 1 ...}". After an accepted DeleteStream (HTTP 200 through the stage), the stream keeps answering StreamStatus 'DELETING' and/or stays in ListStreams instead of becoming not-found: "AssertionError: the stream is still known after the named DELETE: 'DELETING'". The create and the delete themselves are accepted and the record does exist with the right shape (PROVISIONED, OpenShardCount 1), so what diverges is only the settling of the status, not the write.

Why: a client cannot use the stream. Every Kinesis producer/consumer, the boto3 `stream_exists`/`stream_not_exists` waiters, CloudFormation stabilization and any cross-service integration that creates a stream and then writes to it wait for ACTIVE before issuing PutRecord/GetShardIterator; a stream stuck at CREATING makes that wait never return, and a deleted stream that keeps describing as DELETING makes teardown and name reuse impossible — a later CreateStream for the same name is then refused ResourceInUseException forever.

Fix: the kinesis stream state machine and the read paths that report it. Hypothesis for the fixer: Stream::status returns STREAM_DELETING whenever `deleted_at.is_some()` with no comparison against `now`, while the removal is decided separately in Stream::is_held (`deleted_at.is_none_or(|due| now < due)`) — so any describe/list path that reports a record's status without first filtering it through is_held reports DELETING forever. Likewise check which instant each describe/list path hands Stream::status, since CREATING is derived from `now < self.active_at`. Verify both against DescribeStreamSummary, DescribeStream and ListStreams.

Traces/citations: services/service-com-amazonaws-kinesis-kinesis-20131202/src/state.rs lines 148 (ACTIVATION_DELAY), 154 (DELETION_DELAY), 1290 (Stream::status), 1577 (Stream::is_held), 1067 (Stream::active_at).

=== Cause 2 of 2: the binary (application/octet-stream) CONVERT_TO_TEXT PutRecord integration never completes, so the check reaches no verdict ===
Failing check: apigateway__kinesis.binary-body-convert-to-text-lands-original-bytes-as-record-data

AWS: recorded behavior only for the end-to-end timing; the contract being exercised is documented — with application/octet-stream declared in binaryMediaTypes and the integration's contentHandling set to CONVERT_TO_TEXT, API Gateway makes $input.body the base64 of the binary request payload, so the AWS integration onto kinesis:action/PutRecord lands exactly those bytes as the record's Data, and the signed execute-api invoke answers 200 within a few seconds.

Emulator: the check is killed at its 60 s budget ("Check timed out after 60.0s") with no verdict — the signed POST of the octet-stream body to the deployed stage, retried while it answers 403/5xx or an AccessDeniedException/UnrecognizedClientException body, never settles into a graded answer, and the record is never read back from the shard. So neither the base64 $input.body rendering, nor the CONVERT_TO_TEXT content handling, nor the landed record bytes can be observed at all.

Why: a client that uses the documented binary-passthrough recipe (the canonical API-Gateway→Kinesis ingest pattern for binary payloads) gets no response from the stage and no record on the stream; the whole binary ingest path is unusable and silently unverifiable.

Fix: the execute-api data-plane handling of a binary media type and contentHandling=CONVERT_TO_TEXT in the REST AWS-integration request path, and the integration's onward signed call to kinesis PutRecord (the apigateway crate's integration-execution/VTL mapping component, not the kinesis handlers — UpdateIntegration/GetIntegration already echo contentHandling correctly in this check).

Traces: the failing check ids listed under each cause above.

## Evidence
Suite report, service heading `### apigateway__kinesis` (40/47 passed, 7 failed); none of the seven is marked ALREADY FILED or OWNED.

Cause 1 — expected vs actual:
- Expected: after CreateStream, DescribeStreamSummary reports StreamStatus 'ACTIVE' (the documented CREATING→ACTIVE transition). Actual: StreamStatus stays 'CREATING' for the whole polling window.
  * rest-delete-stream-method-deletes-stream-through-post-integration: `AssertionError: stream stayed 'CREATING', never ACTIVE` (raised from _stream_active, called immediately after kinesis.create_stream(StreamName=..., ShardCount=1, Tags=...)).
  * rest-get-sharditerator-method-returns-iterator-that-reads-the-stream: `AssertionError: stream stayed 'CREATING', never ACTIVE`.
  * rest-put-record-convert-to-text-base64-encodes-binary-body: `AssertionError: stream stayed 'CREATING', never ACTIVE`.
  * rest-put-record-integration-with-get-backend-method-rejected: `AssertionError: stream stayed 'CREATING', never ACTIVE`.
  * rest-api-post-stream-resource-creates-the-named-stream-and-zero-shard-count-rejected: the proxied CreateStream answered 200 and the record exists, but `AssertionError: the proxied stream never became ACTIVE: {'StreamName': ..., 'StreamStatus': 'CREATING', 'StreamModeDetails': {'StreamMode': 'PROVISIONED'}, 'RetentionPeriodHours': 24, 'EnhancedMonitoring': [{'ShardLevelMetrics': []}], 'EncryptionType': 'NONE', 'OpenShardCount': 1, 'ConsumerCount': 0, 'MaxRecordSizeInKiB': 1024, 'ChannelCount': 0}` (values such as the generated stream name, ARN and creation timestamp are per-run and are not part of the requirement; the requirement is that StreamStatus becomes 'ACTIVE').
- Expected: after an accepted DeleteStream the stream leaves ListStreams and DescribeStreamSummary answers 400 ResourceNotFoundException "Stream <name> under account <account> not found.". Actual: `AssertionError: the stream is still known after the named DELETE: 'DELETING'` (rest-api-delete-stream-integration-without-stream-name-rejected-then-named-delete-removes-it), with the preceding legs passing — the unnamed mapping is correctly refused with {"__type": "InvalidArgumentException", "message": "Stream arn and stream name can't be empty at the same time"} and the named DELETE answers 200.

Cause 2 — expected vs actual:
- Expected: the signed POST of an application/octet-stream body to the deployed stage answers 200, and GetRecords on the shard returns a record whose Data is exactly the posted bytes (because $input.body under CONVERT_TO_TEXT is their base64).
- Actual: `Error: Check timed out after 60.0s` for apigateway__kinesis.binary-body-convert-to-text-lands-original-bytes-as-record-data — the invoke/read phase never produces an answer, so the check records no verdict. UpdateIntegration/GetIntegration do echo contentHandling 'CONVERT_TO_TEXT' (those assertions are not the ones that failed).

## Steps to Reproduce
Cause 1 (stream lifecycle):
1. kinesis.create_stream(StreamName=S, ShardCount=1, Tags={...}) — directly, or via a REST API resource whose AWS integration targets arn:aws:apigateway:<region>:kinesis:action/CreateStream with the request template {"StreamName": "$input.params('stream-name')", "ShardCount": ...}.
2. Poll kinesis.describe_stream_summary(StreamName=S)['StreamDescriptionSummary']['StreamStatus'] — it stays 'CREATING' instead of becoming 'ACTIVE'.
3. For the delete half: with S ACTIVE, call DeleteStream (directly, or through a REST DELETE method whose AWS integration POSTs kinesis:action/DeleteStream with {"StreamName": "$input.params('stream-name')"}); the call answers 200.
4. Poll ListStreams and DescribeStreamSummary for S — S keeps being reported with StreamStatus 'DELETING' instead of leaving the listing and answering 400 ResourceNotFoundException "Stream S under account <account> not found.".

Cause 2 (binary CONVERT_TO_TEXT PutRecord):
1. Create a one-shard PROVISIONED stream and an IAM role API Gateway may assume that allows kinesis:PutRecord on it.
2. create_rest_api(..., binaryMediaTypes=["application/octet-stream"]); add a POST method (AWS_IAM) on a resource with an AWS integration to arn:aws:apigateway:<region>:kinesis:action/PutRecord, credentials=<role>, integration.request.header.Content-Type='application/x-amz-json-1.1', passthroughBehavior=NEVER.
3. update_integration with patchOperations replace /contentHandling=CONVERT_TO_TEXT and add /requestTemplates/application~1octet-stream = '{"StreamName": "<S>", "PartitionKey": "blob", "Data": "$input.body"}'.
4. create_deployment(stageName="blob") and POST raw binary bytes with Content-Type: application/octet-stream, SigV4-signed for execute-api.
5. The stage never returns a graded answer and no record appears on the shard; the check is killed at its 60 s budget.
