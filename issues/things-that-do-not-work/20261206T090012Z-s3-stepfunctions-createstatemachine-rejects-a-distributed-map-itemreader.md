Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3__stepfunctions.distributed-map-items-pointer-reads-nested-array
Issue-Key: sfn|CreateStateMachine|InvalidDefinition
Issue-Commit: e5826cf155cce54075e9f8f2a0455c01d62c0c6d

# s3/stepfunctions: CreateStateMachine rejects a Distributed Map ItemReader ReaderConfig.ItemsPointer as an unsupported field

> _Note: this issue was identified against the code base at commit `e5826cf155cce54075e9f8f2a0455c01d62c0c6d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStateMachine

## Description
One net-new root cause, reached through CreateStateMachine.

Cause 1 of 1: the state-machine definition validator does not know the ItemReader ReaderConfig field ItemsPointer, so a valid Distributed Map definition that reads a nested array out of a JSON object in S3 cannot be created at all.
Failing check id: s3__stepfunctions.distributed-map-items-pointer-reads-nested-array.

AWS: Smithy models the definition as an opaque string (CreateStateMachine.definition -> Definition, required, @length 1..1048576, @sensitive) and classifies definition refusals as InvalidDefinition (client error, HTTP 400), so the field list itself is documented rather than modelled: per https://docs.aws.amazon.com/step-functions/latest/dg/input-output-itemreader.html a Distributed Map's ItemReader.ReaderConfig accepts InputType (JSON, CSV, MANIFEST, PARQUET) and, for InputType JSON, ItemsPointer — a JSON Pointer (RFC 6901) that selects the array to iterate inside the fetched object (e.g. "/data/rows"). CreateStateMachine with such a definition therefore succeeds (HTTP 200 with stateMachineArn), and a STANDARD execution over an S3 object of the form {"data": {"rows": [ ... ]}} iterates exactly the items the pointer selects, once each, in order, returning them as the Map's result.
Emulator: CreateStateMachine is refused with InvalidDefinition (HTTP 400) and message "Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Field 'ItemsPointer' is not supported at /States/M/ItemReader/ReaderConfig'". Fixed text of that message is the "Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Field '<field>' is not supported at <json-path>'" template; 'ItemsPointer' and /States/M/ItemReader/ReaderConfig are the rejected member and the path of the Map state named in the request. No state machine is created, so the execution and its output are never reached.
Why: a client that uses the documented ItemsPointer to iterate a nested dataset without a reshaping step cannot deploy its state machine at all against the emulator — a definition real Step Functions accepts is refused at create time, which also breaks CloudFormation/CDK deployments carrying such a definition. The refusal message additionally tells the author the field does not exist, sending them to rewrite a correct definition.
Fix: the CreateStateMachine/UpdateStateMachine definition schema validator's allowed-member set for ItemReader.ReaderConfig (accept ItemsPointer for InputType JSON, and validate it as a JSON Pointer), plus the Distributed Map item reader's JSON path so the pointer selects the array that drives the child executions.
Traces: s3__stepfunctions.distributed-map-items-pointer-reads-nested-array.

## Evidence
Check s3__stepfunctions.distributed-map-items-pointer-reads-nested-array:
botocore.errorfactory.InvalidDefinition: An error occurred (InvalidDefinition) when calling the CreateStateMachine operation: Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Field 'ItemsPointer' is not supported at /States/M/ItemReader/ReaderConfig'

Expected: CreateStateMachine returns 200 with stateMachineArn for the definition
{"StartAt": "M", "States": {"M": {"Type": "Map", "ItemReader": {"Resource": "arn:aws:states:::s3:getObject", "ReaderConfig": {"InputType": "JSON", "ItemsPointer": "/data/rows"}, "Parameters": {"Bucket": <bucket>, "Key": "nested.json"}}, "ItemProcessor": {"ProcessorConfig": {"Mode": "DISTRIBUTED", "ExecutionType": "EXPRESS"}, "StartAt": "P", "States": {"P": {"Type": "Pass", "End": true}}}, "End": true}}}
and a STANDARD execution over the object {"data": {"rows": [{"x": 1}, {"x": 2}]}} ends SUCCEEDED with output equal to the array the pointer selects, each item reaching a child once, in order.
Actual: HTTP 400 InvalidDefinition at create time; nothing downstream is exercised. Bucket/key/state-machine names are per-run values; the requirement is that ItemsPointer is an accepted ReaderConfig member for InputType JSON and selects the iterated array.

## Steps to Reproduce
1. CreateBucket and PutObject a key "nested.json" whose body is {"data": {"rows": [{"x": 1}, {"x": 2}]}}.
2. CreateRole with a states.amazonaws.com trust policy and an inline policy allowing s3:GetObject on that bucket and states:StartExecution/DescribeExecution/StopExecution.
3. CreateStateMachine (type STANDARD) with the definition above: a Map whose ItemReader uses Resource arn:aws:states:::s3:getObject and ReaderConfig {"InputType": "JSON", "ItemsPointer": "/data/rows"}, and a DISTRIBUTED/EXPRESS ItemProcessor containing a single Pass state. AWS returns 200; the emulator refuses with InvalidDefinition "Field 'ItemsPointer' is not supported at /States/M/ItemReader/ReaderConfig".
4. StartExecution with {} and poll DescribeExecution: AWS ends SUCCEEDED with output [{"x": 1}, {"x": 2}].
