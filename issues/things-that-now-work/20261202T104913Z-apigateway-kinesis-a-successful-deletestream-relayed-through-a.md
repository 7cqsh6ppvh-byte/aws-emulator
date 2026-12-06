Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__kinesis.delete-method-backed-by-post-deletes-the-stream
Issue-Key: apigateway__kinesis.delete-method-backed-by-post-deletes-the-stream|run#27|AssertionError|assert deleted == (200, ""), f"DELETE backed by POST should answer 200 empty, got {deleted!r}"
Issue-Commit: 8c7126de35c6057a8c566d650641745576d9f67b

# apigateway__kinesis: a successful DeleteStream relayed through a REST stage AWS integration answers HTTP 200 with the body `{}` instead of the empty body Kinesis serves for a no-output operation

> _Note: this issue was identified against the code base at commit `8c7126de35c6057a8c566d650641745576d9f67b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteStream

## Description
One net-new root cause (net-new for this check: the check now gets past the UnknownOperationException leg it previously failed on and fails on the success leg).

Cause 1 of 1: Kinesis DeleteStream serializes an empty JSON object for an operation that has no output members, so the API Gateway AWS integration relays `{}` where AWS relays nothing.
AWS: Smithy (kinesis-20131202): DeleteStream has `output_shape: Unit` — the operation declares NO output members, so a successful awsJson1_1 response is HTTP 200 with an EMPTY body. A REST API AWS-type integration with the default pass-through integration response relays that status and that empty body unchanged, so the client sees `(200, "")`.
Emulator: the stage answers `(200, "{}")` — a two-byte JSON object body for a void operation.
Why: a client that distinguishes "no payload" from "an empty object" on a successful delete (an SDK/handler asserting an empty body, a mapping template or integration response that only runs when a body is present, or a strict content-length check) sees a payload AWS never sends. The divergence is on the success path of a destructive operation, so it is not caught by error handling.
Fix: the Kinesis DeleteStream response serializer (operations whose output shape is Unit must emit a zero-length body, not `{}`); nothing in the execute-api relay needs changing once the backend body is empty.
Related-but-not-covering: open issue 20261127T214652Z-apigateway-kinesis-7-net-new-causes-the-integration.md describes this same `{}`-for-a-void-DeleteStream symptom as its Cause 6, but that issue's replay key for this check is bound to the earlier UnknownOperationException assertion (`assert (got[0], got[1].strip()) == (400, "<UnknownOperationException/>")`, its Cause 2) and the report did not mark this failure as owned, so this check's current replay key is filed here.
Traces: apigateway__kinesis.delete-method-backed-by-post-deletes-the-stream

## Evidence
Check apigateway__kinesis.delete-method-backed-by-post-deletes-the-stream, assertion at check line 244:

AssertionError: DELETE backed by POST should answer 200 empty, got (200, '{}')

Expected: `(200, "")` — HTTP 200 with a zero-length body, which is what a no-output awsJson1_1 operation serves and what the pass-through integration response relays.
Actual: `(200, "{}")`.
Status and error code are not at issue here (the call succeeds); the divergence is the response body of a void operation. Smithy grounding: kinesis DeleteStream input is {StreamName, EnforceConsumerDeletion, StreamARN, StreamId}, output_shape `Unit`, errors AccessDeniedException / InvalidArgumentException / LimitExceededException / ResourceInUseException / ResourceNotFoundException (all httpError 400).

## Steps to Reproduce
1. Kinesis CreateStream with ShardCount=1 and wait for StreamStatus ACTIVE.
2. Create an IAM role trusted by apigateway.amazonaws.com granting kinesis:DeleteStream and kinesis:DescribeStreamSummary on that stream's ARN.
3. CreateRestApi; create resources /streams/{stream-name}; PutMethod DELETE and PutIntegration type=AWS, integrationHttpMethod=POST, uri=.../kinesis/action/DeleteStream, credentials=<role ARN>, requestTemplates mapping `{"StreamName": "$input.params('stream-name')"}`; add a default 200 integration response with no response template; CreateDeployment to a stage.
4. Send a SigV4-signed DELETE to https://<api>/<stage>/streams/<stream> with body `{}`.
5. Observe the response: AWS answers 200 with an empty body; the emulator answers 200 with the body `{}`.
