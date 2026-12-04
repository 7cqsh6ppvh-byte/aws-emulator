Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__pipes__sqs.deploy-pipes-missing-role-negative
Issue-Key: lambda__pipes__sqs.deploy-pipes-missing-role-negative|run#18|Timeout|resp = sqs.receive_message(
Issue-Commit: 0ef2b32750622df4f44a992a1eed5837142bccf7

# lambda__pipes__sqs: a CloudFormation-deployed AWS::Pipes::Pipe (SQS source -> Lambda target, no FilterCriteria) never delivers, so the missing-role negative scenario never clears its positive control

> _Note: this issue was identified against the code base at commit `0ef2b32750622df4f44a992a1eed5837142bccf7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreatePipe

## Description
One net-new root cause, grounded in one failing behavioral check.

Cause 1 of 1: a plain pipe (SQS source with SourceParameters.SqsQueueParameters.BatchSize, Lambda target with TargetParameters.LambdaFunctionParameters.InvocationType=REQUEST_RESPONSE, NO FilterCriteria and no enrichment) that CloudFormation provisions as AWS::Pipes::Pipe inside a stack never performs any source polling or target invocation, so the scenario's positive-control leg — the correctly-permissioned pipe must forward its source message to the Lambda, which re-sends it to a result queue — never produces a single message and the check is terminated before it ever reaches the under-permissioned (negative) leg.

AWS: CreatePipe (Smithy com.amazonaws.pipes#CreatePipe, POST /v1/pipes/{Name}, required members Source (ArnOrUrl), Target (Arn), RoleArn (RoleArn pattern ^arn:(aws[a-zA-Z-]*)?:iam::\d{12}:role/?...$), optional SourceParameters (PipeSourceParameters) and TargetParameters (PipeTargetParameters); DescribePipe returns CurrentState (PipeState) and StateReason). Per the EventBridge Pipes user guide, once a pipe's CurrentState is RUNNING it continuously receives from the SQS source queue in batches of SourceParameters.SqsQueueParameters.BatchSize, invokes the Lambda target with an SQS-style record batch (each record carrying `body`), and deletes the consumed messages from the source queue. The model/API does not synchronously validate that RoleArn can actually poll the source: a role holding only sqs:GetQueueAttributes still produces a pipe that reports a terminal startup state (RUNNING, or START_FAILED/CREATE_FAILED), and the missing sqs:ReceiveMessage/DeleteMessage shows up only as runtime non-delivery with the message left on the source queue. Recorded behavior: on real AWS the correctly-permissioned pipe's message appears on the result queue within roughly a minute of CREATE_COMPLETE; that delivery is the gate the negative leg is compared against.

Emulator: the check is terminated with `Error: Check timed out after 60.0s`. No message ever lands on the result queue of the well-permissioned pipe (the positive-control poll for the marker exhausts its 150 s budget), so the scenario cannot even begin the negative leg (CreatePipe for the under-permissioned pipe, DescribePipe to a terminal startup state, and the assertion that the message stays on the source queue). The pipe performs no source receive and no target invocation at all; unlike the already-filed FilterCriteria case there is no filter involved here, so this is the bare SQS-source -> Lambda-target delivery path as CloudFormation provisions it.

Why: a client that declares AWS::Pipes::Pipe in a template gets a stack that reaches CREATE_COMPLETE and a pipe that reports a healthy state while nothing is ever consumed or forwarded. Because non-delivery is also the correct outcome for a pipe whose role lacks receive permission, a consumer cannot distinguish "correctly denied" from "emulator does not run pipes" and will mis-diagnose its IAM policy instead of its wiring; any permission-differential test built on Pipes silently passes vacuously.

Fix: the Pipes source poller/dispatch for an SQS source — the component that, for a pipe whose CurrentState is RUNNING, receives from the source queue honoring SqsQueueParameters.BatchSize, invokes the Target Lambda with the record batch, and deletes consumed messages — together with the CloudFormation AWS::Pipes::Pipe resource handler that must propagate Source/SourceParameters/Target/TargetParameters/RoleArn into that pipe state so a template-provisioned pipe runs identically to an API-created one. DescribePipe's CurrentState/StateReason must stay consistent with whether that poller is actually running.

Related but NOT covering this check (the replay marked it neither ALREADY FILED nor OWNED): 20261123T132533Z-lambda-pipes-sqs-a-cloudformation-deployed-aws-pipes--r2.md (same CFN-deployed shape but with SourceParameters.FilterCriteria), 20261027T020619Z-lambda-pipes-sqs-a-started-pipe-with-an.md (API-created pipe with an enrichment), 20261117T142140Z-pipes-sqs-the-filtercriteria-non-delivery-check-never.md.

Traces: lambda__pipes__sqs.deploy-pipes-missing-role-negative (verdict: mismatch, `Check timed out after 60.0s`).

## Evidence
Expected (AWS): after the stack reaches CREATE_COMPLETE, sqs.send_message to SourceQueueGoodUrl with body {"marker":"<good-marker>"} is polled by PipeGood (RoleArn = PipeRoleGood, Source = SourceQueueGood Arn, SourceParameters={"SqsQueueParameters":{"BatchSize":1}}, Target = ForwarderFunctionGood Arn, TargetParameters={"LambdaFunctionParameters":{"InvocationType":"REQUEST_RESPONSE"}}), which invokes the forwarder; the forwarder SendMessages each record's `body` to ResultQueueGood, so a receive_message(ResultQueueGoodUrl, MaxNumberOfMessages=10, WaitTimeSeconds=5) poll yields a message whose JSON body has marker == <good-marker> within ~150 s. Only after that does the scenario create the under-permissioned pipe (role with sqs:GetQueueAttributes only), expect DescribePipe.CurrentState in {RUNNING, START_FAILED, CREATE_FAILED}, expect NO message on ResultQueueBad, and expect ApproximateNumberOfMessages >= 1 on SourceQueueBad.

Actual (emulator): the positive-control poll returns no messages for its whole window — the result queue stays empty and the marker is never seen — and the harness terminates the check with `Error: Check timed out after 60.0s`. No CurrentState/StateReason divergence is observable because the run never gets past the positive control; the pipe simply never receives from the source queue nor invokes the Lambda target. No error code or non-2xx status is involved: every control-plane call succeeds and the divergence is pure non-delivery on the data plane.

## Steps to Reproduce
1. cloudformation.create_stack (Capabilities CAPABILITY_IAM, CAPABILITY_NAMED_IAM) with Resources: SourceQueueGood, SourceQueueBad, ResultQueueGood, ResultQueueBad (AWS::SQS::Queue); LambdaExecRole (AWS::IAM::Role, lambda.amazonaws.com trust, sqs:SendMessage on both result queues + logs:*); ForwarderFunctionGood and ForwarderFunctionBad (AWS::Lambda::Function, python3.12, inline ZipFile handler that SendMessages each record's `body` to RESULT_QUEUE_URL); PipeRoleGood (pipes.amazonaws.com trust, sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on SourceQueueGood + lambda:InvokeFunction on ForwarderFunctionGood); PipeRoleBad (pipes.amazonaws.com trust, ONLY sqs:GetQueueAttributes on SourceQueueBad + lambda:InvokeFunction on ForwarderFunctionBad); PipeGood (AWS::Pipes::Pipe, RoleArn=PipeRoleGood.Arn, Source=SourceQueueGood.Arn, SourceParameters={"SqsQueueParameters":{"BatchSize":1}}, Target=ForwarderFunctionGood.Arn, TargetParameters={"LambdaFunctionParameters":{"InvocationType":"REQUEST_RESPONSE"}}). Outputs: SourceQueueGoodUrl, SourceQueueBadUrl, SourceQueueBadArn, ResultQueueGoodUrl, ResultQueueBadUrl, PipeRoleBadArn, ForwarderFunctionBadArn.
2. Poll describe_stacks until CREATE_COMPLETE and read the outputs.
3. sqs.send_message(QueueUrl=SourceQueueGoodUrl, MessageBody='{"marker":"<good-marker>"}').
4. Poll sqs.receive_message(QueueUrl=ResultQueueGoodUrl, MaxNumberOfMessages=10, WaitTimeSeconds=5) for up to 150 s -> expect a body with marker == <good-marker>; emulator yields nothing and the check times out here.
5. (Unreached) pipes.create_pipe(Name=<bad>, RoleArn=PipeRoleBadArn, Source=SourceQueueBadArn, SourceParameters={"SqsQueueParameters":{"BatchSize":1}}, Target=ForwarderFunctionBadArn, TargetParameters={"LambdaFunctionParameters":{"InvocationType":"REQUEST_RESPONSE"}}); poll pipes.describe_pipe for CurrentState in {RUNNING, START_FAILED, CREATE_FAILED}; send a message to SourceQueueBadUrl; assert nothing arrives on ResultQueueBadUrl and ApproximateNumberOfMessages >= 1 on SourceQueueBadUrl.

## Resolution

NOT REPRODUCIBLE as reported, coverage added. The non-delivery this report names — a
template-provisioned pipe that reports healthy and performs no source receive and no target
invocation — was NOT found in any configuration the report's own scenario can be driven in, and
nothing in this change repairs a data-plane defect, so a later reader should not take the pipes
data plane as having been repaired here.

What was driven, and what each leg answered:

1. The report's whole deployment — four queues, one function execution role granting
   `sqs:SendMessage` on both result queues beside `logs:*`, two inline-`ZipFile` python3.12
   forwarders, the two pipe execution roles, and the well-permissioned leg's `AWS::Pipes::Pipe`
   whose `Name` the declaration leaves for CloudFormation to compute — deploys to
   `CREATE_COMPLETE`, the declared pipe rests `RUNNING`, the record sent to its source reaches
   the Lambda target and the marker the handler forwards reads back off the result queue, and
   the record is consumed from the source. The under-permissioned pipe created afterwards
   through `CreatePipe` over the same stack's resources rests in a terminal startup state,
   forwards nothing, and leaves its record available on its own source with nothing in flight —
   which is the differential the scenario's negative leg grades.
2. That holds across every axis the report leaves open, each a row of
   `core/router/tests/all/cfn_declared_pipe_delivery_whatever_the_template_states.rs`: the
   template's own language (a JSON body and a YAML body with `!Ref`/`!GetAtt` short forms and
   the handler as a `|` block scalar), which resources the template names (none, the roles only,
   all of them), the Region, the `Timeout` the declaration gives the function (absent, 30, and
   the smallest the model allows), the form of the handler a client writes (a module-level
   client with a defensive batch reading and its own logging, a per-invocation regional client),
   and whether the under-permissioned pipe is already polling and being refused while the
   positive control is observed.
3. Nothing in those rows reads the delivering pipe between the send and the delivery, and the
   result queue is watched with the same `WaitTimeSeconds` long poll the scenario uses with each
   message deleted, so a pipe that moved records only while a client described it, or a delivery
   only a short poll could see, would fail them.

The check's own replay key is unchanged: a harness `Timeout` with no assertion reached, which
reports no status, code, message or member that differs — the replay carries no step-level
evidence of which leg stalls, and every leg the scenario drives is served and asserted green by
the suite this change adds, beside the started-emulator suite
`core/router/tests/all/pipes_deployed_sqs_source_lambda_target.rs` that already pins the same
declared SQS-source/Lambda-target chain on the emulator a client starts.
