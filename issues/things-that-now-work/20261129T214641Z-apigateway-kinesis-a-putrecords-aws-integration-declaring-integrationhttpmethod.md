Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__kinesis.rest-api-put-records-backend-verb-other-than-post-is-refused-by-kinesis
Issue-Key: apigateway__kinesis.rest-api-put-records-backend-verb-other-than-post-is-refused-by-kinesis|run#29|AssertionError|assert (status, text.strip()) == (400, "<UnknownOperationException/>"), (
Issue-Commit: 336d3dc1d36bfa2e263b12a85c95ee79b0851250

# apigateway__kinesis: a PutRecords AWS integration declaring integrationHttpMethod=PUT is executed and writes the record instead of being refused by Kinesis with <UnknownOperationException/>

> _Note: this issue was identified against the code base at commit `336d3dc1d36bfa2e263b12a85c95ee79b0851250`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutRecords

## Description
One net-new cause on the REST API AWS-integration path to Kinesis (type AWS, action-style URI, credentials = an integration role).

Cause 1 of 1: an integration whose backend verb is not POST is executed as if it were POST, so the Kinesis action succeeds where AWS refuses it.

AWS: the Kinesis API is an awsJson1_1 JSON-RPC endpoint (Smithy: service Kinesis_20131202, protocols [awsJson1_1], protocol_config awsJson1_1 http [http/1.1, h2]; PutRecords carries no per-operation HTTP binding — under an RPC protocol the HTTP bindings are inert and every action is dispatched by X-Amz-Target over HTTP POST on "/"). The model therefore states no verb other than POST, and for the refusal itself this is recorded behavior only: a request that carries a Kinesis action over any verb other than POST is not dispatched to the operation at all — the front door answers a 4xx whose body is the fixed text `<UnknownOperationException/>` (an empty XML element, no Message, no __type and no error code member; the recording shows it with a trailing newline). Nothing in that body is request- or state-derived. Through an API Gateway AWS integration with integrationHttpMethod=PUT and an integration response whose selectionPattern is `4\d{2}` mapped onto the method's 400, the stage relays that body under HTTP 400, regardless of the client's own verb; the POST-backed twin of the same integration, on the same stream and the same role, writes normally.

Emulator: the PUT-backed integration is served as a successful PutRecords. The stage answers HTTP 200 with a normal PutRecords result body — `{"FailedRecordCount":0,"Records":[{"SequenceNumber":"<sequence number>","ShardId":"shardId-000000000000"}]}` (the sequence number and shard id are per-run values, the shape is what matters) — and the record is actually appended to the shard, so the stream afterwards holds the record AWS never accepted. Expected `(400, '<UnknownOperationException/>')`, got `(200, '{"FailedRecordCount":0,"Records":[...]}')`.

Why: a client that mis-declares integrationHttpMethod gets a working API against the emulator and a 400 `<UnknownOperationException/>` against AWS, so the defect is invisible until deployment; and any negative test for the POST-only contract of the Kinesis front door can never pass. Worse, data diverges: the emulator's shard contains an extra record that AWS would not have stored, so downstream consumer assertions drift.

Fix: the Kinesis front door's HTTP-method gate — a request on "/" with any verb other than POST must not be dispatched by X-Amz-Target and must be answered with the `<UnknownOperationException/>` body under a 4xx status — and/or the execute-api AWS-integration request builder, which must send the declared integrationHttpMethod verb unchanged to the backend rather than normalising it to POST. Related to the already-open 20261127T214652Z-apigateway-kinesis-7-net-new-causes-the-integration.md (its Cause 2 describes the same POST-only gate for GET-backed integrations), but that issue does not carry this check's replay key — the suite reports this failure as net-new, at a different assertion, now that the PutRecords control path returns 200.

Traces: apigateway__kinesis.rest-api-put-records-backend-verb-other-than-post-is-refused-by-kinesis

## Evidence
Failing check apigateway__kinesis.rest-api-put-records-backend-verb-other-than-post-is-refused-by-kinesis:

AssertionError: a PUT backend request must be refused by Kinesis as UnknownOperationException, got 200 '{"FailedRecordCount":0,"Records":[{"SequenceNumber":"491795988400293000000000000000001","ShardId":"shardId-000000000000"}]}'

Expected (status, body): (400, '<UnknownOperationException/>') — the stage's 4xx integration response (selectionPattern `4\d{2}` -> method status 400) relaying the Kinesis front door's refusal body verbatim.
Actual (status, body): (200, a well-formed PutRecords result with FailedRecordCount 0 and one Records entry), and the record is stored on the shard.

Fixed text of the required body: `<UnknownOperationException/>`. It has no variable parts. The sequence number and shard id quoted above are per-run values from the emulator's answer and are not part of any requirement.

## Steps to Reproduce
1. Create a Kinesis stream with ShardCount 1, StreamMode PROVISIONED, and wait for ACTIVE.
2. Create an IAM role trusted by apigateway.amazonaws.com with an inline policy allowing kinesis:PutRecords on that stream ARN.
3. CreateRestApi (REGIONAL). Under a `{stream-name}` resource create two child resources, `via-post` and `via-put`.
4. On each child: PutMethod httpMethod=PUT authorizationType=AWS_IAM; PutIntegration type=AWS, uri=arn:aws:apigateway:<region>:kinesis:action/PutRecords, credentials=<role ARN>, requestParameters integration.request.header.Content-Type='application/x-amz-json-1.1', a request template mapping the body to {StreamName, Records[]}, passthroughBehavior=NEVER — with integrationHttpMethod=POST on `via-post` and integrationHttpMethod=PUT on `via-put`.
5. PutMethodResponse/PutIntegrationResponse for 200 (no selectionPattern) and for 400 (selectionPattern `4\d{2}`). CreateDeployment to a stage.
6. Send a SigV4-signed PUT to <stage>/<stream>/via-post — it answers 200 with FailedRecordCount 0 (positive control).
7. Send the identical signed PUT to <stage>/<stream>/via-put. AWS answers 400 with body `<UnknownOperationException/>` and writes nothing; the emulator answers 200 with a PutRecords result and appends the record.
8. Drain the shard from TRIM_HORIZON: AWS holds only the POST-written records; the emulator also holds the record written through the PUT-backed integration.
