Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__firehose__lambda__s3.deploy-cfn-lambda-processing-config-transforms-records-and-survives-stack-deletion
Issue-Key: cloudformation__firehose__lambda__s3.deploy-cfn-lambda-processing-config-transforms-records-and-survives-stack-deletion|_wait_for_object_count#34|Timeout|time.sleep(_POLL_S)
Issue-Commit: 631d3efe0a51cfb245a792593992c203bf9758fd

# Firehose delivery stream with a Lambda ProcessingConfiguration never delivers the transformed record, so the check never completes

> _Note: this issue was identified against the code base at commit `631d3efe0a51cfb245a792593992c203bf9758fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutRecord

## Description
Cause 1 of 1: the end-to-end flow "CloudFormation-provisioned Firehose delivery stream with a Lambda processor -> PutRecord -> transformed object in S3" never reaches its observable result; the check exhausts its time budget with no step returning an answer.

AWS: a delivery stream whose ProcessingConfiguration enables the Lambda processor invokes that function for each buffered batch and writes the function's returned payload to the S3 destination, so the delivered object carries the processor's output (here the record with the processor's "-TRANSFORMED" suffix appended) and remains readable after the stack that created the stream is deleted. Recorded behavior only (delivery timing is not modelled): the recording completes this flow inside the suite's budget.

Emulator: the check is reported as "Check timed out after 60.0s" — the poll for the delivered, transformed object never satisfies within the harness budget while every other step of the suite returns. Hypothesis: the Lambda ProcessingConfiguration is never applied (the processor is not invoked) or the buffered batch is never flushed to the S3 destination, so no transformed object ever appears.

Why: a client that relies on Firehose record transformation gets no delivered data at all — the pipeline silently never produces output, and nothing distinguishes "still buffering" from "will never deliver".

Fix: the Firehose delivery/flush path and its Lambda ProcessingConfiguration handling (the component that invokes the processor and writes the result to the configured S3 destination).

Traces: cloudformation__firehose__lambda__s3.deploy-cfn-lambda-processing-config-transforms-records-and-survives-stack-deletion.

## Evidence
deploy-cfn-lambda-processing-config-transforms-records-and-survives-stack-deletion — Error: Check timed out after 60.0s. The check deploys the stream + processor, PutRecords, then polls S3 for an object whose payload ends with the processor-appended suffix b"-TRANSFORMED" (its own caps are 180 s stream settle / 300 s delivery); no transformed object is observed.

## Steps to Reproduce
1. CreateStack with an AWS::KinesisFirehose::DeliveryStream whose ExtendedS3DestinationConfiguration has a ProcessingConfiguration with Enabled=true and a Lambda processor that appends a suffix to each record, plus the destination bucket and the function.
2. After CREATE_COMPLETE, PutRecord into the stream.
3. Poll ListObjectsV2/GetObject on the destination bucket for the delivered object: no object carrying the processor's suffix appears.
