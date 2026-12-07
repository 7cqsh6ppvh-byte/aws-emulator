Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__kinesis.binary-body-convert-to-text-lands-original-bytes-as-record-data
Issue-Key: apigateway__kinesis.binary-body-convert-to-text-lands-original-bytes-as-record-data|run#29|AssertionError|assert status == 200, f"POST /blob answered {status}: {body[:300]!r}"
Issue-Commit: 4ef1b4a119ec09ef605bd927c8bb38922148e7d7

# apigateway__kinesis: a binary request body on a CONVERT_TO_TEXT integration is refused 400 "Could not process payload" instead of being base64-encoded into $input.body and relayed to Kinesis PutRecord

> _Note: this issue was identified against the code base at commit `4ef1b4a119ec09ef605bd927c8bb38922148e7d7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateIntegration

## Description
Cause 1 of 1: with the request's content type declared a binary media type and the integration's contentHandling set to CONVERT_TO_TEXT, the emulator refuses the request instead of base64-encoding the binary payload for the mapping template.
AWS: Smithy (apigateway, UpdateIntegration) models contentHandling as the ContentHandlingStrategy enum on Integration, patched via patchOperations, and the emulator does store and read it back correctly (UpdateIntegration/GetIntegration both answer CONVERT_TO_TEXT, the octet-stream request template and binaryMediaTypes=[application/octet-stream] are stored as sent). The data-plane rule is recorded behavior only (payload-encodings reference): when the request's Content-Type is one of the API's binaryMediaTypes and the integration's contentHandling is CONVERT_TO_TEXT, the gateway base64-encodes the raw request bytes and $input.body renders that base64 text. A request template '{"StreamName": "<stream>", "PartitionKey": "blob", "Data": "$input.body"}' therefore feeds Kinesis PutRecord a Data value that decodes back to the exact request bytes, the stage answers HTTP 200 with PutRecord's SequenceNumber and ShardId, and GetRecords returns a record whose Data equals the original bytes (here 5 non-UTF-8 lead bytes + a unique name + bytes(0..255)) with PartitionKey "blob".
Emulator: the signed POST to the deployed stage answers HTTP 400 with body {"message": "Could not process payload"} — the binary body is never converted, so the AWS-type integration is never called and no record is written. (passthroughBehavior is NEVER and the only template is keyed application/octet-stream, so this is not an unmapped-content-type refusal: that content type IS mapped.)
Why: every REST API that accepts binary uploads (images, protobuf, gzip, arbitrary octet-stream) and forwards them through a mapping template is unusable on the emulator — the caller gets a 400 the real service never returns, and no backend call happens, so the failure looks like a client payload error rather than missing emulator support.
Fix: the execute-api data-plane body-handling stage — contentHandling CONVERT_TO_TEXT combined with the API's binaryMediaTypes must base64-encode the raw request bytes and expose that text as $input.body to the request template, instead of rejecting a non-UTF-8 body with 400 "Could not process payload".
Traces: apigateway__kinesis.binary-body-convert-to-text-lands-original-bytes-as-record-data. Not covered by the open apigateway__kinesis issues 20261203T224242Z-apigateway-kinesis-2-net-new-causes-a-stream.md (stream state transitions / stream-integration refusals) or 20261202T104913Z-apigateway-kinesis-a-successful-deletestream-relayed-through-a.md (DeleteStream relay body).

## Evidence
Control-plane steps all pass: UpdateIntegration answers contentHandling 'CONVERT_TO_TEXT', GetIntegration reads back 'CONVERT_TO_TEXT' and requestTemplates {'application/octet-stream': '{"StreamName": "<stream>", "PartitionKey": "blob", "Data": "$input.body"}'}, GetRestApi lists binaryMediaTypes ['application/octet-stream'].

Data plane, SigV4-signed POST <stage-url>/blob with Content-Type: application/octet-stream and a non-UTF-8 body (b"\x00\xff\xfe\x80\x7f" + a unique name + bytes(range(256))):
  expected HTTP 200 with a JSON body containing PutRecord's SequenceNumber and ShardId, then GetRecords returning a record whose Data equals the request bytes and PartitionKey == 'blob'
  got      HTTP 400, body b'{"message": "Could not process payload"}'

Assertion: POST /blob answered 400: b'{"message": "Could not process payload"}'

## Steps to Reproduce
1. Kinesis CreateStream (ShardCount 1, PROVISIONED), wait ACTIVE, note the stream ARN and shard id.
2. IAM: create a role API Gateway can assume (apigateway.amazonaws.com) allowed kinesis:PutRecord on that stream ARN.
3. apigateway CreateRestApi with endpointConfiguration REGIONAL and binaryMediaTypes=['application/octet-stream']; CreateResource pathPart 'blob'; PutMethod POST authorizationType AWS_IAM.
4. PutIntegration type AWS, integrationHttpMethod POST, uri arn:aws:apigateway:<region>:kinesis:action/PutRecord, credentials <role arn>, requestParameters {'integration.request.header.Content-Type': "'application/x-amz-json-1.1'"}, passthroughBehavior NEVER; PutMethodResponse/PutIntegrationResponse for 200.
5. UpdateIntegration patchOperations: replace /contentHandling = CONVERT_TO_TEXT and add /requestTemplates/application~1octet-stream = '{"StreamName": "<stream>", "PartitionKey": "blob", "Data": "$input.body"}'.
6. CreateDeployment stageName 'blob'.
7. Send a SigV4-signed POST to <invoke-url>/blob with Content-Type application/octet-stream and a body containing non-UTF-8 bytes. Observe 400 {"message": "Could not process payload"} instead of 200 + SequenceNumber/ShardId, and no record on the shard.
