Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__lambda__sqs.serverless-sqs-event-filter-criteria-blocks-nonmatching-message cloudformation__lambda__sqs.serverless-sqs-event-processes-message-and-drains-queue
Issue-Key: cloudformation__lambda__sqs.serverless-sqs-event-filter-criteria-blocks-nonmatching-message|_npm_install_serverless#14|Timeout|r = subprocess.run(
Issue-Key: cloudformation__lambda__sqs.serverless-sqs-event-processes-message-and-drains-queue|_npm_install_serverless#14|Timeout|r = subprocess.run(
Issue-Commit: e7c5c40318f1c439ecc60f367298f5a997ca73ac

# cloudformation__lambda__sqs: the Serverless Framework SQS-event scenarios never reach a verdict — both checks are cut off at their 60 s budget

> _Note: this issue was identified against the code base at commit `e7c5c40318f1c439ecc60f367298f5a997ca73ac`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
Cause 1 of 1: a Serverless-Framework-deployed SQS -> Lambda service never settles, so neither the event-source mapping's delivery of a queued message nor its FilterCriteria hold-back is ever observable. Both failing checks end with no assertion reached.

AWS:      recorded behavior only — nothing in the Smithy model states a settling time, so the requirement here is that each call answers and each resource reaches a terminal/steady state, as the recording shows. The two checks run `serverless deploy` (Serverless Framework v3), which issues CloudFormation CreateStack and then UpdateStack for a generated template of AWS::S3::Bucket (deployment bucket), AWS::IAM::Role, AWS::Logs::LogGroup, AWS::Lambda::Function, AWS::Lambda::EventSourceMapping and AWS::SQS::Queue. On AWS the deploy settles (DescribeStacks reports UPDATE_COMPLETE), ListEventSourceMappings reports exactly one mapping in State "Enabled" carrying the declared EventSourceArn/BatchSize and, for the filter check, the declared FilterCriteria.Filters pattern; SendMessage then drains (ApproximateNumberOfMessages and ApproximateNumberOfMessagesNotVisible both reach "0") and the function's CloudWatch Logs group carries the handler's "PROCESSED <body>" line. A message held back by FilterCriteria is removed from the queue without ever invoking the function. All of that answers well inside a client-sized budget.

Emulator: both checks end with `Error: Check timed out after 60.0s`. No assertion is reached in either, so neither the positive delivery path nor the FilterCriteria negative path produces a verdict. Each check's own polling loops are 90 s wide (mapping reaching Enabled, queue draining to zero, log event appearing), so the cut-off means at least one of those conditions is never satisfied promptly: the generated stack does not reach a terminal status, and/or the AWS::Lambda::EventSourceMapping never reports State "Enabled", and/or no queued message is ever polled into an invocation that writes to the function's log group.

