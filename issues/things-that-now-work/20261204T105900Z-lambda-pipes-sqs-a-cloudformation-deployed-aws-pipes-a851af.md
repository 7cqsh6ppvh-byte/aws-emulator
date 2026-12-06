Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__pipes__sqs.deploy-pipes-missing-role-negative
Issue-Key: lambda__pipes__sqs.deploy-pipes-missing-role-negative|run#18|Timeout|resp = sqs.receive_message(
Issue-Commit: f67d82f240fa6f7744cfdd82750ccc74e9f493b0

# lambda__pipes__sqs: a CloudFormation-deployed AWS::Pipes::Pipe (SQS source -> Lambda target, no FilterCriteria) still never delivers, so the missing-role negative scenario never clears its positive control

> _Note: this issue was identified against the code base at commit `f67d82f240fa6f7744cfdd82750ccc74e9f493b0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreatePipe

## Description
One net-new root cause, grounded in one failing behavioral check.

Cause 1 of 1 (failing check: lambda__pipes__sqs.deploy-pipes-missing-role-negative): a plain pipe — SQS source with SourceParameters.SqsQueueParameters.BatchSize, Lambda target with TargetParameters.LambdaFunctionParameters.InvocationType=REQUEST_RESPONSE, NO FilterCriteria and no enrichment — that CloudFormation provisions as AWS::Pipes::Pipe inside a stack performs no source polling and no target invocation, so the scenario's positive-control leg (the correctly-permissioned pipe must forward its source message to the Lambda, which re-sends the record's body to a result queue) never produces a single message and the check is terminated before it ever reaches the under-permissioned (negative) leg.

AWS: Smithy com.amazonaws.pipes#CreatePipe, POST /v1/pipes/{Name}, 200; required input members Source (ArnOrUrl, @length 1..1600), Target (Arn, @length 1..1600) and RoleArn (RoleArn, pattern ^arn:(aws[a-zA-Z-]*)?:iam::\d{12}:role/?[a-zA-Z0-9+=,.@\-_/]+$); optional SourceParameters (PipeSourceParameters) and TargetParameters (PipeTargetParameters); modeled errors ConflictException 409, NotFoundException 404, ServiceQuotaExceededException 402, ThrottlingException 429, ValidationException 400, InternalException 500. com.amazonaws.pipes#DescribePipe (GET /v1/pipes/{Name}) returns CurrentState (PipeState) and StateReason (@length 0..512). Per the EventBridge Pipes user guide, once a pipe's CurrentState is RUNNING it continuously receives from the SQS source queue in batches of SourceParameters.SqsQueueParameters.BatchSize, invokes the Lambda target with an SQS-style record batch (each record carrying `body`), and deletes the consumed messages from the source queue. Neither the model nor the guide makes CreatePipe synchronously validate that RoleArn can actually poll the source: a role holding only sqs:GetQueueAttributes still yields a pipe that reaches a terminal startup state (RUNNING, or START_FAILED/CREATE_FAILED), and the missing sqs:ReceiveMessage/DeleteMessage surfaces only as runtime non-delivery with the record left on the source queue. Recorded behavior: on real AWS the correctly-permissioned pipe's message appears on the result queue within roughly a minute of the stack reaching CREATE_COMPLETE, and that delivery is the gate the negative leg is graded against.

Emulator: the check is terminated with `Error: Check timed out after 60.0s`. Every control-plane call on the path succeeds with a 2xx and no error code is returned — create_stack/describe_stacks reach CREATE_COMPLETE, the AWS::Pipes::Pipe resource is reported created, send_message succeeds — but the positive-control poll of the result queue (receive_message with MaxNumberOfMessages=10, WaitTimeSeconds=5, repeated for its whole 150 s budget) yields zero messages, so the good marker is never observed. The run therefore never reaches the negative leg at all (CreatePipe for the under-permissioned pipe, DescribePipe to a terminal startup state, the assertion that nothing lands on the bad result queue and that ApproximateNumberOfMessages >= 1 remains on the bad source queue). There is no status, error-code or error-message divergence here: the divergence is pure non-delivery on the data plane — the pipe neither receives from its source queue nor invokes its Lambda target.

Note on prior filings: the fixed issue 20261128T174652Z-lambda-pipes-sqs-a-cloudformation-deployed-aws-pipes-fc22db.md carries exactly this check's trace id (lambda__pipes__sqs.deploy-pipes-missing-role-negative) and resolved it as "NOT REPRODUCIBLE as reported, coverage added"; the check still times out with no delivery, and the failure is NOT a refusal (no error code, no non-2xx), so this is filed as a live defect rather than a reopened refusal. The replay marked this check neither ALREADY FILED nor OWNED. Related but not covering it: 20261129T175725Z-lambda-pipes-sqs-a-cloudformation-deployed-aws-pipes--r3.md (same CFN-provisioned shape WITH SourceParameters.FilterCriteria), 20261027T020619Z-lambda-pipes-sqs-a-started-pipe-with-an.md (API-created pipe with an enrichment), 20261126T113031Z-lambda-pipes-sqs-an-sqs-event-source-mapping--r2.md (Lambda ESM, not Pipes).

Why: a client that declares AWS::Pipes::Pipe in a template gets a stack that reaches CREATE_COMPLETE and a pipe reporting a healthy state while its target is invoked zero times and nothing is consumed from the source. Because non-delivery is ALSO the correct outcome for a pipe whose role lacks sqs:ReceiveMessage, the client cannot distinguish "correctly denied" from "pipes never run" and will mis-diagnose its IAM policy instead of its wiring; every permission-differential or end-to-end eventing test built on template-provisioned Pipes passes vacuously.

Fix: the Pipes source poller/dispatch component for an SQS source — the part that, for a pipe whose CurrentState is RUNNING, receives from the source queue honoring SourceParameters.SqsQueueParameters.BatchSize, invokes the Target Lambda with the record batch, and deletes the consumed messages — together with the CloudFormation AWS::Pipes::Pipe resource handler, which must propagate Source/SourceParameters/Target/TargetParameters/RoleArn into that pipe state so a template-provisioned pipe runs identically to an API-created one. DescribePipe's CurrentState/StateReason must stay consistent with whether that poller actually runs.

Traces: lambda__pipes__sqs.deploy-pipes-missing-role-negative (verdict: mismatch, `Check timed out after 60.0s`).

## Evidence
Expected (AWS): after the stack reaches CREATE_COMPLETE, sqs.send_message(QueueUrl=<SourceQueueGoodUrl>, MessageBody='{"marker":"<good-marker>"}') is polled by PipeGood (RoleArn=<PipeRoleGood Arn>, Source=<SourceQueueGood Arn>, SourceParameters={"SqsQueueParameters":{"BatchSize":1}}, Target=<ForwarderFunctionGood Arn>, TargetParameters={"LambdaFunctionParameters":{"InvocationType":"REQUEST_RESPONSE"}}), which invokes the forwarder Lambda; the forwarder SendMessages each record's `body` to ResultQueueGood, so receive_message(QueueUrl=<ResultQueueGoodUrl>, MaxNumberOfMessages=10, WaitTimeSeconds=5) yields a message whose JSON body has marker == the good marker, and the record is consumed from SourceQueueGood. Only then does the scenario create the under-permissioned pipe (role holding sqs:GetQueueAttributes only on the bad source), expect DescribePipe.CurrentState in {RUNNING, START_FAILED, CREATE_FAILED}, expect NO message on ResultQueueBad, and expect ApproximateNumberOfMessages >= 1 on SourceQueueBad. (The marker strings are generated per run and are not part of the requirement; the requirement is that the well-permissioned pipe delivers and the under-permissioned one does not, leaving its record on the source.)

Actual (emulator): the positive-control poll returns no Messages on every iteration of its whole window — the result queue stays empty and the good marker is never seen — and the harness terminates the check with `Error: Check timed out after 60.0s`. No CurrentState/StateReason divergence is observable because the run never gets past the positive control. No error code and no non-2xx status is involved: create_stack, describe_stacks, the AWS::Pipes::Pipe provisioning, send_message and receive_message all succeed; the pipe simply performs no source receive and no target invocation.

## Steps to Reproduce
1. cloudformation.create_stack(Capabilities=["CAPABILITY_IAM","CAPABILITY_NAMED_IAM"]) with Resources: SourceQueueGood, SourceQueueBad, ResultQueueGood, ResultQueueBad (AWS::SQS::Queue); LambdaExecRole (AWS::IAM::Role, lambda.amazonaws.com trust, inline policy allowing sqs:SendMessage on both result-queue Arns and logs:CreateLogGroup/CreateLogStream/PutLogEvents on *); ForwarderFunctionGood and ForwarderFunctionBad (AWS::Lambda::Function, Runtime python3.12, Handler index.handler, Role LambdaExecRole.Arn, Timeout 30, Environment RESULT_QUEUE_URL={"Ref": <respective result queue>}, Code.ZipFile = an inline handler that SendMessages each record's `body` to RESULT_QUEUE_URL); PipeRoleGood (AWS::IAM::Role, pipes.amazonaws.com trust, allowing sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on SourceQueueGood.Arn and lambda:InvokeFunction on ForwarderFunctionGood.Arn); PipeRoleBad (pipes.amazonaws.com trust, allowing ONLY sqs:GetQueueAttributes on SourceQueueBad.Arn plus lambda:InvokeFunction on ForwarderFunctionBad.Arn); PipeGood (AWS::Pipes::Pipe, RoleArn=PipeRoleGood.Arn, Source=SourceQueueGood.Arn, SourceParameters={"SqsQueueParameters":{"BatchSize":1}}, Target=ForwarderFunctionGood.Arn, TargetParameters={"LambdaFunctionParameters":{"InvocationType":"REQUEST_RESPONSE"}}). Outputs: SourceQueueGoodUrl, SourceQueueBadUrl, SourceQueueBadArn, ResultQueueGoodUrl, ResultQueueBadUrl, PipeRoleBadArn, ForwarderFunctionBadArn.
2. Poll cloudformation.describe_stacks(StackName=<name>) until StackStatus == CREATE_COMPLETE and read the Outputs.
3. sqs.send_message(QueueUrl=SourceQueueGoodUrl, MessageBody='{"marker":"<good-marker>"}').
4. Poll sqs.receive_message(QueueUrl=ResultQueueGoodUrl, MaxNumberOfMessages=10, WaitTimeSeconds=5) for up to 150 s, deleting each message received, and expect a body whose marker equals the good marker. On the emulator nothing ever arrives and the check is killed with `Check timed out after 60.0s` here.
5. (Unreached) pipes.create_pipe(Name=<bad>, RoleArn=PipeRoleBadArn, Source=SourceQueueBadArn, SourceParameters={"SqsQueueParameters":{"BatchSize":1}}, Target=ForwarderFunctionBadArn, TargetParameters={"LambdaFunctionParameters":{"InvocationType":"REQUEST_RESPONSE"}}); poll pipes.describe_pipe(Name=<bad>) for CurrentState in {RUNNING, START_FAILED, CREATE_FAILED}; send a marker message to SourceQueueBadUrl; assert nothing arrives on ResultQueueBadUrl and that get_queue_attributes(SourceQueueBadUrl, ["ApproximateNumberOfMessages"]) reports >= 1.

## Resolution

SERVED, and NOT REPRODUCIBLE as reported. Nothing in this change repairs a data-plane defect, so
a later reader must NOT take the pipes data plane or the `AWS::Pipes::Pipe` provider as having
been repaired here: the non-delivery this report names — a template-provisioned pipe that reports
healthy while performing no source receive and no target invocation — was not found in any
configuration the report's own scenario can be driven in. What the report asks for is served, and
the one axis of it that no suite covered is now pinned.

What was driven, and what each leg answered:

1. The report's whole deployment, with every detail it states — four queues, one function
   execution role granting `sqs:SendMessage` on BOTH result-queue ARNs beside
   `logs:CreateLogGroup`/`CreateLogStream`/`PutLogEvents` on `*`, two inline-`ZipFile` python3.12
   forwarders with a 30-second `Timeout` and `RESULT_QUEUE_URL` from `{"Ref": <result queue>}`,
   both pipe execution roles, and the well-permissioned leg's `AWS::Pipes::Pipe` whose `Name` the
   declaration leaves for CloudFormation to compute (no resource in the template is named) —
   reaches `CREATE_COMPLETE`, the declared pipe rests `RUNNING`, the record sent to its source
   reaches the Lambda target, the body the handler forwards reads back off the result queue, and
   the record is deleted from the source. The under-permissioned pipe created afterwards through
   `CreatePipe` over the same stack's resources — role granting ONLY `sqs:GetQueueAttributes` on
   its own source — is accepted, rests in a terminal startup state, forwards nothing, and leaves
   its record AVAILABLE on its source with nothing in flight, which is the differential the
   scenario's negative leg grades.
2. The axis no suite covered is the READING the consumer downstream of the target does: every
   suite that already pinned this chain sends the source record FIRST and only then begins
   reading the destination, while the scenario's consumer long-polls the result queue across the
   whole of the delivery. `core/router/tests/all/cfn_declared_pipe_delivers_to_a_long_polling_consumer.rs`
   tables that — a five-second long poll and a one-second one already IN FLIGHT when the record is
   sent, the same long poll begun afterwards, and a short poll — beside the count of records the
   pipe moves, each message deleted as it is read.
   `core/router/tests/all/cfn_pipes_missing_role_differential.rs` drives the permission
   differential over one deployment, and
   `core/router/tests/all/pipes_deployed_sqs_source_lambda_target_diag.rs` drives the waiting long
   poll against the emulator a client STARTS — the built binary on its own port, request
   authentication on, every call signed over TLS.

The check's own replay key is unchanged: a harness `Timeout` with no assertion reached, which
reports no status, error code, error message or member that differs. The replay carries no
step-level evidence of which leg stalls, and every leg the scenario drives is served and asserted
green by the suites above beside the ones that already pinned this chain
(`core/router/tests/all/cfn_declared_pipe_delivery_whatever_the_template_states.rs`,
`core/router/tests/all/pipes_sqs_source_lambda_target_delivery.rs`,
`core/router/tests/all/pipes_deployed_sqs_source_lambda_target.rs`).
