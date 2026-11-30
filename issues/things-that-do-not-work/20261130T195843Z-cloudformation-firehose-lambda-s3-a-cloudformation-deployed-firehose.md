Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__firehose__lambda__s3.deploy-cfn-lambda-processing-config-transforms-records-and-survives-stack-deletion
Issue-Key: cloudformation__firehose__lambda__s3.deploy-cfn-lambda-processing-config-transforms-records-and-survives-stack-deletion|_wait_for_object_count#49|Timeout|time.sleep(_POLL_S)
Issue-Commit: 1f60444ea2054abf0b059236db9be52c89080c5e

# cloudformation__firehose__lambda__s3: a CloudFormation-deployed Firehose stream with a Lambda ProcessingConfiguration never delivers transformed records to S3, so the check never completes

> _Note: this issue was identified against the code base at commit `1f60444ea2054abf0b059236db9be52c89080c5e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDeliveryStream

## Description
Cause 1 of 1: a Firehose delivery stream created by CloudFormation with a `Lambda` processor in its ExtendedS3DestinationConfiguration.ProcessingConfiguration never produces the transformed S3 object the recording shows, so the check hangs until the harness deadline.

AWS: an AWS::KinesisFirehose::DeliveryStream whose ExtendedS3DestinationConfiguration carries ProcessingConfiguration {Enabled: true, Processors: [{Type: "Lambda", Parameters: [{LambdaArn}, {BufferIntervalInSeconds}, {BufferSizeInMBs}, optional {NumberOfRetries}]}]} reaches CREATE_COMPLETE; PutRecord/PutRecordBatch records are then handed to the named function in the Firehose transformation envelope ({"records":[{"recordId","data"}]}), the function's `{"records":[{"recordId","result":"Ok","data"}]}` reply is taken as the record's new payload, and the transformed bytes land as an object under the destination bucket prefix once the buffering hint elapses. Objects already delivered survive DeleteStack of the stack that created the stream. Recorded behavior only for the delivery latency; the recording shows the delivered object body ending in the suffix the processor appends, which only a real invocation can produce.

Emulator: the check never reaches an assertion — it is killed by the harness with `Check timed out after 60.0s`. No transformed object ever appears at the S3 destination, so the poll for the delivered record never returns. No status, no error code and no object are produced.

Why: a client using the standard Firehose-with-Lambda-transformation pattern (the documented way to reshape records in flight) sees its destination prefix stay empty forever. Nothing distinguishes "still buffering" from "the processor was never invoked", and the post-DeleteStack retention assertion is unreachable.

Why this is not already covered: open issue 20261117T121751Z-cloudformation-firehose-lambda-s3-2-net-new-causes.md covers the sibling `deploy-cfn-lambda-processor-missing-lambdaarn-rejected` validation cause in the same grouping; it does not carry this check's replay key, so this delivery path is left unrun.

Fix: the Firehose delivery-stream data path — invocation of the configured Lambda processor per record batch and the buffered flush of transformed records to the ExtendedS3Destination — and its wiring from the CloudFormation AWS::KinesisFirehose::DeliveryStream handler.

Traces: cloudformation__firehose__lambda__s3.deploy-cfn-lambda-processing-config-transforms-records-and-survives-stack-deletion.

## Evidence
Expected (AWS): after the stack reaches CREATE_COMPLETE and records are put to the stream, an object appears under the destination bucket whose body is the input payload with the processor's suffix appended (the check's `_SUFFIX = b"-TRANSFORMED"`), and that object is still readable after the stack is deleted.

Actual (emulator): no verdict is ever reached. The suite reports:

  [mismatch] cloudformation__firehose__lambda__s3.deploy-cfn-lambda-processing-config-transforms-records-and-survives-stack-deletion
  Error: Check timed out after 60.0s

The check's own budgets (_STREAM_SETTLE_CAP_S=180, _DELIVERY_CAP_S=300, _GONE_CAP_S=300) are never consumed because the harness deadline fires first with nothing delivered.

## Steps to Reproduce
1. CreateStack with: an IAM role for Lambda, a Python processor function appending a fixed suffix to each record's decoded data and returning {"records":[{"recordId","result":"Ok","data"}]}, an S3 bucket, a Firehose delivery role, and an AWS::KinesisFirehose::DeliveryStream with ExtendedS3DestinationConfiguration.ProcessingConfiguration {Enabled: true, Processors: [{Type: "Lambda", Parameters: [LambdaArn, BufferIntervalInSeconds, BufferSizeInMBs]}]}.
2. Wait for CREATE_COMPLETE.
3. firehose.PutRecord / PutRecordBatch a known payload.
4. Poll ListObjectsV2 on the destination bucket for the delivered object and read its body — expect the payload plus the processor's suffix.
5. DeleteStack and re-read the delivered object — expect it to still exist.
Against the emulator step 4 never returns an object and the check is killed at the harness deadline.