Why:      a client using the Serverless Framework — the most common non-CDK packaging of Lambda + SQS — cannot deploy a queue-driven consumer against the emulator and see it work. The run hangs instead of either processing the message or holding back a non-matching one, so SQS event-source behaviour (batching, draining, and event filtering, which AWS documents at https://docs.aws.amazon.com/lambda/latest/dg/invocation-eventfiltering.html) cannot be developed or tested at all. A hang is worse than a wrong answer: there is no error for the client to react to.

Fix:      the CloudFormation provisioner's convergence for the Serverless-Framework-generated Lambda + SQS resource set (its handlers for AWS::Lambda::Function, AWS::Lambda::EventSourceMapping, AWS::SQS::Queue, AWS::Logs::LogGroup, AWS::IAM::Role and AWS::S3::Bucket) must reach a terminal stack status; the Lambda event-source-mapping state machine must publish State "Enabled" with the declared EventSourceArn, BatchSize and FilterCriteria; and the SQS poller behind the mapping must actually receive-and-delete queued messages, invoke the function and let its output land in the function's log group, applying FilterCriteria so a non-matching message is dropped without an invocation.

Note on existing issues: the replay report lists both of these checks as unowned. Two open issues describe neighbouring Serverless-Framework hangs but carry different replay keys and do not cover these checks: 20261114T080626Z-apigateway-cloudformation-lambda-the-serverless-framework-http-event--r2.md (HTTP-event request validator) and 20261201T020217Z-cloudformation-iam-lambda-logs-s3-the-serverless-remove.md (`serverless remove` blocked by a non-empty bucket).

Traces:   cloudformation__lambda__sqs.serverless-sqs-event-processes-message-and-drains-queue; cloudformation__lambda__sqs.serverless-sqs-event-filter-criteria-blocks-nonmatching-message.

## Evidence
#### [mismatch] cloudformation__lambda__sqs.serverless-sqs-event-processes-message-and-drains-queue
  Error: Check timed out after 60.0s

#### [mismatch] cloudformation__lambda__sqs.serverless-sqs-event-filter-criteria-blocks-nonmatching-message
  Error: Check timed out after 60.0s

Expected (processes-message-and-drains-queue): `serverless deploy` settles; DescribeStacks reports StackStatus UPDATE_COMPLETE; the stack's only AWS::Logs::LogGroup is /aws/lambda/<function-name>; ListEventSourceMappings returns exactly one mapping with State "Enabled", EventSourceArn equal to the declared queue's ARN and BatchSize 1; after SendMessage the queue drains to ApproximateNumberOfMessages "0" and ApproximateNumberOfMessagesNotVisible "0"; FilterLogEvents on the function's log group returns an event containing "PROCESSED <message body>"; after `serverless remove`, DescribeStacks answers ValidationError "Stack with id <stack-name> does not exist", GetFunction answers ResourceNotFoundException "Function not found: <function ARN>", GetEventSourceMapping answers ResourceNotFoundException "The resource you requested does not exist.", GetQueueUrl answers AWS.SimpleQueueService.NonExistentQueue "The specified queue does not exist.", GetRole answers NoSuchEntity "The role with name <role-name> cannot be found." and GetBucketVersioning answers NoSuchBucket "The specified bucket does not exist". (In each of those messages the quoted wording is fixed text; the stack name, function name/ARN, queue name, role name and bucket name are values taken from the request and the emulator's state.)

Expected (filter-criteria-blocks-nonmatching-message): the mapping's FilterCriteria.Filters carries exactly the declared pattern {"messageAttributes": {"kind": {"stringValue": ["process"]}}}; the message whose `kind` attribute is "process" is processed (its "PROCESSED <body>" line appears in the function's log group); the message whose `kind` attribute is "skip" never produces a "PROCESSED" line, yet the queue still drains to zero on both counters.

Actual (both): the run is cut off at the 60 s budget before any assertion executes. The emulator produced no verdict for either the delivery path or the FilterCriteria hold-back — no stack status, no mapping state, no drain and no log evidence were ever observed.

## Steps to Reproduce
1. Create a Serverless Framework v3 service whose `functions.consumer` declares an `sqs` event bound via Fn::GetAtt to an AWS::SQS::Queue declared in `resources.Resources`, with batchSize 1 (and, for the second check, a `filterPatterns` entry of `- messageAttributes: {kind: {stringValue: ["process"]}}`).
2. Run `serverless deploy --stage dev` against the emulator (this issues CloudFormation CreateStack and then UpdateStack for the generated template).
3. Poll DescribeStacks for a terminal status and expect UPDATE_COMPLETE.
4. Poll ListEventSourceMappings(FunctionName=<service>-dev-consumer) for a single mapping in State "Enabled" and read back its EventSourceArn, BatchSize and FilterCriteria.
5. SendMessage to the queue (for the filter check, one message with MessageAttributes kind=skip and one with kind=process).
6. Poll GetQueueAttributes for ApproximateNumberOfMessages and ApproximateNumberOfMessagesNotVisible to reach "0", and FilterLogEvents on /aws/lambda/<service>-dev-consumer for the handler's "PROCESSED <body>" line.
7. Observe that the run never gets that far: both checks are cut off at 60 s with no assertion reached.
