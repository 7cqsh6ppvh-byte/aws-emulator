Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-add-permission-event-source-token-length-bounds
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-add-permission-event-source-token-length-bounds lambda-create-event-source-mapping-kinesis-on-success-destination-rejected lambda-esm-kms-key-arn-at-model-maximum-refused-by-request-size-cap lambda-event-invoke-config-unsupported-destination-types-rejected
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|AddPermission|4xx->2xx|$.Type
Issue-Key: lambda|AddPermission|4xx->2xx|$.message
Issue-Key: lambda|AddPermission|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: lambda|AddPermission|4xx->2xx|status
Issue-Key: lambda|GetPolicy|4xx->2xx|$.Message
Issue-Key: lambda|GetPolicy|4xx->2xx|$.Type
Issue-Key: lambda|GetPolicy|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: lambda|GetPolicy|4xx->2xx|status
Issue-Key: lambda|GetPolicy|2xx->2xx|$.Policy
Issue-Key: lambda|CreateEventSourceMapping|4xx->2xx|$.Type
Issue-Key: lambda|CreateEventSourceMapping|4xx->2xx|$.message
Issue-Key: lambda|CreateEventSourceMapping|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: lambda|CreateEventSourceMapping|4xx->2xx|status
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.BatchSize
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.BisectBatchOnFunctionError
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.DestinationConfig
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.EventSourceArn
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.EventSourceMappingArn
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.FunctionArn
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.FunctionResponseTypes
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.LastModified
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.LastProcessingResult
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.MaximumBatchingWindowInSeconds
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.MaximumRecordAgeInSeconds
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.MaximumRetryAttempts
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.ParallelizationFactor
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.StartingPosition
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.State
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.StateTransitionReason
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.TumblingWindowInSeconds
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|$.UUID
Issue-Key: lambda|CreateEventSourceMapping|2xx->4xx|status
Issue-Key: lambda|CreateEventSourceMapping|4xx->2xx|$.Message
Issue-Key: lambda|CreateEventSourceMapping|4xx->4xx|$.message
Issue-Key: lambda|CreateEventSourceMapping|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: lambda|CreateEventSourceMapping|4xx->4xx|status
Issue-Key: lambda|PutFunctionEventInvokeConfig|4xx->2xx|$.Type
Issue-Key: lambda|PutFunctionEventInvokeConfig|4xx->2xx|$.message
Issue-Key: lambda|PutFunctionEventInvokeConfig|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: lambda|PutFunctionEventInvokeConfig|4xx->2xx|status
Issue-Key: lambda|GetFunctionEventInvokeConfig|4xx->2xx|$.Message
Issue-Key: lambda|GetFunctionEventInvokeConfig|4xx->2xx|$.Type
Issue-Key: lambda|GetFunctionEventInvokeConfig|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: lambda|GetFunctionEventInvokeConfig|4xx->2xx|status
Issue-Commit: d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b

# lambda accepts permission, event-source-mapping and event-invoke requests AWS refuses (9 causes)

