Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: firehose__lambda__s3.transform-function-error-routes-the-record-to-processing-failed firehose__lambda__s3.transform-omitting-a-record-id-routes-the-record-to-processing-failed firehose__lambda__s3.transform-repeating-a-record-id-routes-the-record-to-processing-failed
Issue-Key: firehose__lambda__s3.transform-function-error-routes-the-record-to-processing-failed|_poll_blob#9|AssertionError|raise AssertionError(f"nothing expected arrived under {prefix!r}; saw {blob[:300]!r}")
Issue-Key: firehose__lambda__s3.transform-omitting-a-record-id-routes-the-record-to-processing-failed|_poll_blob#9|AssertionError|raise AssertionError(f"nothing expected arrived under {prefix!r}; saw {blob[:300]!r}")
Issue-Key: firehose__lambda__s3.transform-repeating-a-record-id-routes-the-record-to-processing-failed|_poll_blob#9|AssertionError|raise AssertionError(f"nothing expected arrived under {prefix!r}; saw {blob[:300]!r}")
Issue-Commit: 12a0a623d0e1f74b70fcd2cdc644fa4e930b97b9

# firehose__lambda__s3: a delivery stream with a Lambda ProcessingConfiguration delivers nothing to its ExtendedS3 destination — neither transformed records nor processing-failed error documents ever appear

> _Note: this issue was identified against the code base at commit `12a0a623d0e1f74b70fcd2cdc644fa4e930b97b9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutRecordBatch

## Description
One root cause behind three failing behavioral checks.

Cause 1 of 1: an ExtendedS3 delivery stream that carries a Lambda ProcessingConfiguration never writes any object to its destination bucket, so neither the success prefix nor the error-output prefix is ever populated.

AWS: Firehose's data transformation runs the configured Lambda processor over each buffered batch and then delivers the processor's Ok records to the ExtendedS3 destination under the stream's Prefix; records the processor rejects or mishandles are delivered instead under ErrorOutputPrefix with the output type path segment `processing-failed/`, as a JSON document per record carrying `errorCode`, `errorMessage`, `rawData` (base64 of the original bytes), `lambdaARN` and `attemptsMade`. A transform invocation that raises is classified `Lambda.FunctionError`; a response that omits a `recordId` present in the request, or repeats one, is classified as a processor-response error and the affected record is likewise routed to processing-failed rather than delivered (AWS docs: firehose/latest/dev/data-transformation-failure-handling.html). The Smithy model states only the shapes (ProcessingConfiguration/Processor, ExtendedS3DestinationConfiguration.Prefix and ErrorOutputPrefix) and nothing about delivery timing, so the routing behavior above is recorded/documented behavior only. PutRecordBatch itself answers 200 with FailedPutCount 0 and a RecordId per record, which the emulator does do.

Emulator: PutRecordBatch is accepted (FailedPutCount 0, a RecordId handed back), but nothing is ever written to the destination bucket. All three checks fail on their very first, non-poison control record: ListObjectsV2 under the success prefix stays empty for the whole delivery budget and the concatenated blob is b'' — `AssertionError: nothing expected arrived under 'landed/'; saw b''`. Because no success delivery happens at all, the processing-failed classification the checks grade (Lambda.FunctionError for a raising transform, and the missing-recordId / duplicate-recordId cases) is never reachable either, and no object appears under the error output prefix.

Why: a client that ingests through Firehose with a transformation sees its data silently disappear — successful records never land in S3 and failed records never land under processing-failed, so there is no delivery and no failure record to reconcile. Pipelines that read the delivered objects (or that alarm on processing-failed documents) observe an empty bucket and conclude no data was ever produced, while ingest reported success.

Fix: the Firehose delivery pipeline — the ExtendedS3 destination's delivery/flush path and its transformation stage (invoking the Processor, splitting its answer into Ok records to deliver and non-Ok/unmatched recordIds to route), plus the error-output writer that must emit the processing-failed JSON document under `<ErrorOutputPrefix>processing-failed/`.

Related open issues that do NOT cover these checks: 20261129T054559Z-cloudformation-firehose-lambda-s3-firehose-delivery-stream-with-a-lambda-processingconfiguration-never.md and 20261130T195843Z-cloudformation-firehose-lambda-s3-a-cloudformation-deployed-firehose.md describe the same shape of failure for CloudFormation-deployed streams, and 20261130T063207Z-s3-listobjectsv2-reports-an-empty-bucket-after-a.md for a plain ExtendedS3 destination; none of them carries the replay keys of the three checks below, which create the stream directly through the Firehose API.

Traces: firehose__lambda__s3.transform-function-error-routes-the-record-to-processing-failed, firehose__lambda__s3.transform-omitting-a-record-id-routes-the-record-to-processing-failed, firehose__lambda__s3.transform-repeating-a-record-id-routes-the-record-to-processing-failed.

## Evidence
Expected (AWS): the control record lands once under the success prefix; the poisoned/mis-keyed record lands under `<ErrorOutputPrefix>processing-failed/` as one JSON document with errorCode "Lambda.FunctionError" (for a raising transform), rawData base64-decoding to the original record bytes, and lambdaARN naming the transform function; a later record still lands, proving the failure is per-record and final.

Actual (emulator): nothing is ever delivered. All three checks abort at the first assertion, on the plain control record, with:
  AssertionError: nothing expected arrived under 'landed/'; saw b''
(_poll_blob exhausts its delivery budget while ListObjectsV2 under the success prefix returns no Contents). PutRecordBatch had already answered FailedPutCount 0 with a RecordId, so the record was accepted and then dropped. No object appears under the error output prefix either, so errorCode/rawData/lambdaARN are never produced.

## Steps to Reproduce
1. Create an S3 bucket and a python3.12 Lambda function whose handler returns {"records": [{"recordId": ..., "result": "Ok", "data": ...}]} for ordinary payloads and raises for payloads starting with b"poison-".
2. Create an IAM role Firehose can assume with access to the bucket and lambda:InvokeFunction on that function.
3. CreateDeliveryStream with an ExtendedS3DestinationConfiguration naming the bucket, Prefix "landed/", ErrorOutputPrefix "refused/", and a ProcessingConfiguration with Enabled=true and a Lambda processor whose LambdaArn is the function.
4. PutRecordBatch one ordinary record.
5. Poll ListObjectsV2/GetObject under "landed/" — the emulator never produces any object (observed: empty for the whole delivery budget). On AWS the record lands once.
6. PutRecordBatch one b"poison-" record and poll under "refused/" — on AWS one JSON document appears under "refused/processing-failed/" with errorCode "Lambda.FunctionError", rawData base64 of the record and lambdaARN naming the function; the emulator writes nothing.
7. Repeat steps 4-6 with a processor that omits a requested recordId, and with one that repeats a recordId, for the other two checks.
