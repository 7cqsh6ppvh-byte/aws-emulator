Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__pipes__sqs.deploy-pipes-filter-pattern-config-positive
Issue-Key: lambda__pipes__sqs.deploy-pipes-filter-pattern-config-positive|run#11|Timeout|resp = sqs.receive_message(QueueUrl=result_url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 3b85e8098380e6ce1113cc74160142fdc3dd40e4

# lambda__pipes__sqs: a CloudFormation-deployed AWS::Pipes::Pipe (SQS source + template-declared FilterCriteria -> Lambda target) still never delivers the matching message, so the FilterCriteria keep/drop differential reaches no verdict

> _Note: this issue was identified against the code base at commit `3b85e8098380e6ce1113cc74160142fdc3dd40e4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreatePipe

## Description
One net-new root cause, grounded in one failing behavioral check.

Cause 1 of 1: a pipe that CloudFormation provisions as `AWS::Pipes::Pipe` with an SQS source, `SourceParameters.FilterCriteria` and a Lambda target performs no source polling and no target invocation at all. Neither leg of the FilterCriteria contract can therefore be graded: the matching message is never delivered to the target, and because the non-matching message is also not delivered, "correctly filtered" is indistinguishable from "never ran". The check exhausts its budget with no observable progress.

Note: a previously resolved issue, 20261123T132533Z-lambda-pipes-sqs-a-cloudformation-deployed-aws-pipes--r2.md, claimed exactly this check (its Issue-Trace-Ids is lambda__pipes__sqs.deploy-pipes-filter-pattern-config-positive). The failure is NOT a refusal — every control-plane call still succeeds with a 2xx and no error code is returned — so this is filed as a live defect rather than a reopened refusal: the fix did not restore delivery. The open issue 20261128T174652Z-lambda-pipes-sqs-a-cloudformation-deployed-aws-pipes-fc22db.md is the same CFN-provisioned shape WITHOUT FilterCriteria and does not own this check (the replay marked this check neither ALREADY FILED nor OWNED); 20261117T142140Z-pipes-sqs-the-filtercriteria-non-delivery-check-never.md and 20261103T175414Z-pipes-updatepipe-re-installing-filtercriteria-on-a-running.md are the API-created and UpdatePipe variants.

AWS: CreatePipe (com.amazonaws.pipes#CreatePipe) accepts SourceParameters.FilterCriteria — Smithy: com.amazonaws.pipes#FilterCriteria.Filters -> FilterList @length(min 0, max 5); com.amazonaws.pipes#Filter.Pattern -> EventPattern @length(min 0, max 4096), @sensitive — alongside PipeSourceSqsQueueParameters.BatchSize (@range min 1, max 10000) and TargetParameters.LambdaFunctionParameters.InvocationType. Per the EventBridge Pipes user guide ("Filtering Amazon SQS messages"), once DescribePipe reports CurrentState RUNNING the pipe continuously receives from the source queue in batches of BatchSize, evaluates each message against the event patterns, invokes the Target Lambda with an SQS-style record batch (each record carrying `body`) for messages that MATCH, and consumes/deletes messages that do NOT match without ever invoking the target. Recorded behavior: on real AWS, within roughly a minute of the stack reaching CREATE_COMPLETE the matching message reaches the Lambda (whose forwarder SendMessages the record's `body` onward to the result queue) and the non-matching marker never appears anywhere downstream.

Emulator: the check is terminated with `Error: Check timed out after 60.0s`. Over the scenario's whole collection window the result queue yields zero messages, so the keep marker is never seen and `seen_markers` stays empty; the assertion that would fire is "matching message was never delivered to the target". No status, error code or error-message divergence is involved — create_stack, describe_stacks, create_pipe (via the AWS::Pipes::Pipe handler) and send_message all succeed; the divergence is pure non-delivery on the data plane. The pipe neither receives from the source queue nor invokes the Lambda target, and the template-declared filter is consequently never exercised.

Why: a client that declares FilterCriteria in a CloudFormation template gets a stack that reaches CREATE_COMPLETE and a pipe reporting a healthy state while its target is invoked zero times. Every matching record is silently lost, and since non-delivery is also the correct outcome for a non-matching record, the client cannot tell a broken pipe from a working filter and will mis-diagnose its own event pattern instead of its wiring. Any filter-differential or end-to-end eventing test built on template-provisioned Pipes passes vacuously.

Fix: the Pipes source poller/dispatch component for an SQS source — the part that, for a pipe whose CurrentState is RUNNING, receives from the source queue honoring SqsQueueParameters.BatchSize, evaluates each SourceParameters.FilterCriteria.Filters[].Pattern against the message, deletes non-matching messages from the source without invoking the target, and invokes the Target Lambda with the matching record batch — together with the CloudFormation AWS::Pipes::Pipe resource handler that must propagate Source/SourceParameters (including FilterCriteria)/Target/TargetParameters/RoleArn into that pipe state so a template-provisioned pipe behaves identically to an API-created one. DescribePipe's CurrentState/StateReason must stay consistent with whether that poller actually runs.

Traces: lambda__pipes__sqs.deploy-pipes-filter-pattern-config-positive (verdict: mismatch, `Check timed out after 60.0s`).

## Evidence
Expected (AWS): for a pipe with SourceParameters = {"SqsQueueParameters":{"BatchSize":1},"FilterCriteria":{"Filters":[{"Pattern":"{\"body\":{\"type\":[\"keep\"]}}"}]}}, Target = the forwarder Lambda Arn and TargetParameters = {"LambdaFunctionParameters":{"InvocationType":"REQUEST_RESPONSE"}}, sending two bodies to the source queue — one with "type":"drop" and one with "type":"keep", each carrying a per-run unique marker value — results in exactly ONE message on the result queue: the one whose JSON body carries the keep marker. The drop marker never appears on the result queue, and the drop message is consumed from the source queue. (The marker strings themselves are generated per run and are not part of the requirement; the requirement is the keep/drop differential.)

Actual (emulator): the result queue produces no messages for the entire window — receive_message(QueueUrl=<ResultQueueUrl>, MaxNumberOfMessages=10, WaitTimeSeconds=5) returns no Messages on every poll — so neither the keep leg nor the drop leg is observable, and the harness terminates the check with `Error: Check timed out after 60.0s`. All HTTP responses on the path are 2xx with no error code: the pipe simply performs no source receive and no target invocation, so the filter is never evaluated.

## Steps to Reproduce
1. cloudformation.create_stack(Capabilities=["CAPABILITY_IAM","CAPABILITY_NAMED_IAM"]) with Resources: SourceQueue and ResultQueue (AWS::SQS::Queue); LambdaExecRole (AWS::IAM::Role, lambda.amazonaws.com trust, inline policy allowing sqs:SendMessage on ResultQueue.Arn and logs:CreateLogGroup/CreateLogStream/PutLogEvents on *); ForwarderFunction (AWS::Lambda::Function, Runtime python3.12, Handler index.handler, Role LambdaExecRole.Arn, Timeout 30, Environment RESULT_QUEUE_URL={"Ref":"ResultQueue"}, Code.ZipFile = an inline handler that SendMessages each record's `body` to RESULT_QUEUE_URL); PipeRole (AWS::IAM::Role, pipes.amazonaws.com trust, inline policy allowing sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on SourceQueue.Arn and lambda:InvokeFunction on ForwarderFunction.Arn); Pipe (AWS::Pipes::Pipe) with RoleArn=PipeRole.Arn, Source=SourceQueue.Arn, SourceParameters={"SqsQueueParameters":{"BatchSize":1},"FilterCriteria":{"Filters":[{"Pattern":"{\"body\":{\"type\":[\"keep\"]}}"}]}}, Target=ForwarderFunction.Arn, TargetParameters={"LambdaFunctionParameters":{"InvocationType":"REQUEST_RESPONSE"}}. Outputs: SourceQueueUrl={"Ref":"SourceQueue"}, ResultQueueUrl={"Ref":"ResultQueue"}.
2. Poll cloudformation.describe_stacks(StackName=<name>) until StackStatus == CREATE_COMPLETE and read both outputs.
3. sqs.send_message(QueueUrl=SourceQueueUrl, MessageBody='{"type":"drop","marker":"<drop-marker>"}') and sqs.send_message(QueueUrl=SourceQueueUrl, MessageBody='{"type":"keep","marker":"<keep-marker>"}').
4. Poll sqs.receive_message(QueueUrl=ResultQueueUrl, MaxNumberOfMessages=10, WaitTimeSeconds=5) for ~90 s, deleting each received message, and collect the `marker` of every JSON body seen.
5. Expect the collected set to contain the keep marker and NOT the drop marker. On the emulator the set stays empty and the check is terminated with `Check timed out after 60.0s`.

## Resolution

SERVED, and NOT REPRODUCIBLE as reported — nothing in this change repairs a data-plane defect, so
a later reader must not take the pipes data plane or the `AWS::Pipes::Pipe` provider as having been
repaired here. The non-delivery this report names — a template-provisioned pipe that reports healthy
and performs no source receive and no target invocation — was not found in any configuration the
report's own scenario can be driven in. What the report asks for is served, and the two axes of it
that no suite covered are now pinned.

What was driven, and what each leg answered:

1. The report's whole deployment, with every detail it states: a template that names NO resource
   (so every physical id, the pipe's name included, is the deployment's own), both IAM
   capabilities, an `AWS::IAM::Role` whose inline policy grants `sqs:SendMessage` on the result
   queue beside `logs:*` on `*`, an inline-`ZipFile` python3.12 forwarder whose `Handler` names its
   module's `handler` attribute with a 30-second `Timeout` and `RESULT_QUEUE_URL` from
   `{"Ref": "ResultQueue"}`, the pipe's execution role, and the pipe itself with
   `SqsQueueParameters.BatchSize` 1, the declared `FilterCriteria` and a
   `LambdaFunctionParameters.InvocationType` of `REQUEST_RESPONSE` and no `DesiredState`. It
   deploys to `CREATE_COMPLETE`, the declared pipe rests `RUNNING`, the drop-marked record sent
   first is consumed from the source without reaching the target, the keep-marked record reaches
   the Lambda target and the body the handler forwards reads back off the result queue, and the
   source is drained of both.
2. The two axes left open are now rows of
   `core/router/tests/all/cfn_declared_pipe_filter_delivery_to_a_polling_client.rs`: the LANGUAGE a
   declared `FilterCriteria` is written in (a JSON body; a YAML body with the short-form
   intrinsics, a `|` block scalar handler and the pattern as a quoted scalar; the same YAML body
   with the pattern composed by `!Sub` out of a stack parameter) and the READING the consumer
   downstream of the target does (a `ReceiveMessage` long poll of five seconds, of one second and
   of none at all, every message DELETED as it is read), beside the `BatchSize` the records are
   polled under and the share of them the filter admits.
3. `core/router/tests/all/pipes_declared_filter_delivery_to_a_polling_client_on_a_started_emulator.rs`
   drives the report's shape against the emulator a client STARTS — the built binary on its own
   port, request authentication on, every call signed over TLS — read by that same long-polling,
   deleting consumer, with nothing describing the pipe between the send and the delivery.

The check's own replay key is unchanged: a harness `Timeout` with no assertion reached, which
reports no status, error code, error message or member that differs. The replay carries no
step-level evidence of which leg stalls, and every leg the scenario drives is served and asserted
green by the suites above beside the ones that already pinned this chain
(`core/router/tests/all/cloudformation_deployed_pipe_filter_lambda_target.rs`,
`core/router/tests/all/cfn_declared_pipe_delivery_whatever_the_template_states.rs`,
`core/router/tests/all/pipes_declared_pipe_delivers_on_a_started_emulator.rs`).