> _Note: this issue was identified against the code base at commit `d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddPermission

## Description
Three request-level guards that AWS applies BEFORE it mutates state are not applied at all: the mutual exclusion between AddPermission's EventSourceToken and SourceArn/SourceAccount, CreateEventSourceMapping's refusal of an OnSuccess destination, and PutFunctionEventInvokeConfig's refusal of an unsupported destination type. There is also no per-operation request-size cap on CreateEventSourceMapping. Each unenforced guard writes a record AWS never writes, and the following steps then diverge as cascades: a read that should 404 answers 200, a legal create collides with the illegal record and answers 409, and a stored policy accumulates a statement AWS never stored.

Cause 1 of 9: AddPermission accepts EventSourceToken together with SourceAccount/SourceArn.
AWS: 400 with the fixed message "Source account and source ARN should not be used together with event source token. If specifying an event source token, do not specify a source ARN or source account." and $.Type 'User' (recorded behavior only; no variable parts).
Emulator: 201 -- the statement is added.
Why: a client gets a resource policy statement combining conditions AWS rejects, so an authorization test built on it passes locally and fails against AWS.
Fix: AddPermission's input validation -- reject EventSourceToken when SourceArn or SourceAccount is present.
Traces: lambda-add-permission-event-source-token-length-bounds#task#6.

Cause 2 of 9: GetPolicy answers 200 where AWS answers 404 (cascade of cause 1).
AWS: 404 with the fixed message "The resource you requested does not exist." and $.Type 'User' -- there is no policy, because the only AddPermission call was refused.
Emulator: 200 with the policy document the refused call created.
Why: the "no policy yet" path becomes unreachable, so a client cannot distinguish an empty policy from a populated one.
Fix: follows from cause 1.
Traces: lambda-add-permission-event-source-token-length-bounds#task#7.

Cause 3 of 9: GetPolicy's document carries an extra statement (cascade of cause 1).
AWS: the policy contains exactly the statements AddPermission accepted -- in the recording, the single Sid the legal call added, with Principal {"AWS": "arn:aws:iam::<account>:root"} and the lambda:EventSourceToken condition.
Emulator: the document contains TWO statements -- the illegally-accepted one (Sid from the refused call, Principal {"Service": ...}, with both AWS:SourceAccount and lambda:EventSourceToken conditions) followed by the legal one.
Why: a client that reads back and counts statements, or that evaluates the policy, sees a grant AWS does not have.
Fix: follows from cause 1.
Traces: lambda-add-permission-event-source-token-length-bounds#task#9.

Cause 4 of 9: CreateEventSourceMapping accepts DestinationConfig.OnSuccess.
AWS: 400 with the fixed message "OnSuccess configuration is not supported for event source mappings." and $.Type 'User' (recorded behavior only; no variable parts).
Emulator: 202 -- the mapping is created with the unsupported destination.
Why: a client wires an on-success destination that AWS would have rejected and never notices it is a no-op.
Fix: CreateEventSourceMapping's input validation -- reject a DestinationConfig carrying OnSuccess.
Traces: lambda-create-event-source-mapping-kinesis-on-success-destination-rejected#task#8.

Cause 5 of 9: the following legal CreateEventSourceMapping answers 409 instead of 202 (cascade of cause 4).
AWS: 202 with the full EventSourceMapping body (UUID, EventSourceMappingArn, FunctionArn, EventSourceArn, BatchSize, MaximumBatchingWindowInSeconds, StartingPosition, ParallelizationFactor, MaximumRetryAttempts, MaximumRecordAgeInSeconds, BisectBatchOnFunctionError, TumblingWindowInSeconds, FunctionResponseTypes, DestinationConfig, State, StateTransitionReason, LastModified, LastProcessingResult).
Emulator: 409 and no body at all, because the mapping from cause 4 already occupies the (source, function) pair.
Why: the scenario's intended state is unreachable; a client's create is refused as a duplicate of a record AWS would not hold.
Fix: follows from cause 4.
Traces: lambda-create-event-source-mapping-kinesis-on-success-destination-rejected#task#9.

Cause 6 of 9: CreateEventSourceMapping has no per-operation request-size cap.
AWS: 413 with the message "Request must be smaller than 5120 bytes for the CreateEventSourceMapping operation" -- fixed text whose variable parts are the byte limit and the operation name.
Emulator: 202 -- the oversize request is accepted and the mapping created.
Why: a client that packs a request to AWS's documented envelope limit gets a success locally and a 413 against AWS; the opposite of the guard's purpose.
Fix: the request-size guard in the CreateEventSourceMapping handler (or the shared request-envelope check it should delegate to), emitting 413 with the operation-scoped message.
Traces: lambda-esm-kms-key-arn-at-model-maximum-refused-by-request-size-cap#task#6.

Cause 7 of 9: the KMS-key-ARN refusal is replaced by a duplicate-mapping conflict (cascade of cause 6).
AWS: 400 with the fixed message "Lambda was unable to use your KMS key because the KMS key ARN provided was invalid. Please check the validity of your KMS key ARN".
Emulator: 409 ResourceConflictException "An event source mapping with SQS arn (\" <queue-arn> \") and function (\" <function-name> \") already exists. Please update or delete the existing mapping with UUID <uuid>" -- the conflict is with the record cause 6 let through.
Why: a client that sends a bad KMS key ARN is told it has a duplicate mapping, so it deletes a mapping instead of fixing the key.
Fix: follows from cause 6; the KMS-key-ARN validity check must also run before the duplicate-mapping check.
Traces: lambda-esm-kms-key-arn-at-model-maximum-refused-by-request-size-cap#task#8.

Cause 8 of 9: PutFunctionEventInvokeConfig accepts an unsupported destination type.
AWS: 400 with $.Type 'User' and the message "The provided destination config DestinationConfig(onSuccess=OnSuccess(destination=<destination-arn>), onFailure=null) is invalid." -- fixed text whose variable part is the destination ARN rendered inside AWS's DestinationConfig(...) toString form.
Emulator: 200 -- the config is stored with an S3 destination AWS does not accept.
Why: a client configures an async destination that can never fire and gets no signal.
Fix: PutFunctionEventInvokeConfig's destination validation -- accept only the supported destination services and emit the "is invalid" refusal otherwise.
Traces: lambda-event-invoke-config-unsupported-destination-types-rejected#task#6 (cluster also covers #task#7).

Cause 9 of 9: GetFunctionEventInvokeConfig answers 200 where AWS answers 404 (cascade of cause 8).
AWS: 404 with $.Type 'User' and the message "The function <function-arn>:$LATEST doesn't have an EventInvokeConfig" -- fixed text with the qualified function ARN taken from the request.
Emulator: 200 with the illegally-stored config.
Why: the "no event-invoke config" path is unreachable, so a client cannot detect that its Put was rejected.
Fix: follows from cause 8.
Traces: lambda-event-invoke-config-unsupported-destination-types-rejected#task#8.

## Evidence
Cause 1 (lambda-add-permission-event-source-token-length-bounds#task#6, AddPermission): status expected 400, got 201; $.message missing (expected 'Source account and source ARN should not be used together with event source token. If specifying an event source token, do not specify a source ARN or source account.'); $.Type missing (expected 'User'); x-amzn-errortype missing.

Cause 2 (#task#7, GetPolicy): status expected 404, got 200; $.Message missing (expected 'The resource you requested does not exist.'); $.Type missing (expected 'User').

Cause 3 (#task#9, GetPolicy): status 200==200; $.Policy expected a document with a single Statement (Sid 'sim2real-token-max', Principal AWS root, Condition StringEquals lambda:EventSourceToken); actual document carries that statement PLUS a preceding 'sim2real-token-scoped' statement with Principal Service alexa-connectedhome.amazonaws.com and conditions AWS:SourceAccount + lambda:EventSourceToken.

Cause 4 (lambda-create-event-source-mapping-kinesis-on-success-destination-rejected#task#8, CreateEventSourceMapping): status expected 400, got 202; $.message missing (expected 'OnSuccess configuration is not supported for event source mappings.'); $.Type missing (expected 'User').

Cause 5 (#task#9, CreateEventSourceMapping): status expected 202, got 409; all 18 expected body members missing (UUID, EventSourceMappingArn, FunctionArn, EventSourceArn 'arn:aws:kinesis:...:stream/...', BatchSize 100, MaximumBatchingWindowInSeconds 0, StartingPosition 'LATEST', ParallelizationFactor 1, MaximumRetryAttempts -1, MaximumRecordAgeInSeconds -1, BisectBatchOnFunctionError false, TumblingWindowInSeconds 0, FunctionResponseTypes [], DestinationConfig, State 'Creating', StateTransitionReason 'User action', LastModified, LastProcessingResult 'No records processed').

Cause 6 (lambda-esm-kms-key-arn-at-model-maximum-refused-by-request-size-cap#task#6, CreateEventSourceMapping): status expected 413, got 202; $.Message missing (expected 'Request must be smaller than 5120 bytes for the CreateEventSourceMapping operation').

Cause 7 (#task#8, CreateEventSourceMapping): status expected 400, got 409; expected 'Lambda was unable to use your KMS key because the KMS key ARN provided was invalid. Please check the validity of your KMS key ARN', got 'An event source mapping with SQS arn (" arn:aws:sqs:us-west-2:000000000000:sim2real-probe-lambda-esmkms-q-35b2df8a ") and function (" sim2real-probe-lambda-esmkms-fn-0814de62 ") already exists. Please update or delete the existing mapping with UUID b66ffd55-c887-4b41-a245-902d0b28c92e'; x-amzn-errortype got 'ResourceConflictException'.

Cause 8 (lambda-event-invoke-config-unsupported-destination-types-rejected#task#6, PutFunctionEventInvokeConfig): status expected 400, got 200; $.message missing (expected 'The provided destination config DestinationConfig(onSuccess=OnSuccess(destination=arn:aws:s3:::sim2real-probe-lambda-eicdest-b-ae4b58b3), onFailure=null) is invalid.'); $.Type missing (expected 'User').

Cause 9 (#task#8, GetFunctionEventInvokeConfig): status expected 404, got 200; $.Message missing (expected "The function arn:aws:lambda:us-west-2:000000000000:function:sim2real-probe-lambda-eicdest-fn-f60320d4:$LATEST doesn't have an EventInvokeConfig"); $.Type missing (expected 'User').

## Steps to Reproduce
1. git_clone, then replay_wire_corpus.
2. Causes 1-3: replay fixture lambda-add-permission-event-source-token-length-bounds. Step task#6 sends AddPermission with EventSourceToken AND SourceAccount set; it returns 201. Step task#7 (GetPolicy) then returns 200 instead of 404; step task#9 shows the extra statement in $.Policy.
3. Causes 4-5: replay fixture lambda-create-event-source-mapping-kinesis-on-success-destination-rejected. Step task#8 sends CreateEventSourceMapping (Kinesis source) with DestinationConfig.OnSuccess; it returns 202. Step task#9's legal create then returns 409.
4. Causes 6-7: replay fixture lambda-esm-kms-key-arn-at-model-maximum-refused-by-request-size-cap. Step task#6 sends a CreateEventSourceMapping whose KMSKeyArn is padded to the model maximum, pushing the request past 5120 bytes; it returns 202 instead of 413. Step task#8 then returns 409 instead of the KMS-key 400.
5. Causes 8-9: replay fixture lambda-event-invoke-config-unsupported-destination-types-rejected. Step task#6 sends PutFunctionEventInvokeConfig with an S3 OnSuccess destination; it returns 200. Step task#8 (GetFunctionEventInvokeConfig) then returns 200 instead of 404.
